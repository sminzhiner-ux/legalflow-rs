//! На время получения и сравнения файлов освобождаем базу и проверку карточек.
use super::{Case, Document, Mode, Pages, Request, Result, pdf};
use crate::cases::{Receipt, schedule::PAUSED};
use legalflow_archive::{Plan, prepare, recover};
use legalflow_kad::Failure;
use legalflow_storage::{CaseSession, Store};
use serde_json::{Value, json};
use std::fs::File;
use std::path::{Path, PathBuf};

const DISK: &str = "Проверьте доступ к папке дела и сохранность оригинала.";
const PUBLISHING: &str = "Запись оригинала не подтверждена. Требуется сверка файла.";

struct Batch {
    root: PathBuf,
    generation: u64,
    count: usize,
}

impl Batch {
    fn current(&self, tx: &CaseSession<'_>, key: &str) -> Result<Option<Case>> {
        Ok(Case::read(tx, key)?.filter(|case| {
            case.mode == Some(Mode::Monitor)
                && case.archive.directory.as_ref() == Some(&self.root)
                && case.archive.generation == self.generation
        }))
    }
}

fn exclusive(db: &Path) -> Result<File> {
    let mut path = db.canonicalize()?.into_os_string();
    path.push(".pdf-lock");
    let lock = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)?;
    lock.lock()?;
    Ok(lock)
}

impl Request {
    pub(in crate::cases) fn download(
        &self,
        db: &Path,
        store: &mut Store,
        calls: &mut Vec<&str>,
        received: &mut Vec<Receipt>,
    ) -> Result<Value> {
        let _lock = exclusive(db)?;
        let tx = store.case_session()?;
        let Some(case) = Case::read(&tx, &self.query)? else {
            return Ok(json!({"warning": "Сначала выберите дело."}));
        };
        let Some(root) = case.archive.directory.clone() else {
            return Ok(case.view(self.as_of, false));
        };
        if case.mode != Some(Mode::Monitor) || self.pages.is_none() {
            return Ok(case.view(self.as_of, false));
        }
        let batch = Batch {
            root,
            generation: case.archive.generation,
            count: case.archive.entries.len(),
        };
        tx.finish()?;
        for index in (0..batch.count).rev() {
            let tx = store.case_session()?;
            let Some(current) = batch.current(&tx, &self.query)? else {
                break;
            };
            let doc = current.archive.entries[index].clone();
            tx.finish()?;
            if doc.folder.is_none() {
                continue;
            }
            if let Some(file) = &doc.file {
                match recover(&batch.root, file) {
                    Ok(Some(relative)) => {
                        if doc.error.is_some() || relative != file.path {
                            let mut saved = file.clone();
                            saved.path = relative;
                            self.update(store, &batch, index, |d| {
                                d.file = Some(saved);
                                d.error = None;
                            })?;
                        }
                        continue;
                    }
                    Err(_) => {
                        self.update(store, &batch, index, |d| d.error = Some(DISK.into()))?;
                        continue;
                    }
                    Ok(None) => {}
                }
            }
            if self.stale(store)? {
                break;
            }
            let tx = store.case_session()?;
            if tx.paused_since()?.is_some() || batch.current(&tx, &self.query)?.is_none() {
                break;
            }
            tx.finish()?;
            calls.push("PDF");
            match self.obtain(&batch.root, &doc) {
                Ok(plan) => self.publish(store, &batch, index, plan)?,
                Err(Failure::Unavailable(reason)) => {
                    self.update(store, &batch, index, |d| d.error = Some(reason.into()))?;
                }
                Err(Failure::Confirmation(_)) => {
                    let tx = store.case_session()?;
                    if tx.paused_since()?.is_none() && self.pause(&tx, received)? {
                        let mut case = Case::read(&tx, &self.query)?.ok_or(DISK)?;
                        case.archive.alert = self.background;
                        case.archive.entries[index].error = Some(PAUSED.into());
                        case.save(tx, self, &[])?;
                    }
                    break;
                }
            }
        }
        let tx = store.case_session()?;
        let current = Case::read(&tx, &self.query)?.ok_or(DISK)?;
        let mut view = current.view(self.as_of, false);
        if let Some(since) = tx.paused_since()? {
            view["paused_since"] = json!(since);
            view["pause"] = json!(PAUSED);
        }
        Ok(view)
    }

    fn obtain(&self, root: &Path, doc: &Document) -> std::result::Result<Plan, Failure> {
        let dir = match &self.pages {
            Some(Pages::Local(path)) => Some(path.as_path()),
            Some(Pages::Live) => None,
            None => return Err(Failure::Unavailable("Не указан источник КАД.")),
        };
        let link = pdf::link(&self.query, &doc.event, &doc.source, dir.is_none())?;
        let data = pdf::fetch(&link, dir)?;
        let folder = doc.folder.as_deref().ok_or(Failure::Unavailable(DISK))?;
        prepare(root, folder, &doc.title, &data).map_err(|_| Failure::Unavailable(DISK))
    }

    fn update(
        &self,
        store: &mut Store,
        batch: &Batch,
        index: usize,
        change: impl FnOnce(&mut Document),
    ) -> Result<bool> {
        let tx = store.case_session()?;
        let Some(mut current) = batch.current(&tx, &self.query)? else {
            return Ok(false);
        };
        change(&mut current.archive.entries[index]);
        current.save(tx, self, &[])?;
        Ok(true)
    }

    fn publish(&self, store: &mut Store, batch: &Batch, index: usize, plan: Plan) -> Result<()> {
        // До публикации запоминаем путь и отпечаток. После аварии можно
        // подтвердить уже целый файл даже без доступа к КАД.
        if !self.update(store, batch, index, |doc| {
            doc.file = Some(plan.file.clone());
            doc.received_at = Some(self.as_of);
            doc.error = Some(PUBLISHING.into());
        })? {
            return Ok(());
        }
        let tx = store.case_session()?;
        let Some(mut current) = batch.current(&tx, &self.query)? else {
            return Ok(());
        };
        current.archive.entries[index].error = plan.publish().err().map(|_| DISK.into());
        current.save(tx, self, &[])
    }

    // Фоновый процесс не пишет в поток уже отправленного ответа. Один раз
    // отдаём предупреждение через следующий разрешённый запрос владельца.
    pub(in crate::cases) fn alert(&self, store: &mut Store) -> Result<Option<Receipt>> {
        if self.background {
            return Ok(None);
        }
        let tx = store.case_session()?;
        for key in tx.keys()? {
            if let Some(mut case) = Case::read(&tx, &key)?
                && case.archive.alert
            {
                case.archive.alert = false;
                case.save(tx, self, &[])?;
                return Ok(Some(self.receipt(PAUSED.into(), Vec::new())));
            }
        }
        Ok(None)
    }
}

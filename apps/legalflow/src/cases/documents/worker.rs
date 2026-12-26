//! На время получения и сравнения файлов освобождаем базу и проверку карточек.
use super::{Case, Document, Mode, Pages, Request, Result, pdf};
use crate::cases::{Receipt, inbox, recovery, schedule};
use legalflow_archive::{Plan, prepare, recover};
use legalflow_kad::Failure;
use legalflow_mail::{Mailbox, Original};
use legalflow_storage::{CaseSession, Store};
use serde_json::{Value, json};
use std::fs::File;
use std::path::{Path, PathBuf};

mod analysis;

const DISK: &str = "Проверьте доступ к папке дела и сохранность оригинала.";
pub(super) const PUBLISHING: &str = "Запись оригинала не подтверждена. Требуется сверка файла.";

#[derive(Clone)]
struct Batch {
    root: PathBuf,
    generation: u64,
    count: usize,
}

impl Batch {
    fn current(&self, tx: &CaseSession<'_>, key: &str) -> Result<Option<Case>> {
        Ok(Case::read(tx, key)?.filter(|case| {
            case.archive.directory.as_ref() == Some(&self.root)
                && case.archive.generation == self.generation
        }))
    }
}

fn exclusive(db: &Path, wait: bool) -> Result<Option<File>> {
    let mut path = db.canonicalize()?.into_os_string();
    path.push(".pdf-lock");
    let lock = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)?;
    if wait {
        lock.lock()?;
    } else if lock.try_lock().is_err() {
        return Ok(None);
    }
    Ok(Some(lock))
}

impl Request {
    /// Возобновляем уже сохранённые вложения даже при обрыве IMAP.
    /// Оригиналы КАД восстанавливает отдельный исполнитель.
    /// Этот путь сам не загружает файлы и не меняет позицию почты.
    pub(in crate::cases) fn resume_saved(&mut self, db: &Path, store: &mut Store) -> Result<()> {
        let Some(runtime) = &self.chat.runtime else {
            return Ok(());
        };
        let Some(_lock) = exclusive(db, false)? else {
            runtime
                .queued
                .store(true, std::sync::atomic::Ordering::Relaxed);
            return Ok(());
        };
        let keys = store.case_session()?.keys()?;
        for link in keys {
            let tx = store.case_session()?;
            if !self.chat.can_collect(&tx)? {
                break;
            }
            let Some(case) = Case::read(&tx, &link)? else {
                continue;
            };
            let Some(root) = case.archive.directory.as_ref() else {
                continue;
            };
            let waiting = |doc: &Document| doc.mail.is_some() && doc.needs_reading();
            if case.mode.is_none() || !case.archive.entries.iter().any(waiting) {
                continue;
            }
            let batch = Batch {
                root: root.clone(),
                count: case.archive.entries.len(),
                generation: case.archive.generation,
            };
            tx.finish()?;
            self.query = link;
            for (index, doc) in case.archive.entries.iter().enumerate() {
                if waiting(doc) {
                    self.recover_saved(store, &batch, index, doc)?;
                }
            }
            self.complete_files(store, &batch, None)?;
        }
        Ok(())
    }

    fn recover_saved(
        &self,
        store: &mut Store,
        batch: &Batch,
        index: usize,
        doc: &Document,
    ) -> Result<bool> {
        let Some(file) = &doc.file else {
            return Ok(false);
        };
        match recover(&batch.root, file) {
            Ok(Some(relative)) => {
                if doc.error.is_some() || relative != file.path {
                    let mut saved = file.clone();
                    saved.path = relative;
                    self.update(store, batch, index, |d| {
                        d.file = Some(saved);
                        d.error = None;
                    })?;
                }
                Ok(true)
            }
            outcome => {
                self.update(store, batch, index, |d| d.error = Some(DISK.into()))?;
                Ok(outcome.is_err())
            }
        }
    }

    pub(in crate::cases) fn download(
        &self,
        db: &Path,
        store: &mut Store,
        calls: &mut Vec<&str>,
        received: &mut Vec<Receipt>,
        mut mailbox: Option<&mut Mailbox>,
    ) -> Result<Value> {
        let service_pdf = self.intake_only && self.action == super::Action::Documents;
        let lock = exclusive(db, !service_pdf && self.action != super::Action::Inbox);
        let tx = store.case_session()?;
        let Some(mut case) = Case::read(&tx, &self.query)? else {
            return Ok(json!({"warning": "Сначала выберите дело."}));
        };
        // Недоступный архив не отменяет уже принятые сведения письма.
        // Занятая блокировка означает, что чтение ещё может изменить часы.
        if let Some(server) = &mailbox
            && (case.archive.directory.is_none() || !matches!(lock, Ok(Some(_))))
        {
            if case.archive.bound() {
                for doc in &mut case.archive.entries {
                    if doc.file.is_none()
                        && doc.error.is_none()
                        && let Some(mail) = &doc.mail
                        && !matches!(mail.original, Original::Link(_))
                        && (lock.is_err() || !server.attachment_present(mail))
                    {
                        doc.error = Some("Вложение недоступно. Повторите получение.".into());
                    }
                }
            }
            case.put(&tx)?;
            let mut view = case.finish_files(&tx, self)?;
            if lock.is_err() {
                view["archive_error"] = json!("Не удалось начать получение оригиналов.");
            }
            if let Some(since) = tx.paused_since()? {
                view["paused_since"] = json!(since);
                view["pause"] = json!(recovery::warning(&tx, self.as_of)?);
            }
            tx.finish()?;
            drop(lock);
            self.dispatch(store, &mut view, received)?;
            return Ok(view);
        }
        let mut lock = lock?;
        if service_pdf && lock.is_none() {
            return Ok(json!({"archive_busy":true}));
        }
        let Some(root) = case.archive.directory.clone() else {
            return case.view(&tx, self.as_of, false);
        };
        if let Some(server) = &mailbox
            && case.archive.overlaps(server.directory())
        {
            return Err("Папка дела пересекается с ящиком.".into());
        }
        let generation = case.archive.generation;
        let count = case.archive.entries.len();
        let (expected, limit) = self.batch.unwrap_or((generation, count));
        if generation != expected || limit > count || lock.is_none() {
            return case.view(&tx, self.as_of, false);
        }
        let batch = Batch {
            root,
            generation,
            count: limit,
        };
        tx.finish()?;
        let offline = self.pages.is_none() && mailbox.is_none();
        let first = if service_pdf {
            batch.count.saturating_sub(1)
        } else {
            0
        };
        for index in (first..batch.count).rev() {
            let tx = store.case_session()?;
            let Some(current) = batch.current(&tx, &self.query)? else {
                break;
            };
            let doc = current.archive.entries[index].clone();
            tx.finish()?;
            if doc.folder.is_none() || (!offline && doc.mail.is_some() != mailbox.is_some()) {
                continue;
            }
            if self.recover_saved(store, &batch, index, &doc)? || offline {
                continue;
            }
            let attachment = doc
                .mail
                .as_ref()
                .is_some_and(|m| !matches!(m.original, Original::Link(_)));
            let _guard = self.document_guard(db)?;
            if !attachment {
                if self.stale(store)? {
                    break;
                }
                let tx = store.case_session()?;
                if service_pdf && !self.chat.can_collect(&tx)?
                    || tx.paused_since()?.is_some()
                    || batch.current(&tx, &self.query)?.is_none_or(|case| {
                        case.mode.is_none()
                            || (doc.mail.is_none() && case.mode != Some(Mode::Monitor))
                    })
                {
                    continue;
                }
                tx.finish()?;
                calls.push("PDF");
            }
            match self.obtain(&batch.root, &doc, mailbox.as_deref_mut()) {
                Ok(plan) => self.publish(store, &batch, index, plan, None)?,
                Err(Failure::Unavailable(reason)) => {
                    self.update(store, &batch, index, |d| d.error = Some(reason.into()))?;
                }
                Err(Failure::Confirmation(block)) => {
                    let tx = store.case_session()?;
                    if tx.paused_since()?.is_none()
                        && self.pause(&tx, &self.query, Some(index), &block)?
                    {
                        let mut case = Case::read(&tx, &self.query)?.ok_or(DISK)?;
                        let warning = recovery::warning(&tx, self.as_of)?;
                        case.archive.entries[index].error = Some(warning);
                        case.save(tx)?;
                    }
                }
            }
        }
        if service_pdf {
            // Пока старый акт разбирается, новое вложение может попасть в дело.
            drop(lock.take());
        }
        let mut view = self.complete_files(store, &batch, None)?;
        drop(lock);
        self.dispatch(store, &mut view, received)?;
        Ok(view)
    }

    fn complete_files(
        &self,
        store: &mut Store,
        batch: &Batch,
        recovery: Option<(&str, usize)>,
    ) -> Result<Value> {
        let tx = store.case_session()?;
        let Some(snapshot) = batch.current(&tx, &self.query)? else {
            return Ok(json!({"superseded": true}));
        };
        tx.finish()?;
        let background =
            recovery.is_none() && self.intake_only && self.action == super::Action::Documents;
        let selected = |index, doc: &Document| {
            if !self.intake_only {
                true
            } else if let Some((_, target)) = recovery {
                index == target
            } else if background {
                index + 1 == batch.count
            } else {
                doc.mail.is_some()
            }
        };
        let results =
            snapshot
                .archive
                .read_saved(&batch.root, batch.count, selected, |sha, bytes| {
                    analysis::schedule(self, store, batch, &snapshot, sha, bytes)
                })?;
        let _lock = if background {
            let runtime = self.chat.runtime.as_ref().ok_or(DISK)?;
            let lock = exclusive(&runtime.db, true)?;
            let verified = results
                .local()
                .map(|(sha, _)| sha.to_owned())
                .collect::<Vec<_>>();
            if !snapshot.archive.unchanged(&verified) {
                return Ok(json!({"archive_busy":true}));
            }
            lock
        } else {
            None
        };
        let tx = store.case_session()?;
        let Some(mut current) = batch.current(&tx, &self.query)? else {
            return Ok(json!({"superseded": true}));
        };
        if let Some((start, index)) = recovery {
            let doc = &current.archive.entries[index];
            if tx.paused_since()?.as_deref() != Some(start)
                || doc.file.is_none()
                || doc.error.is_some()
            {
                return Ok(json!({"paused_since": tx.paused_since()?}));
            }
            tx.resume(start, &schedule::stamp(self.as_of))?;
        }
        analysis::record_local(&tx, &current, &results)?;
        current.archive.attach(results, batch.count);
        let mut req = self.clone();
        if background {
            req.as_of = current.as_of(req.as_of);
        }
        current.reconcile_pdfs(&tx, &req)?;
        current.put(&tx)?;
        let mut view = current.finish_files(&tx, &req)?;
        if let Some(since) = tx.paused_since()? {
            view["paused_since"] = json!(since);
            view["pause"] = json!(recovery::warning(&tx, self.as_of)?);
        }
        tx.finish()?;
        Ok(view)
    }

    // Уже держим очередь КАД. Не ждём занятой записи PDF под этой
    // блокировкой. После снятия с контроля проверяем только доступ к акту.
    pub(in crate::cases) fn check_pdf(
        &self,
        db: &Path,
        store: &mut Store,
        start: &str,
        target: &mut recovery::Recovery,
        index: usize,
        restored: &mut Vec<Value>,
    ) -> Result<bool> {
        let Some(_lock) = exclusive(db, false)? else {
            return Ok(false);
        };
        let tx = store.case_session()?;
        let Some(case) = Case::read(&tx, &target.query)? else {
            return Ok(false);
        };
        let Some(doc) = case.archive.entries.get(index) else {
            return Ok(false);
        };
        let mut request = self.clone();
        if doc.mail.is_some() && self.intake_only {
            let Some(dir) = &self.mail_root else {
                return Ok(false);
            };
            if inbox::overlaps_archive(&tx, dir)? {
                return Ok(false);
            }
            request.pages = Some(Pages::Local(dir.clone()));
        }
        if request.pages.is_none()
            || case.mode.is_none()
            || tx.paused_since()?.as_deref() != Some(start)
            || doc.mail.as_ref().is_some_and(|mail| {
                !matches!(mail.original, Original::Link(_))
                    || !matches!(request.pages, Some(Pages::Local(_)))
            })
        {
            return Ok(false);
        }
        tx.finish()?;
        request.query.clone_from(&target.query);
        if doc.mail.is_none() && case.mode == Some(Mode::MailOnly) {
            // Команда владельца относится к этому перерыву. Не готовим
            // запись в архив и не применяем текст акта к делу.
            let reply = request.read_original(doc, None).map(drop);
            let tx = store.case_session()?;
            if tx.paused_since()?.as_deref() == Some(start) {
                match reply {
                    Ok(()) => tx.resume(start, &schedule::stamp(self.as_of))?,
                    Err(Failure::Confirmation(block)) => {
                        target.repeat(&tx, start, self.as_of, &block)?;
                    }
                    Err(Failure::Unavailable(_)) => return Ok(true),
                }
                tx.finish()?;
            }
            return Ok(true);
        }
        let batch = Batch {
            root: case.archive.directory.ok_or(DISK)?,
            generation: case.archive.generation,
            count: case.archive.entries.len(),
        };
        let saved = doc.file.as_ref().and_then(|file| {
            if target.verified.as_ref() == Some(&file.sha256) {
                recover(&batch.root, file).ok().flatten()
            } else {
                None
            }
        });
        let called = saved.is_none();
        if let Some(path) = saved {
            request.update(store, &batch, index, |d| {
                if let Some(file) = &mut d.file {
                    file.path = path;
                    d.error = None;
                }
            })?;
        } else {
            match request.obtain(&batch.root, doc, None) {
                Ok(plan) => request.publish(store, &batch, index, plan, Some(target))?,
                Err(Failure::Confirmation(block)) => {
                    let tx = store.case_session()?;
                    if tx.paused_since()?.as_deref() == Some(start) {
                        target.repeat(&tx, start, self.as_of, &block)?;
                        tx.finish()?;
                    }
                    return Ok(true);
                }
                Err(Failure::Unavailable(_)) => return Ok(true),
            }
        }
        restored.push(request.complete_files(store, &batch, Some((start, index)))?);
        Ok(called)
    }

    fn obtain(
        &self,
        root: &Path,
        doc: &Document,
        mailbox: Option<&mut Mailbox>,
    ) -> std::result::Result<Plan, Failure> {
        let data = self.read_original(doc, mailbox)?;
        let folder = doc.folder.as_deref().ok_or(Failure::Unavailable(DISK))?;
        prepare(root, folder, &doc.title, &data).map_err(|_| Failure::Unavailable(DISK))
    }

    fn read_original(
        &self,
        doc: &Document,
        mailbox: Option<&mut Mailbox>,
    ) -> std::result::Result<Vec<u8>, Failure> {
        let data = match (&doc.mail, mailbox) {
            (Some(notice), Some(server)) if !matches!(notice.original, Original::Link(_)) => {
                let data = server.attachment(notice).map_err(Failure::Unavailable)?;
                if !pdf::complete(&data) {
                    return Err(Failure::Unavailable("Проверьте PDF во вложении."));
                }
                data
            }
            (_, mailbox) => {
                let dir = match (&self.pages, mailbox) {
                    (Some(Pages::Local(path)), None) => Some(path.as_path()),
                    (Some(Pages::Live), None) => None,
                    (None, Some(server)) => Some(server.directory()),
                    _ => return Err(Failure::Unavailable("Не указан источник КАД.")),
                };
                let link = pdf::link(&self.query, &doc.event, &doc.source, dir.is_none())?;
                pdf::fetch(&link, dir, &self.home)?
            }
        };
        if let Some(file) = &doc.file
            && !file.matches(&data)
        {
            return Err(Failure::Unavailable(
                "Получен другой файл. Сверьте его с прежним оригиналом.",
            ));
        }
        Ok(data)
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
        current.save(tx)?;
        Ok(true)
    }

    fn publish(
        &self,
        store: &mut Store,
        batch: &Batch,
        index: usize,
        plan: Plan,
        target: Option<&mut recovery::Recovery>,
    ) -> Result<()> {
        // До публикации запоминаем путь и отпечаток. После аварии можно
        // подтвердить уже целый файл даже без доступа к КАД.
        if !self.begin_publication(store, batch, index, &plan, target)? {
            return Ok(());
        }
        let error = plan.publish().err().map(|_| DISK.into());
        self.update(store, batch, index, |doc| doc.error = error)?;
        Ok(())
    }

    fn begin_publication(
        &self,
        store: &mut Store,
        batch: &Batch,
        index: usize,
        plan: &Plan,
        target: Option<&mut recovery::Recovery>,
    ) -> Result<bool> {
        let tx = store.case_session()?;
        let Some(mut current) = batch.current(&tx, &self.query)? else {
            return Ok(false);
        };
        if let Some(target) = target {
            let Some(start) = self.restore.map(schedule::stamp) else {
                return Ok(false);
            };
            if target.query != self.query || target.pdf != Some(index) {
                return Ok(false);
            }
            target.verified = Some(plan.file.sha256.clone());
            tx.set_recovery(&start, &serde_json::to_string(target)?)?;
        }
        let doc = &mut current.archive.entries[index];
        doc.file = Some(plan.file.clone());
        doc.received_at.get_or_insert(self.as_of);
        doc.error = Some(PUBLISHING.into());
        current.save(tx)?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cases::Action;

    #[test]
    fn interrupted_publication_recovers_offline_even_after_stop() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().canonicalize()?;
        let db = root.join("demo.db");
        let mut store = Store::open(&db)?;
        let mut req: Request =
            serde_json::from_str(include_str!("../../../../../examples/case.json"))?;
        let mut messages = Vec::new();
        let opened = req.process(&mut store, &mut vec![], &mut messages, |_| unreachable!())?;
        req.query = opened["link"].as_str().unwrap().into();
        let tx = store.case_session()?;
        let mut case = Case::read(&tx, &req.query)?.unwrap();
        let dir = root.join("Дело");
        std::fs::create_dir(&dir)?;
        case.archive.directory = Some(dir.clone());
        let title = "2030-01-10 Определение";
        let folder = "01 Первая инстанция";
        for id in ["a40", "a41"] {
            case.archive.entries.push(Document {
                pdf: None,
                mail: None,
                title: title.into(),
                event: id.into(),
                folder: Some(folder.into()),
                source: format!("https://kad.arbitr.ru/PdfDocument/romashka11/{id}/a.pdf"),
                original_name: "a.pdf".into(),
                file: None,
                error: None,
                published: None,
                received_at: None,
            });
        }
        case.save(tx)?;
        let batch = Batch {
            root: dir.clone(),
            count: 2,
            generation: 0,
        };
        let data = b"original";
        let plan = prepare(&dir, folder, title, data)?;
        assert!(req.begin_publication(&mut store, &batch, 0, &plan, None)?);
        plan.publish()?;
        drop(store);

        let mut store = Store::open(&db)?;
        let tx = store.case_session()?;
        tx.pause("2030-01-15T06:00:00Z", "Пауза")?;
        tx.finish()?;
        req.action = Action::Stop;
        req.process(&mut store, &mut vec![], &mut vec![], |_| unreachable!())?;
        req.action = Action::Documents;
        req.pages = Some(Pages::Local(root));
        let mut calls = Vec::new();
        let view = req.download(&db, &mut store, &mut calls, &mut messages, None)?;
        assert!(calls.is_empty());
        assert_eq!(messages.len(), 1);
        assert_eq!(view["confirmed"], opened["confirmed"]);
        let file = dir.join(view["documents"][0]["path"].as_str().unwrap());
        assert_eq!(std::fs::read(&file)?, data);
        assert_eq!(std::fs::read_dir(file.parent().unwrap())?.count(), 1);
        std::fs::write(file, b"manual")?;
        let changed = req.download(&db, &mut store, &mut calls, &mut messages, None)?;
        let missing = &changed["documents"][0];
        assert!(missing["error"].is_string());
        assert!(missing["path"].is_null());
        assert_eq!(missing["last_path"], view["documents"][0]["path"]);
        assert!(calls.is_empty());
        Ok(())
    }

    #[test]
    fn an_attachment_published_before_interruption_recovers_without_mail() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().canonicalize()?;
        let db = root.join("db");
        let folder = root.join("Дело");
        std::fs::create_dir(&folder)?;
        let server = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/mail");
        let mut open: Request =
            serde_json::from_str(include_str!("../../../../../examples/case.json"))?;
        open.folder = Some(folder.clone());
        let mut store = Store::open(&db)?;
        let mut view = open.process(&mut store, &mut vec![], &mut vec![], |_| unreachable!())?;
        open.start_downloads(&db, &mut store, &mut view);
        let form = include_str!("../../../../../examples/inbox.json");
        let lock = exclusive(&db, true)?;
        let input: Request = serde_json::from_str(form)?;
        let first: Value = serde_json::from_str(&input.inbox(&db, &server)?)?;
        assert_eq!(first["received"].as_array().unwrap().len(), 1);
        drop(lock);
        let mut retry: Request = serde_json::from_str(form)?;
        retry.query = view["link"].as_str().unwrap().into();
        retry.action = Action::MailFiles;
        let batch = Batch {
            root: folder.clone(),
            count: 2,
            generation: 0,
        };
        let tx = store.case_session()?;
        let case = Case::read(&tx, &retry.query)?.unwrap();
        let attachment = &case.archive.entries[1];
        assert_eq!(attachment.mail.as_ref().unwrap().uid, 2);
        tx.finish()?;
        let data = b"saved attachment";
        let dir = attachment.folder.as_deref().unwrap();
        let plan = prepare(&folder, dir, &attachment.title, data)?;
        assert!(retry.begin_publication(&mut store, &batch, 1, &plan, None)?);
        plan.publish()?;
        drop(store);

        let missing = root.join("offline");
        std::fs::create_dir(&missing)?;
        let mut store = Store::open(&db)?;
        let tx = store.case_session()?;
        tx.pause("2030-01-15T10:00:00Z", "Пауза")?;
        tx.finish()?;
        drop(store);
        let result: Value = serde_json::from_str(&retry.inbox(&db, &missing)?)?;
        assert_eq!(result["mail_log"], json!([]));
        assert_eq!(result["received"], json!([]));
        let path = result["cases"][0]["documents"][1]["path"].as_str().unwrap();
        assert_eq!(std::fs::read(folder.join(path))?, data);
        assert_eq!(
            std::fs::read_dir(folder.join("03 Суд").join(dir))?.count(),
            1
        );
        Ok(())
    }
}

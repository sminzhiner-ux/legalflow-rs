//! Очередь при каждом выборе перечитывает состояние дела. Старые записи
//! проверяем даже без КАД. Запрос к источнику возможен только на учебном томе.
use super::{Case, Mode, Request, Result};
use crate::cases::{Action, calendar::Session, inbox};
use chrono::{DateTime, NaiveDate, Utc};
use legalflow_storage::Store;
use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::Receiver;
use std::time::Duration;

type Entry = (String, u64, usize);

#[derive(Default)]
pub(in crate::cases) struct Retrieval {
    tried: BTreeSet<Entry>,
    reading: BTreeSet<Entry>,
}

impl Retrieval {
    pub(in crate::cases) fn wake(&mut self, reset: bool) {
        // Незавершённый разбор проверяем при следующем сигнале. Утерянный
        // оригинал повторно запрашиваем только со следующего обхода.
        self.reading.clear();
        if reset {
            self.tried.clear();
        }
    }

    fn newest(&self, req: &Request, store: &mut Store) -> Result<Option<(Entry, bool)>> {
        let runtime = req.chat.runtime.as_ref().ok_or("Нет службы.")?;
        let dir = req.isolated_pages().and_then(|path| {
            (path.is_absolute() && !path.symlink_metadata().ok()?.is_symlink())
                .then(|| path.canonicalize().ok())
                .flatten()
        });
        let tx = store.case_session()?;
        if !req.chat.can_collect(&tx)? {
            return Ok(None);
        }
        let online = if let Some(dir) = dir {
            tx.paused_since()?.is_none()
                && inbox::separate(&runtime.db, &dir)?
                && !inbox::overlaps_archive(&tx, &dir)?
                && !runtime
                    .mail
                    .canonicalize()
                    .is_ok_and(|mail| super::overlaps(Some(&mail), &dir))
        } else {
            false
        };
        let mut latest: Option<(u8, Option<NaiveDate>, Entry, bool)> = None;
        for link in tx.keys()? {
            let Some(case) = Case::read(&tx, &link)? else {
                continue;
            };
            if case.mode.is_none() || !case.archive.bound() {
                continue;
            }
            let fetch = online && case.mode == Some(Mode::Monitor);
            for (index, doc) in case.archive.entries.iter().enumerate().rev() {
                if doc.folder.is_none() || doc.mail.is_some() || !fetch && doc.file.is_none() {
                    continue;
                }
                let entry = (link.clone(), case.archive.generation, index);
                let retry = doc.error.is_none() && doc.needs_reading();
                if self.reading.contains(&entry) || self.tried.contains(&entry) && !retry {
                    continue;
                }
                let priority = match (&doc.file, &doc.error) {
                    (None, None) => 2,
                    (_, Some(_)) => 1,
                    _ => 0,
                };
                let candidate = (priority, doc.published, entry, fetch);
                if latest.as_ref().is_none_or(|old| candidate > *old) {
                    latest = Some(candidate);
                }
            }
        }
        Ok(latest.map(|(_, _, entry, fetch)| (entry, fetch)))
    }

    pub(in crate::cases) fn next(
        &mut self,
        mut req: Request,
        store: &mut Store,
        calls: &mut Vec<String>,
    ) -> Result<bool> {
        let Some((entry, fetch)) = self.newest(&req, store)? else {
            return Ok(false);
        };
        let (link, generation, index) = &entry;
        req.query.clone_from(link);
        req.action = Action::Documents;
        req.batch = Some((*generation, index + 1));
        req.intake_only = true;
        if !fetch {
            req.pages = None;
        }
        let runtime = req.chat.runtime.as_ref().ok_or("Нет службы.")?;
        let mut pdf_calls = Vec::new();
        let view = req.download(&runtime.db, store, &mut pdf_calls, &mut Vec::new(), None)?;
        calls.extend(pdf_calls.into_iter().map(str::to_owned));
        if view["archive_busy"] != true {
            self.reading.insert(entry.clone());
            self.tried.insert(entry);
        }
        Ok(true)
    }
}

// Отдельное соединение. Получение PDF не удерживает поток обхода и почты.
// Сигнал содержит время и признак начала нового обхода. Без сигнала и
// без работы не открываем базу и не читаем список дел.
pub(in crate::cases) fn serve(
    runtime: Session,
    network: bool,
    wake: Receiver<(DateTime<Utc>, bool)>,
) {
    let mut queue = Retrieval::default();
    let mut pending = None;
    while !runtime.stop.load(Ordering::Relaxed) {
        let wait = if pending.is_some() {
            Duration::from_millis(500)
        } else {
            Duration::from_secs(1)
        };
        match wake.recv_timeout(wait) {
            Ok((now, reset)) => {
                queue.wake(reset);
                pending = Some(now);
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => (),
        }
        let Some(now) = pending.take() else {
            continue;
        };
        let mut next = || -> Result<bool> {
            let mut req = Request::settings(&runtime.source, runtime.now(now), None)?;
            req.chat.network = network;
            req.chat.runtime = Some(Arc::new(runtime.clone()));
            let mut store = Store::open(&runtime.db)?;
            queue.next(req, &mut store, &mut Vec::new())
        };
        match next() {
            Ok(true) => pending = Some(now),
            Ok(false) => (),
            Err(_) => eprintln!("Проверьте получение оригинала из КАД."),
        }
    }
}

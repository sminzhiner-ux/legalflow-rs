//! Только учебные страницы из отдельного браузера. Один оригинал за проход.
//! Новые акты выбираем заново перед каждым чтением, включая после перезапуска.
use super::{Case, Mode, Request, Result};
use crate::cases::{Action, inbox};
use chrono::NaiveDate;
use legalflow_storage::Store;
use std::collections::BTreeSet;

type Entry = (String, u64, usize);

#[derive(Default)]
pub(in crate::cases) struct Retrieval {
    tried: BTreeSet<Entry>,
    pub(in crate::cases) more: bool,
}

impl Retrieval {
    fn newest(&self, req: &Request, store: &mut Store) -> Result<Option<Entry>> {
        let Some(path) = req.isolated_pages() else {
            return Ok(None);
        };
        let runtime = req.chat.runtime.as_ref().ok_or("Нет службы.")?;
        let dir = path.canonicalize()?;
        let tx = store.case_session()?;
        if !req.chat.can_collect(&tx)? || tx.paused_since()?.is_some() {
            return Ok(None);
        }
        if !path.is_absolute()
            || path.symlink_metadata()?.is_symlink()
            || !inbox::separate(&runtime.db, &dir)?
            || inbox::overlaps_archive(&tx, &dir)?
            || runtime
                .mail
                .canonicalize()
                .is_ok_and(|mail| super::overlaps(Some(&mail), &dir))
        {
            return Err("Сверьте каталог ответов КАД.".into());
        }
        let mut latest: Option<(bool, Option<NaiveDate>, Entry)> = None;
        for link in tx.keys()? {
            let Some(case) = Case::read(&tx, &link)? else {
                continue;
            };
            if case.mode != Some(Mode::Monitor) || !case.archive.bound() {
                continue;
            }
            for (index, doc) in case.archive.entries.iter().enumerate().rev() {
                if doc.folder.is_none()
                    || doc.mail.is_some()
                    || doc.file.is_some() && doc.error.is_none()
                {
                    continue;
                }
                let entry = (link.clone(), case.archive.generation, index);
                if self.tried.contains(&entry) {
                    continue;
                }
                let priority = (doc.error.is_none(), doc.published, entry);
                if latest.as_ref().is_none_or(|old| priority > *old) {
                    latest = Some(priority);
                }
            }
        }
        Ok(latest.map(|(_, _, entry)| entry))
    }

    pub(in crate::cases) fn next(
        &mut self,
        mut req: Request,
        store: &mut Store,
        calls: &mut Vec<String>,
    ) -> Result<()> {
        self.more = false;
        let Some(entry) = self.newest(&req, store)? else {
            return Ok(());
        };
        let (link, generation, index) = &entry;
        req.query.clone_from(link);
        req.action = Action::Documents;
        req.batch = Some((*generation, index + 1));
        req.intake_only = true;
        let runtime = req.chat.runtime.as_ref().ok_or("Нет службы.")?;
        let mut pdf_calls = Vec::new();
        let view = req.download(&runtime.db, store, &mut pdf_calls, &mut Vec::new(), None)?;
        calls.extend(pdf_calls.into_iter().map(str::to_owned));
        if view["archive_busy"] != true {
            self.tried.insert(entry);
        }
        self.more = true;
        Ok(())
    }
}

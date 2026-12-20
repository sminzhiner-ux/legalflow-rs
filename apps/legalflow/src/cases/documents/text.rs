//! Чтение файла не удерживает SQLite. При записи проверяем привязку заново.
use super::{Archive, Case, Request, Result};
use crate::cases::Receipt;
use legalflow_matching::pdf::{Document, Row, Text};
use legalflow_storage::CaseSession;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::Path;

#[derive(Clone, Default, Deserialize, Serialize)]
pub(super) struct Reading {
    #[serde(flatten)]
    text: Text,
    #[serde(skip_serializing_if = "Option::is_none")]
    hearing: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    review: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    retry: Option<String>,
}

pub(super) struct Readings(BTreeMap<String, Reading>);

impl Archive {
    pub(super) fn read_saved(&self, root: &Path, count: usize) -> Readings {
        let mut cache = BTreeMap::new();
        for doc in &self.entries[..count] {
            if let (Some(file), Some(pdf)) = (&doc.file, &doc.pdf)
                && pdf.retry.is_none()
            {
                cache.insert(file.sha256.clone(), pdf.text.clone());
            }
        }
        let mut results = BTreeMap::new();
        for doc in &self.entries[..count] {
            let Some(file) = &doc.file else {
                continue;
            };
            if doc.error.is_some() || doc.pdf.as_ref().is_some_and(|p| p.retry.is_none()) {
                continue;
            }
            if results.contains_key(&file.sha256) {
                continue;
            }
            let parsed = match file.read_verified(root) {
                Ok(bytes) => match cache.get(&file.sha256) {
                    Some(previous) => Ok(previous.clone()),
                    None => legalflow_pdf::read(&bytes),
                },
                Err(_) => Err("Не подтверждено содержимое оригинала в папке дела."),
            };
            let mut reading = Reading::default();
            match parsed {
                Ok(text) => reading.text = text,
                Err(reason) => reading.retry = Some(reason.into()),
            }
            results.insert(file.sha256.clone(), reading);
        }
        Readings(results)
    }

    pub(super) fn attach(&mut self, results: Readings, count: usize) {
        for doc in &mut self.entries[..count] {
            if doc.error.is_none()
                && doc.pdf.as_ref().is_none_or(|p| p.retry.is_some())
                && let Some(file) = &doc.file
                && let Some(reading) = results.0.get(&file.sha256)
            {
                doc.pdf = Some(reading.clone());
            }
        }
    }
}

impl Case {
    // Сохранённый текст может прийти раньше строки с заседанием. Повторяем
    // только сопоставление неподтверждённых документов, не чтение файла.
    pub(in crate::cases) fn reconcile_pdfs(&mut self, tx: &CaseSession<'_>) -> Result<()> {
        let pending = |doc: &super::Document| {
            doc.error.is_none()
                && doc.pdf.as_ref().is_some_and(|r| {
                    r.hearing.is_none() && r.retry.is_none() && r.text.warning.is_none()
                })
        };
        if !self.archive.entries.iter().any(pending) {
            return Ok(());
        }
        let histories = self
            .hearings(tx)?
            .iter()
            .map(|id| tx.hearing(id).map(|pair| pair.0))
            .collect::<Result<Vec<_>>>()?;
        let key = self.profile.key();
        let section = self
            .profile
            .proceeding_id
            .strip_prefix("kad-")
            .or(self.archive.current.as_deref());
        for doc in &mut self.archive.entries {
            if !pending(doc) {
                continue;
            }
            let (Some(file), Some(at), Some(reading)) = (&doc.file, doc.received_at, &mut doc.pdf)
            else {
                continue;
            };
            let rows: Vec<_> = self
                .kad
                .history()
                .iter()
                .chain(self.mail.history())
                .filter(|s| s.event.id == doc.event)
                .map(|s| {
                    let e = &s.event;
                    Row {
                        date: e.date,
                        section: e
                            .instance
                            .as_ref()
                            .map(|i| (i.id.as_str(), i.court.as_str(), i.stage.as_str())),
                        session: e.hearing.as_ref().map(|h| (h.id.as_str(), h.order)),
                        disputed: s.review.is_some(),
                    }
                })
                .collect();
            if reading.text.findings.is_empty() && rows.iter().all(|r| r.session.is_none()) {
                continue;
            }
            let input = Document {
                case_key: &key,
                section,
                stage: &self.profile.stage,
                event: &doc.event,
                digest: &file.sha256,
                received_at: at,
            };
            match input.reconcile(&reading.text, &rows, &histories) {
                Ok(matched) => {
                    tx.record_text(&matched)?;
                    reading.hearing = Some(matched.id.hearing_id.clone());
                    reading.review = matched.warning;
                }
                Err(reason) => reading.review = Some(reason.to_owned()),
            }
        }
        Ok(())
    }

    pub(in crate::cases) fn finish_files(
        &mut self,
        tx: &CaseSession<'_>,
        request: &Request,
        received: &mut Vec<Receipt>,
    ) -> Result<Value> {
        let start = received.len();
        if !request.background && request.chat.permitted() {
            self.deliver(tx, request, received)?;
        }
        if received.len() != start {
            self.put(tx, request, &received[start..])?;
        }
        let mut view = self.view(request.as_of, false);
        self.add_plan(tx, request.as_of, &mut view)?;
        Ok(view)
    }
}

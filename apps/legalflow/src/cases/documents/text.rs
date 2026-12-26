//! Чтение файла не удерживает SQLite. При записи проверяем привязку заново.
use super::{Archive, Case, Request, Result};
use crate::notifications::{Selection, queue_updates, select};
use legalflow_hearings::Source;
use legalflow_matching::pdf::{Document, Row, Text};
use legalflow_matching::{History, Link};
use legalflow_storage::CaseSession;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

#[derive(Clone, Default, Deserialize, Serialize)]
pub(super) struct Reading {
    #[serde(default)]
    instruction_version: u8,
    #[serde(flatten)]
    pub(super) text: Text,
    #[serde(skip_serializing_if = "Option::is_none")]
    hearing: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    affected: BTreeSet<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    review: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    retry: Option<String>,
}

const INSTRUCTIONS: u8 = 2;

impl Reading {
    fn parsed(parsed: std::result::Result<Text, &'static str>) -> Self {
        match parsed {
            Ok(text) => Self {
                text,
                instruction_version: INSTRUCTIONS,
                ..Self::default()
            },
            Err(reason) => Self {
                retry: Some(reason.into()),
                ..Self::default()
            },
        }
    }

    pub(super) fn manual_review(&self) -> bool {
        self.text.warning.is_some() || self.review.is_some()
    }

    pub(super) fn old_orders(&self) -> bool {
        self.instruction_version != INSTRUCTIONS
            && (!self.text.instructions.is_empty()
                || self.hearing.is_none() && !self.text.findings.is_empty())
    }
}

pub(super) struct Readings(BTreeMap<String, Reading>);

impl Readings {
    pub(super) fn local(&self) -> impl Iterator<Item = (&str, bool)> {
        self.0
            .iter()
            .map(|(sha, reading)| (sha.as_str(), reading.retry.is_none()))
    }

    pub(super) fn single(sha: String, parsed: std::result::Result<Text, &'static str>) -> Self {
        Self(BTreeMap::from([(sha, Reading::parsed(parsed))]))
    }
}

impl super::Document {
    pub(super) fn needs_reading(&self) -> bool {
        self.file.is_some()
            && self
                .pdf
                .as_ref()
                .is_none_or(|p| p.retry.is_some() || p.old_orders())
    }
}

pub(super) fn rows<'a>(
    kad: &'a super::super::Stream,
    mail: &'a super::super::Stream,
    event: &str,
) -> Vec<Row<'a>> {
    kad.history()
        .iter()
        .chain(mail.history())
        .filter(|s| s.event.id == event)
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
        .collect()
}

impl Archive {
    pub(in crate::cases) fn unchanged(&self, digests: &[String]) -> bool {
        digests.iter().all(|digest| {
            self.entries.iter().any(|doc| {
                doc.error.is_none()
                    && doc.file.as_ref().is_some_and(|file| {
                        file.sha256 == *digest
                            && self
                                .directory
                                .as_deref()
                                .is_some_and(|root| file.read_verified(root).is_ok())
                    })
            })
        })
    }

    /// Все оригиналы действующего акта, в том числе до чтения текста.
    pub(in crate::cases) fn grounds(&self, history: &History) -> Option<Vec<String>> {
        let order = history.hearing().current_order();
        let mut files = BTreeSet::new();
        for (report, _) in history.records().filter(|(r, _)| r.order == order) {
            let expected = matches!(report.source, Source::Pdf | Source::ActText);
            let mut found = false;
            for doc in &self.entries {
                if report.act_id.as_ref() != Some(&doc.event) {
                    continue;
                }
                // Почта при извлечении сверяет исходную MIME-часть.
                // Разрешение владельца относится к декодированному файлу.
                if let Some(mail) = &doc.mail
                    && !matches!(mail.original, legalflow_mail::Original::Link(_))
                {
                    doc.file.as_ref()?;
                }
                if let Some(file) = &doc.file {
                    if doc.error.is_some() {
                        return None;
                    }
                    files.insert(file.sha256.clone());
                    found = true;
                }
            }
            if expected && !found {
                return None;
            }
        }
        Some(files.into_iter().collect())
    }

    pub(super) fn pdf_owners(&self) -> BTreeMap<String, BTreeSet<String>> {
        let mut owners = BTreeMap::<_, BTreeSet<_>>::new();
        for doc in &self.entries {
            if let Some(file) = &doc.file {
                owners
                    .entry(file.sha256.clone())
                    .or_default()
                    .insert(doc.event.clone());
            }
        }
        owners
    }

    pub(super) fn section<'a>(&'a self, proceeding: &'a str) -> Option<&'a str> {
        proceeding.strip_prefix("kad-").or(self.current.as_deref())
    }

    pub(super) fn read_saved(
        &self,
        root: &Path,
        count: usize,
        selected: impl Fn(usize, &super::Document) -> bool,
        mut defer: impl FnMut(&str, &[u8]) -> Result<bool>,
    ) -> Result<Readings> {
        let mut cache = BTreeMap::new();
        let mut prior = BTreeSet::new();
        for doc in &self.entries {
            if let (Some(file), Some(pdf)) = (&doc.file, &doc.pdf)
                && pdf.retry.is_none()
            {
                prior.insert(&file.sha256);
            }
        }
        for doc in &self.entries[..count] {
            if let (Some(file), Some(pdf)) = (&doc.file, &doc.pdf)
                && doc.error.is_none()
                && pdf.retry.is_none()
                && pdf.instruction_version == INSTRUCTIONS
            {
                cache.insert(file.sha256.clone(), pdf.text.clone());
            }
        }
        let mut results = BTreeMap::new();
        let mut deferred = BTreeSet::new();
        for (index, doc) in self.entries[..count].iter().enumerate() {
            if !selected(index, doc) {
                continue;
            }
            let Some(file) = &doc.file else {
                continue;
            };
            if doc.error.is_some() || !doc.needs_reading() {
                continue;
            }
            if results.contains_key(&file.sha256) || deferred.contains(&file.sha256) {
                continue;
            }
            let parsed = match file.read_verified(root) {
                Ok(bytes) => match cache.get(&file.sha256) {
                    Some(previous) => Ok(previous.clone()),
                    None if !prior.contains(&file.sha256) && defer(&file.sha256, &bytes)? => {
                        deferred.insert(file.sha256.clone());
                        continue;
                    }
                    None => legalflow_pdf::read(&bytes),
                },
                Err(_) => Err("Не подтверждено содержимое оригинала в папке дела."),
            };
            results.insert(file.sha256.clone(), Reading::parsed(parsed));
        }
        Ok(Readings(results))
    }

    pub(super) fn attach(&mut self, results: Readings, count: usize) {
        for doc in &mut self.entries[..count] {
            if doc.error.is_none()
                && let Some(file) = &doc.file
                && let Some(reading) = results.0.get(&file.sha256)
            {
                if let Some(old) = &mut doc.pdf
                    && old.old_orders()
                {
                    // Поручения и проверку принадлежности берём из одного
                    // чтения. Историю заседаний и выбор юриста не переписываем.
                    if reading.retry.is_none() {
                        if old.hearing.is_none() {
                            old.text.clone_from(&reading.text);
                        } else {
                            old.text.numbers.clone_from(&reading.text.numbers);
                            old.text.separate = reading.text.separate;
                            old.text.warning.clone_from(&reading.text.warning);
                            old.text.instructions.clone_from(&reading.text.instructions);
                        }
                        old.instruction_version = INSTRUCTIONS;
                    }
                } else if doc.pdf.as_ref().is_none_or(|p| p.retry.is_some()) {
                    doc.pdf = Some(reading.clone());
                }
            }
        }
    }

    pub(in crate::cases) fn evidence(&self, history: &History) -> Vec<Value> {
        let h = history.hearing();
        let id = &h.identity().hearing_id;
        let mut seen = BTreeSet::new();
        let mut evidence = Vec::new();
        for (index, doc) in self.entries.iter().enumerate() {
            let (Some(pdf), Some(file)) = (&doc.pdf, &doc.file) else {
                continue;
            };
            let current = pdf.hearing.as_ref() == Some(id)
                && history.records().any(|(r, _)| {
                    r.source == Source::ActText
                        && r.order == h.current_order()
                        && r.act_id.as_ref() == Some(&doc.event)
                });
            if (current || pdf.affected.contains(id)) && seen.insert(&file.sha256) {
                evidence.push(json!({
                    "index":index, "event":doc.event, "received_at":doc.received_at,
                    "path":doc.error.is_none().then_some(&file.path), "error":doc.error,
                    "findings":pdf.text.findings, "review":pdf.review,
                }));
            }
        }
        evidence
    }

    /// Принятое письмо и ещё не прочитанный оригинал относятся к одному
    /// приёму. Опрос другой карточки или другого заседания не ждёт файл.
    fn awaiting(&self, event: &str) -> bool {
        self.directory.is_some()
            && self.entries.iter().any(|doc| {
                doc.event == event
                    && doc.folder.is_some()
                    && doc.pdf.is_none()
                    && (doc.error.is_none()
                        || doc.error.as_deref() == Some(super::worker::PUBLISHING))
                    && (doc.file.is_some()
                        || doc.mail.as_ref().is_some_and(|m| {
                            !matches!(m.original, legalflow_mail::Original::Link(_))
                        }))
            })
    }

    pub(in crate::cases) fn awaiting_text(&self, history: &History) -> bool {
        let order = history.hearing().current_order();
        // Независимое подтверждённое назначение КАД доступно до получения PDF.
        if history.records().any(|(r, link)| {
            r.order == order && r.source == Source::Kad && matches!(link, Link::Confirmed { .. })
        }) {
            return false;
        }
        history.records().any(|(r, _)| {
            r.order == order && r.act_id.as_deref().is_some_and(|id| self.awaiting(id))
        })
    }
}

impl Case {
    // Сохранённый текст может прийти раньше строки с заседанием. Повторяем
    // только сопоставление неподтверждённых документов, не чтение файла.
    pub(in crate::cases) fn reconcile_pdfs(
        &mut self,
        tx: &CaseSession<'_>,
        request: &Request,
    ) -> Result<()> {
        let notify = queue_updates(tx, &request.chat)?;
        let at = request.as_of;
        self.queue_orders(tx, self.as_of(at), notify)?;
        let pending = |doc: &super::Document| {
            doc.error.is_none()
                && doc.pdf.as_ref().is_some_and(|r| {
                    r.hearing.is_none()
                        && !r.old_orders()
                        && r.retry.is_none()
                        && r.text.warning.is_none()
                })
        };
        if !self.archive.entries.iter().any(pending) {
            return Ok(());
        }
        let ids = self.hearings(tx)?;
        let load = || {
            ids.iter()
                .map(|id| tx.hearing(id).map(|pair| pair.0))
                .collect::<Result<Vec<_>>>()
        };
        let mut histories = load()?;
        let owners = self.archive.pdf_owners();
        let mut known = BTreeMap::new();
        let mut queue = Vec::new();
        for (index, doc) in self.archive.entries.iter().enumerate() {
            let Some(file) = &doc.file else {
                continue;
            };
            if let Some(pdf) = &doc.pdf
                && let Some(id) = &pdf.hearing
            {
                known.insert(
                    (doc.event.clone(), file.sha256.clone()),
                    (id.clone(), pdf.review.clone()),
                );
            }
            if pending(doc) {
                let order = self
                    .kad
                    .history()
                    .iter()
                    .chain(self.mail.history())
                    .filter(|s| s.event.id == doc.event)
                    .filter_map(|s| s.event.hearing.as_ref().map(|h| h.order))
                    .min();
                queue.push((order.unwrap_or(u32::MAX), index));
            }
        }
        queue.sort_unstable();
        let key = self.profile.key();
        let selected = self
            .archive
            .section(&self.profile.proceeding_id)
            .map(str::to_owned);
        let section = selected.as_deref();
        for (_, index) in queue {
            let doc = &mut self.archive.entries[index];
            let (Some(file), Some(received_at), Some(reading)) =
                (&doc.file, doc.received_at, &mut doc.pdf)
            else {
                continue;
            };
            let pair = (doc.event.clone(), file.sha256.clone());
            if let Some((id, warning)) = known.get(&pair) {
                reading.hearing = Some(id.clone());
                reading.review.clone_from(warning);
                reading.affected.clear();
                continue;
            }
            let rows = rows(&self.kad, &self.mail, &doc.event);
            if reading.text.findings.is_empty() && rows.iter().all(|r| r.session.is_none()) {
                continue;
            }
            let input = Document {
                case_key: &key,
                section,
                stage: &self.profile.stage,
                event: &doc.event,
                digest: &file.sha256,
                events: &owners[&file.sha256],
                received_at,
            };
            reading.affected.clear();
            match input.reconcile(&reading.text, &rows, &histories) {
                Ok(matched) => {
                    tx.record_text(&matched, notify)?;
                    let clarification = input.clarification(&matched);
                    for history in histories.iter().filter(|h| h.needs_review(&clarification)) {
                        let id = history.hearing().identity();
                        Self::apply_review(tx, id, clarification.clone(), notify, at)?;
                    }
                    let id = matched.id().hearing_id.clone();
                    known.insert(pair, (id.clone(), matched.warning.clone()));
                    reading.hearing = Some(id);
                    reading.review = matched.warning;
                    histories = load()?;
                }
                Err(reason) => {
                    reading.review = Some(reason.to_owned());
                    let mut changed = false;
                    for (id, review) in input.precautions(&reading.text, &rows, &histories) {
                        reading.affected.insert(id.hearing_id.clone());
                        changed |= Self::apply_review(tx, id, review, notify, at)?;
                    }
                    if changed {
                        histories = load()?;
                    }
                }
            }
        }
        Ok(())
    }

    pub(in crate::cases) fn finish_files(
        &mut self,
        tx: &CaseSession<'_>,
        request: &Request,
    ) -> Result<Value> {
        if request.background
            || self.kad.success().max(self.mail.success()) > Some(request.as_of)
            || self.confirmed.iter().any(|c| c.at > request.as_of)
        {
            return self.view(tx, request.as_of, false);
        }
        let updates = std::mem::take(&mut self.mail_updates);
        if queue_updates(tx, &request.chat)? {
            let mut sent = BTreeSet::new();
            for id in self.hearings(tx)? {
                let Some(&job) = tx.pending(&id)?.last() else {
                    continue;
                };
                let (history, attempts) = tx.hearing(&id)?;
                let chosen = select(tx, &history, &attempts, job, request.as_of, true)?;
                if matches!(chosen, Selection::Send(_)) {
                    sent.insert(id.hearing_id);
                }
            }
            for (event, text) in &updates {
                if self.archive.awaiting(event) {
                    self.mail_updates.push((event.clone(), text.clone()));
                    continue;
                }
                // Для того же акта уже будет адресное предупреждение
                // вместо отдельной общей новости о его поступлении.
                let included = self.archive.entries.iter().any(|doc| {
                    &doc.event == event
                        && doc.pdf.as_ref().is_some_and(|p| {
                            !p.affected.is_disjoint(&sent)
                                || p.hearing.as_ref().is_some_and(|id| sent.contains(id))
                        })
                });
                if !included {
                    tx.queue_event(&self.profile.link(), event, text)?;
                }
            }
        }
        if !updates.is_empty() {
            self.put(tx)?;
        }
        self.view(tx, request.as_of, false)
    }
}

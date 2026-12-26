//! Полные ответы источника. Первый успешный ответ КАД задаёт границу истории.
mod live;

use super::{Case, Result, source_name};
use crate::notifications::invitations;
use chrono::{DateTime, NaiveDate, Utc};
use legalflow_hearings::{Decision, Identity, Source};
use legalflow_kad::pdf;
use legalflow_matching::{Check, Entry, Link, Progress, Reason, Record, Review};
use legalflow_storage::CaseSession;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Page {
    pub complete: bool,
    pub events: Vec<Event>,
    #[serde(default)]
    pub sections: Vec<Instance>,
    pub current: Option<String>,
    #[serde(skip)]
    pub inbox: bool,
    pub error: Option<String>,
}

#[derive(Deserialize, Serialize, PartialEq, Eq, Clone)]
#[serde(deny_unknown_fields)]
pub(super) struct Event {
    pub id: String,
    pub date: NaiveDate,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub published: Option<NaiveDate>,
    #[serde(default, skip_serializing)]
    pub pdfs: Vec<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub document_kind: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance: Option<Instance>,
    pub(super) hearing: Option<Session>,
}

#[derive(Deserialize, Serialize, PartialEq, Eq, Clone)]
#[serde(deny_unknown_fields)]
pub(super) struct Instance {
    pub id: String,
    pub(super) court: String,
    pub stage: String,
}

impl Event {
    fn kind(&self) -> Option<&'static str> {
        pdf::act_kind(&self.document_kind).or_else(|| pdf::act_kind(&self.title))
    }

    pub(super) fn compatible(&self, other: &Self) -> bool {
        self.date == other.date
            && self.kind().zip(other.kind()).is_none_or(|(a, b)| a == b)
            && match (&self.hearing, &other.hearing) {
                // Порядок внутри одного заседания сверяет History.
                (Some(a), Some(b)) => a.id == b.id,
                _ => true,
            }
    }

    pub(super) fn belongs_to(&self, proceeding: &str) -> bool {
        self.instance
            .as_ref()
            .is_none_or(|section| proceeding.strip_prefix("kad-") == Some(section.id.as_str()))
    }

    pub(super) fn heading(&self, case: &Case) -> String {
        match &self.instance {
            Some(section) => case.heading_for(&section.stage, &section.court),
            None => case.heading(),
        }
    }
}

#[derive(Deserialize, Serialize, PartialEq, Eq, Clone)]
#[serde(deny_unknown_fields)]
pub(super) struct Session {
    pub(super) id: String,
    pub(super) order: u32,
    pub(super) decision: Decision,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) fingerprint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) note: Option<String>,
}

#[derive(Deserialize, Serialize)]
pub(super) struct Seen {
    pub(super) event: Event,
    pub(super) received_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) review: Option<String>,
}

#[derive(Default, Deserialize, Serialize)]
pub(super) struct Stream {
    entries: Vec<Seen>,
    progress: Option<Progress>,
    #[serde(default)]
    first_attempt: Option<DateTime<Utc>>,
}

impl Stream {
    pub fn history(&self) -> &[Seen] {
        &self.entries
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn success(&self) -> Option<DateTime<Utc>> {
        self.progress.as_ref()?.success
    }

    pub fn attempted(&self) -> Option<DateTime<Utc>> {
        Some(self.progress.as_ref()?.attempted)
    }

    pub fn start(&mut self, at: DateTime<Utc>) {
        let first = self.attempted().unwrap_or(at).min(at);
        self.first_attempt.get_or_insert(first);
    }

    pub fn gap_start(&self) -> Option<DateTime<Utc>> {
        self.success().or(self.first_attempt).or(self.attempted())
    }

    pub fn gap_end(&self, at: DateTime<Utc>) -> DateTime<Utc> {
        self.attempted().unwrap_or(at).max(at)
    }

    pub fn warning(&self) -> Option<&str> {
        self.progress.as_ref()?.error.as_deref()
    }

    pub fn advance(&mut self, page: &Page, source: Source, at: DateTime<Utc>) -> Result<bool> {
        let error = if !page.complete || page.error.is_some() {
            let reason = page.error.as_deref().unwrap_or("чтение прервано");
            let name = source_name(source);
            Some(format!("{name} - {reason}. История не обновлена."))
        } else {
            None
        };
        let check = Check {
            source,
            at,
            reports: error.is_none().then(Vec::new),
            error,
        };
        let Some(progress) = check.advance(self.progress.as_ref())? else {
            return Ok(false);
        };
        if self.success() == Some(at) && check.error.is_none() && page.events.len() != self.len() {
            return Err("Изменился размер прежней проверки".into());
        }
        self.start(at);
        self.progress = Some(progress);
        Ok(check.error.is_none())
    }

    pub(super) fn append(&mut self, page: &Page, at: DateTime<Utc>, live: bool) -> Result<()> {
        let mismatch = "Не совпала ранее сохранённая история источника";
        if page.events.len() < self.len() {
            return Err(mismatch.into());
        }
        let mut events = page.events.clone();
        // Ссылки дополняют опись документов и не меняют основание заседания.
        for event in &mut events {
            event.pdfs.clear();
            event.document_kind = pdf::act_kind(&event.document_kind)
                .unwrap_or_default()
                .to_owned();
        }
        if !page.inbox && !self.entries.is_empty() && events.iter().all(|e| e.instance.is_some()) {
            // При смене страницы прежние строки могут сдвинуться. Сначала
            // сверяем их в порядке первого получения, затем добавляем новые.
            let positions: BTreeMap<_, _> = self
                .entries
                .iter()
                .enumerate()
                .map(|(i, seen)| (&seen.event.id, i))
                .collect();
            events.sort_by_key(|e| positions.get(&e.id).copied().unwrap_or(usize::MAX));
        }
        if live {
            live::align(&mut self.entries, &mut events)?;
        }
        for (old, new) in self.entries.iter_mut().zip(&events) {
            // До версии 11 вид документа КАД не сохранялся отдельно.
            // При повторе страницы можно дополнить недостающие реквизиты.
            let before = &mut old.event;
            if before.published.is_none() {
                before.published = new.published;
            }
            let mut incoming = new.clone();
            incoming.published = incoming.published.or(before.published);
            if before.document_kind.is_empty() {
                before.document_kind.clone_from(&incoming.document_kind);
            } else if incoming.document_kind.is_empty() {
                incoming.document_kind.clone_from(&before.document_kind);
            }
            if *before != incoming {
                return Err(mismatch.into());
            }
        }
        let mut ids = BTreeSet::new();
        for event in &page.events {
            if (!page.inbox && !ids.insert(&event.id))
                || event.id.trim().is_empty()
                || event.title.trim().is_empty()
            {
                return Err("Проверьте ключи и названия записей источника".into());
            }
        }
        for event in events.into_iter().skip(self.len()) {
            self.entries.push(Seen {
                event,
                received_at: at,
                review: None,
            });
        }
        Ok(())
    }

    pub(super) fn partial_mail(&mut self, last: Option<DateTime<Utc>>) {
        if let Some(progress) = &mut self.progress {
            progress.success = last;
            progress.error = Some("Почта - не все судебные письма доступны.".into());
        }
    }

    fn checks(&self, source: Source) -> BTreeMap<&str, Vec<Entry>> {
        let mut groups = BTreeMap::<&str, Vec<Entry>>::new();
        for seen in &self.entries {
            if seen.review.is_some() {
                continue;
            }
            let event = &seen.event;
            if let Some(session) = &event.hearing {
                groups
                    .entry(&session.id)
                    .or_default()
                    .push(Entry::Sourced(Record {
                        source,
                        record_id: event.id.clone(),
                        received_at: seen.received_at,
                        act: match &session.note {
                            Some(note) => format!("{} · {note}", event.title),
                            None => event.title.clone(),
                        },
                        act_date: event.date,
                        act_id: Some(event.id.clone()),
                        order: Some(session.order),
                        decision: Some(session.decision.clone()),
                    }));
            }
        }
        groups
    }
}

impl Case {
    pub fn accept(
        &mut self,
        tx: &CaseSession<'_>,
        source: Source,
        page: &Page,
        at: DateTime<Utc>,
        live: bool,
    ) -> Result<Vec<Event>> {
        let (stream, other) = match source {
            Source::Kad => (&mut self.kad, &self.mail),
            Source::Mail => (&mut self.mail, &self.kad),
            _ => unreachable!(),
        };
        let start = stream.len();
        stream.append(page, at, live)?;
        let mut notices = Vec::new();
        let mut reviews = Vec::new();
        for seen in &mut stream.entries[start..] {
            let event = &seen.event;
            let mut same = false;
            for old in other.entries.iter().filter(|s| s.event.id == event.id) {
                same = true;
                if !old.event.compatible(event) {
                    // Не переносим чужую привязку на другое заседание и не
                    // останавливаем всю страницу из-за одной спорной строки.
                    let mut warning = event.clone();
                    warning.title = format!("Сверьте связь акта с заседанием - {}", event.title);
                    seen.review = Some(warning.title.clone());
                    if let Some(session) = &old.event.hearing {
                        reviews.push((
                            session.id.clone(),
                            Review {
                                source,
                                reference: event.id.clone(),
                                received_at: at,
                                act_date: event.date,
                                through_order: session.order,
                                reason: Reason::Act,
                                resolved_by: None,
                            },
                        ));
                    } else {
                        notices.push(warning);
                    }
                    break;
                }
            }
            if !same
                && event.hearing.is_none()
                && !page
                    .events
                    .iter()
                    .any(|e| e.id == event.id && e.hearing.is_some())
            {
                notices.push(event.clone());
            }
        }
        for (session, mut reports) in stream.checks(source) {
            let id = self.profile.identity(session);
            let previous = tx.source_entries(&id, source)?;
            // В старом формате у источника собственный ключ и точный момент получения.
            // Содержимое и порядок по-прежнему проверяет хранилище.
            if live {
                reports = live::assessments(previous, reports, at)?;
            } else {
                for (new, old) in reports.iter_mut().zip(&previous) {
                    if let (Entry::Sourced(new), Entry::Sourced(old)) = (new, old) {
                        new.received_at = old.received_at;
                        new.record_id.clone_from(&old.record_id);
                    }
                }
            }
            let (before, attempts) = tx.hearing(&id)?;
            let check = Check {
                source,
                at,
                reports: Some(reports),
                error: None,
            };
            let history = tx.check(&id, &check)?;
            let hearing = history.hearing();
            let mut pending = !tx.pending(&id)?.is_empty();
            // Новый спор о порядке может закрыть прежнее приглашение
            // без изменения самой даты. Предупреждаем один раз.
            if !pending
                && before.hearing().order_warning().is_none()
                && hearing.order_warning().is_some()
            {
                tx.enqueue_latest(&id)?;
                pending = true;
            }
            // Назначение могло прийти раньше отмены. Для той же даты изменение
            // видно только при сравнении всей страницы с прежним приглашением.
            let read = |job| tx.history_at(&id, job);
            if !pending
                && hearing.calendar_slot(at).is_some()
                && let Some(old) = invitations::previous(&attempts, read)?
                && hearing.cancelled_after(old.hearing().current_order())
            {
                tx.enqueue_latest(&id)?;
                pending = true;
            }
            let will_warn = pending && hearing.order_warning().is_some();
            let current_order = hearing.current_order();
            for (record, link) in history.records().skip(before.records().count()) {
                let Some(key) = &record.act_id else {
                    continue;
                };
                if before
                    .records()
                    .any(|(r, _)| r.act_id.as_ref() == Some(key))
                {
                    continue;
                }
                let title = match link {
                    Link::Unconfirmed(_) if will_warn => continue,
                    Link::Unconfirmed(reason) => format!("На сверку - {} · {reason}", record.act),
                    Link::Confirmed { .. } if !pending && record.order == current_order => {
                        record.act.clone()
                    }
                    _ => continue,
                };
                notices.push(Event {
                    id: key.clone(),
                    pdfs: Vec::new(),
                    document_kind: String::new(),
                    title,
                    date: record.act_date,
                    published: None,
                    instance: None,
                    hearing: None,
                });
            }
        }
        // Даже первое назначение из этого же ответа уже в истории.
        // Сверка и уведомление фиксируются до выдачи итогового календаря.
        self.mail_reviews(&mut reviews);
        for (key, review) in reviews {
            let id = self.profile.identity(&key);
            Self::apply_review(tx, &id, review, true, at)?;
        }
        Ok(notices)
    }

    /// После уточнения адресата отмены второе заседание может впервые
    /// получить приглашение. Уже выданный файл на то же время не повторяем.
    pub(super) fn apply_review(
        tx: &CaseSession<'_>,
        id: &Identity,
        review: Review,
        notify: bool,
        at: DateTime<Utc>,
    ) -> Result<bool> {
        let clarification = review.resolved_by.is_some();
        let changed = tx.record_review(id, review, notify)?;
        if notify && changed && clarification && tx.pending(id)?.is_empty() {
            let (history, attempts) = tx.hearing(id)?;
            if super::summary::calendar_due(tx, history.hearing(), &attempts, at)? {
                tx.enqueue_latest(id)?;
            }
        }
        Ok(changed)
    }
}

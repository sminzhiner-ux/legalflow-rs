//! Полные ответы учебного источника. Первый успешный ответ КАД задаёт границу истории.
use super::{Case, Result};
use chrono::{DateTime, NaiveDate, Utc};
use legalflow_hearings::{Decision, Source};
use legalflow_matching::{Check, Entry, Record};
use legalflow_storage::CaseSession;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Page {
    pub complete: bool,
    pub events: Vec<Event>,
    pub error: Option<String>,
}

#[derive(Deserialize, Serialize, PartialEq, Eq, Clone)]
#[serde(deny_unknown_fields)]
pub(super) struct Event {
    id: String,
    pub date: NaiveDate,
    pub title: String,
    hearing: Option<Session>,
}

#[derive(Deserialize, Serialize, PartialEq, Eq, Clone)]
#[serde(deny_unknown_fields)]
struct Session {
    id: String,
    order: u32,
    decision: Decision,
}

#[derive(Deserialize, Serialize)]
struct Seen {
    event: Event,
    received_at: DateTime<Utc>,
}

#[derive(Default, Deserialize, Serialize)]
pub(super) struct Stream {
    entries: Vec<Seen>,
    pub success: Option<DateTime<Utc>>,
    pub warning: Option<String>,
}

impl Stream {
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    fn append(&mut self, page: &Page, at: DateTime<Utc>) -> Result<()> {
        if self.success.is_some_and(|old| old > at)
            || page.events.len() < self.len()
            || self
                .entries
                .iter()
                .zip(&page.events)
                .any(|(old, new)| old.event != *new)
        {
            return Err("Не совпала ранее сохранённая история источника".into());
        }
        let mut ids = BTreeSet::new();
        for event in &page.events {
            if !ids.insert(&event.id)
                || event.id.trim().is_empty()
                || event.title.trim().is_empty()
            {
                return Err("Проверьте ключи и названия записей источника".into());
            }
        }
        for event in &page.events[self.len()..] {
            self.entries.push(Seen {
                event: event.clone(),
                received_at: at,
            });
        }
        self.success = Some(at);
        self.warning = None;
        Ok(())
    }

    fn checks(&self, source: Source) -> BTreeMap<&str, Vec<Entry>> {
        let mut groups = BTreeMap::<&str, Vec<Entry>>::new();
        for seen in &self.entries {
            let event = &seen.event;
            if let Some(session) = &event.hearing {
                groups
                    .entry(&session.id)
                    .or_default()
                    .push(Entry::Sourced(Record {
                        source,
                        record_id: event.id.clone(),
                        received_at: seen.received_at,
                        act: event.title.clone(),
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
    pub fn hearings(&self) -> BTreeSet<&str> {
        self.kad
            .entries
            .iter()
            .chain(&self.mail.entries)
            .filter_map(|s| s.event.hearing.as_ref().map(|h| h.id.as_str()))
            .collect()
    }

    pub fn accept(
        &mut self,
        tx: &CaseSession<'_>,
        source: Source,
        page: &Page,
        at: DateTime<Utc>,
    ) -> Result<Vec<Event>> {
        let (stream, other) = match source {
            Source::Kad => (&mut self.kad, &self.mail),
            Source::Mail => (&mut self.mail, &self.kad),
            _ => unreachable!(),
        };
        let start = stream.len();
        stream.append(page, at)?;
        let mut notices = Vec::new();
        for seen in &stream.entries[start..] {
            let event = &seen.event;
            let same = other.entries.iter().find(|s| s.event.id == event.id);
            if let Some(old) = same {
                let binding = |e: &Event| e.hearing.as_ref().map(|h| (h.id.clone(), h.order));
                if binding(&old.event) != binding(event) {
                    return Err("Не совпала связь акта с заседанием".into());
                }
            } else if event.hearing.is_none() {
                notices.push(event.clone());
            }
        }
        for (session, reports) in stream.checks(source) {
            let check = Check {
                source,
                at,
                reports: Some(reports),
                error: None,
            };
            tx.check(&self.profile.identity(session), &check)?;
        }
        Ok(notices)
    }
}

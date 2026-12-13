//! Одна сводка по всем заседаниям дела. Доступность файла определяет Hearing.
use super::{Case, Receipt, Request, Result};
use crate::notifications::{self, Context};
use legalflow_hearings::{Slot, Status};
use legalflow_storage::{CaseSession, Outcome, Store};
use std::fmt::Write;

// В журнале версии 6 сохранена подпись даты. Уточнение зала не меняет время.
fn same_time(slot: &Slot, label: &str) -> bool {
    let mut time = slot.clone();
    time.room = None;
    label
        .strip_prefix(&time.label())
        .is_some_and(|suffix| suffix.is_empty() || suffix.starts_with(" · "))
}

impl Case {
    pub fn summary(&self, tx: &CaseSession<'_>, req: &Request) -> Result<Receipt> {
        let now = req.as_of;
        let mut text = format!("Первая сводка · КАД\n{}\n", self.heading());
        let mut files = Vec::new();
        let mut active = 0;
        for session in self.hearings() {
            let id = self.profile.identity(session);
            let (history, attempts) = tx.hearing(&id)?;
            let hearing = history.hearing();
            let previous = notifications::previous_calendars(&attempts, i64::MAX);
            let upcoming = hearing.upcoming(now);
            let mut attached = None;
            if let Some(slot) = &upcoming {
                active += 1;
                writeln!(text, "Заседание · {}", slot.label())?;
                if hearing.resolved_by_act() {
                    text.push_str("Время выбрано по тексту определения.\n");
                } else if hearing.selected().is_some() {
                    text.push_str("Время подтверждено юристом.\n");
                }
                notifications::explain(&mut text, hearing, now);
                if !previous.iter().any(|label| same_time(slot, label))
                    && let Some(file) = hearing.calendar(now)
                {
                    files.push(file);
                    attached = Some(slot.label());
                }
            } else if hearing.status() == Status::Review {
                active += 1;
                text.push_str("Время заседания требует сверки. ");
                notifications::explain(&mut text, hearing, now);
            } else if hearing.status() == Status::Cancelled && !previous.is_empty() {
                text.push_str("Заседание отменено.\n");
            }
            for label in previous {
                if !upcoming.as_ref().is_some_and(|s| same_time(s, label)) {
                    writeln!(text, "Проверьте запись в календаре на {label}.")?;
                }
            }
            tx.include(
                &id,
                &req.chat.recipient,
                &now.to_rfc3339(),
                attached.as_deref(),
            )?;
        }
        if active == 0 {
            text.push_str("Будущие заседания не указаны.\n");
        }
        for deadline in &self.profile.deadlines {
            if deadline.party == self.client {
                writeln!(text, "Срок · {} · {}", deadline.action, deadline.due)?;
            }
        }
        Ok(req.receipt(text, files))
    }

    pub fn deliver(
        &self,
        store: &mut Store,
        req: &Request,
        received: &mut Vec<Receipt>,
    ) -> Result<()> {
        for session in self.hearings() {
            let context = Context {
                hearing: self.profile.identity(session),
                as_of: req.as_of,
                parties: self.parties(),
                title: self.profile.title.clone(),
                link: Some(self.profile.link()),
                chat: req.chat.clone(),
            };
            notifications::deliver(store, &context, |message| {
                received.push(req.receipt(message.text, message.ics.into_iter().collect()));
                Some(Outcome::Accepted)
            })?;
        }
        Ok(())
    }
}

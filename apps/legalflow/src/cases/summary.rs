//! Одна сводка по всем заседаниям дела. Доступность файла определяет Hearing.
use super::{Case, Receipt, Request, Result};
use crate::notifications::{self, Context};
use legalflow_hearings::{Identity, Slot, Status};
use legalflow_matching::{History, Link};
use legalflow_storage::{Attempt, CaseSession, Outcome};
use std::fmt::Write;

// В журнале версии 6 сохранена подпись даты. Уточнение зала не меняет время.
fn same_time(slot: &Slot, label: &str) -> bool {
    let mut time = slot.clone();
    time.room = None;
    label
        .strip_prefix(&time.label())
        .is_some_and(|suffix| suffix.is_empty() || suffix.starts_with(" · "))
}

pub(super) fn previous_file(
    tx: &CaseSession<'_>,
    id: &Identity,
    attempts: &[Attempt],
) -> Result<Option<History>> {
    attempts
        .iter()
        .rev()
        .find(|a| a.outcome != Outcome::Rejected && a.calendar_label.is_some())
        .map(|a| tx.history_at(id, a.job))
        .transpose()
}

impl Case {
    pub fn deadlines(&self) -> Vec<String> {
        self.profile
            .deadlines
            .iter()
            .filter(|d| d.party == self.client)
            .map(|d| format!("{} · {}", d.action, d.due))
            .collect()
    }

    pub(super) fn hearings(&self, tx: &CaseSession<'_>) -> Result<Vec<Identity>> {
        let ids = tx.identities(&format!("{}.", self.profile.key()))?;
        for id in &ids {
            if id.number != self.profile.number || id.court != self.profile.court {
                return Err("Проверьте реквизиты сохранённого заседания".into());
            }
        }
        Ok(ids)
    }

    pub fn summary(&self, tx: &CaseSession<'_>, req: &Request) -> Result<Receipt> {
        let now = req.as_of;
        let mut text = format!("Первая сводка · КАД\n{}\n", self.heading());
        let mut files = Vec::new();
        let mut active = 0;
        for id in self.hearings(tx)? {
            let (history, attempts) = tx.hearing(&id)?;
            let hearing = history.hearing();
            let previous = notifications::previous_calendars(&attempts, i64::MAX);
            for (record, link) in history.records() {
                if let Link::Unconfirmed(reason) = link {
                    writeln!(text, "На сверку - {} · {reason}", record.act)?;
                }
            }
            let upcoming = hearing.upcoming(now);
            let mut attached = None;
            if hearing.order_warning().is_some() {
                active += 1;
                text.push_str("Порядок актов требует сверки. Файл приостановлен.\n");
                notifications::review_details(&mut text, hearing);
            } else if let Some(slot) = &upcoming {
                active += 1;
                writeln!(text, "Заседание · {}", slot.label())?;
                if hearing.resolved_by_act() {
                    text.push_str("Время выбрано по тексту определения.\n");
                } else if hearing.selected().is_some() {
                    text.push_str("Время подтверждено юристом.\n");
                }
                notifications::explain(&mut text, hearing, now);
                let already_sent = if let Some(old) = previous_file(tx, &id, &attempts)? {
                    let old = old.hearing();
                    old.upcoming(now).is_some_and(|s| s.start == slot.start)
                        && !hearing.cancelled_after(old.current_order())
                } else {
                    false
                };
                if let Some(file) = hearing.calendar(now).filter(|_| !already_sent) {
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
                if hearing.order_warning().is_some()
                    || !upcoming.as_ref().is_some_and(|s| same_time(s, label))
                {
                    writeln!(text, "Проверьте запись в календаре на {label}.")?;
                }
            }
            tx.include(
                &id,
                &req.chat.recipient,
                &now.to_rfc3339(),
                "Первая сводка",
                attached.as_deref(),
            )?;
        }
        if active == 0 {
            text.push_str("Будущие заседания не указаны.\n");
        }
        for deadline in self.deadlines() {
            writeln!(text, "Срок · {deadline}")?;
        }
        Ok(req.receipt(text, files))
    }

    pub fn deliver(
        &self,
        tx: &CaseSession<'_>,
        req: &Request,
        received: &mut Vec<Receipt>,
    ) -> Result<()> {
        for id in self.hearings(tx)? {
            let Some(&job) = tx.pending(&id)?.last() else {
                continue;
            };
            let (history, attempts) = tx.hearing(&id)?;
            let hearing = history.hearing();
            let Some((title, date)) =
                notifications::pending_details(hearing, &attempts, job, req.as_of)
            else {
                tx.retire(&id)?;
                continue;
            };
            let context = Context {
                hearing: id,
                as_of: req.as_of,
                parties: self.parties(),
                title: format!("{} · {}", self.profile.title, self.profile.stage),
                link: Some(self.profile.court_link()),
                chat: req.chat.clone(),
            };
            let message = notifications::message(&context, hearing, &title);
            tx.include(
                &context.hearing,
                &req.chat.recipient,
                &req.as_of.to_rfc3339(),
                &title,
                date.as_deref(),
            )?;
            received.push(req.receipt(message.text, message.ics.into_iter().collect()));
        }
        Ok(())
    }
}

//! Одна сводка по всем заседаниям дела. Доступность файла определяет Hearing.
use super::{Action, Case, Receipt, Request, Result};
use crate::notifications::{self, Context};
use chrono::{DateTime, Utc};
use legalflow_hearings::{Hearing, Identity, Slot, Source, Status};
use legalflow_matching::{Entry, History, Link};
use legalflow_storage::{Attempt, CaseSession, Outcome};
use serde_json::{Value, json};
use std::collections::BTreeSet;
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

/// После уточнения сверки, как и при первой сводке, файл нужен только
/// для ещё не выданного времени либо нового назначения после отмены.
pub(super) fn calendar_due(
    tx: &CaseSession<'_>,
    hearing: &Hearing,
    attempts: &[Attempt],
    now: DateTime<Utc>,
) -> Result<bool> {
    let Some(slot) = hearing.calendar_slot(now) else {
        return Ok(false);
    };
    let Some(previous) = previous_file(tx, hearing.identity(), attempts)? else {
        return Ok(true);
    };
    let old = previous.hearing();
    Ok(old.upcoming(now).is_none_or(|s| s.start != slot.start)
        || hearing.cancelled_after(old.current_order()))
}

impl Case {
    pub(super) fn add_plan(
        &self,
        tx: &CaseSession<'_>,
        now: DateTime<Utc>,
        view: &mut Value,
    ) -> Result<()> {
        // Повторное открытие старого запроса показывает последнее состояние.
        let now = self
            .kad
            .success()
            .max(self.mail.success())
            .map_or(now, |last| now.max(last));
        let mut plan = Vec::new();
        let mut review = Vec::new();
        for id in self.hearings(tx)? {
            let (history, _) = tx.hearing(&id)?;
            let hearing = history.hearing();
            if let Some(reason) = self.delay(&history, now) {
                review.push(json!({
                    "hearing": id.hearing_id, "reason":reason, "calendar":false,
                    "details":reason, "evidence":self.archive.evidence(&history),
                }));
                continue;
            }
            let mut details = String::new();
            notifications::explain(&mut details, hearing, now);
            let evidence = self.archive.evidence(&history);
            if hearing.order_warning().is_some() || hearing.status() == Status::Review {
                let reason = hearing
                    .order_warning()
                    .or_else(|| evidence.iter().find_map(|p| p["review"].as_str()))
                    .unwrap_or_else(|| hearing.review_reason());
                review.push(json!({
                    "hearing": id.hearing_id, "reason": reason, "evidence": evidence,
                    "details": details, "calendar": false,
                }));
            } else if let Some(slot) = hearing.upcoming(now) {
                let basis = if hearing.selected().is_some() {
                    "Время подтверждено юристом"
                } else if hearing
                    .current_facts()
                    .any(|(_, _, s)| s == Source::ActText)
                {
                    "Время по тексту определения"
                } else if hearing.current_facts().any(|(_, _, s)| s == Source::Kad) {
                    "По данным КАД"
                } else {
                    "По данным почты"
                };
                plan.push(json!({
                    "hearing": id.hearing_id, "time": slot.label(), "start": slot.start,
                    "evidence": evidence, "order": hearing.current_order(),
                    "basis": basis, "details": details, "calendar": hearing.calendar_slot(now).is_some(),
                }));
            }
        }
        plan.sort_by(|a, b| a["start"].as_str().cmp(&b["start"].as_str()));
        view["plan"] = json!(plan);
        view["hearing_review"] = json!(review);
        Ok(())
    }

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
            if let Some(reason) = self.delay(&history, now) {
                active += 1;
                writeln!(text, "{reason}")?;
                continue;
            }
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
                if calendar_due(tx, hearing, &attempts, now)?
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
    ) -> Result<BTreeSet<String>> {
        let mut sent = BTreeSet::new();
        let files = matches!(
            req.action,
            Action::Inbox | Action::MailFiles | Action::Documents
        );
        for id in self.hearings(tx)? {
            let Some(&job) = tx.pending(&id)?.last() else {
                continue;
            };
            // Повтор файла или письма не выдаёт отдельное задание юриста.
            // При последующей доставке оно пройдёт обычную проверку заново.
            if files && matches!(tx.entry(&id, job)?, Entry::Edit(_)) {
                continue;
            }
            let (history, attempts) = tx.hearing(&id)?;
            let hearing = history.hearing();
            if self.delay(&history, req.as_of).is_some()
                || files && history.records().any(|(r, _)| r.received_at > req.as_of)
            {
                continue;
            }
            let Some((title, mut date)) =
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
            let mut message = notifications::message(&context, hearing, &title);
            if date.is_some()
                && hearing.resolved_by_act()
                && !calendar_due(tx, hearing, &attempts, req.as_of)?
            {
                message.ics = None;
                date = None;
            }
            tx.include(
                &context.hearing,
                &req.chat.recipient,
                &req.as_of.to_rfc3339(),
                &title,
                date.as_deref(),
            )?;
            received.push(req.receipt(message.text, message.ics.into_iter().collect()));
            sent.insert(context.hearing.hearing_id);
        }
        Ok(sent)
    }
}

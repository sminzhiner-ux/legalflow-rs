//! Одна сводка по всем заседаниям дела. Доступность файла определяет Hearing.
use super::{Case, Result};
use crate::notifications::{self, invitations};
use chrono::{DateTime, Utc};
use legalflow_hearings::{Hearing, Identity, Slot, Source, Status};
use legalflow_matching::Link;
use legalflow_storage::{Attempt, CaseSession, Outcome};
use serde_json::{Value, json};
use std::fmt::Write;

// В журнале версии 6 сохранена подпись даты. Уточнение зала не меняет время.
fn same_time(slot: &Slot, label: &str) -> bool {
    let mut time = slot.clone();
    time.room = None;
    label
        .strip_prefix(&time.label())
        .is_some_and(|suffix| suffix.is_empty() || suffix.starts_with(" · "))
}

pub(super) fn calendar_due(
    tx: &CaseSession<'_>,
    hearing: &Hearing,
    attempts: &[Attempt],
    now: DateTime<Utc>,
) -> Result<bool> {
    invitations::due(hearing, attempts, now, |job| {
        tx.history_at(hearing.identity(), job)
    })
}

// Пока первая сводка ждала ответа, отмена могла уйти отдельно.
// После отказа сводки эту отмену не повторяем даже при потере её ответа.
fn cancellation_reported(
    tx: &CaseSession<'_>,
    hearing: &Hearing,
    attempts: &[Attempt],
) -> Result<bool> {
    let last = attempts.iter().rfind(|a| a.outcome != Outcome::Rejected);
    let Some(sent) = last else {
        return Ok(false);
    };
    let history = tx.history_at(hearing.identity(), sent.job)?;
    let prior = history.hearing();
    Ok(prior.status() == Status::Cancelled
        && prior.order_warning().is_none()
        && prior.current_order() == hearing.current_order())
}

pub(super) struct Summary {
    pub body: String,
    pub members: Vec<(Identity, Option<String>)>,
    pub shown: usize,
}

impl Case {
    pub(super) fn as_of(&self, now: DateTime<Utc>) -> DateTime<Utc> {
        self.kad
            .success()
            .max(self.mail.success())
            .map_or(now, |last| now.max(last))
    }

    pub(super) fn add_plan(
        &self,
        tx: &CaseSession<'_>,
        now: DateTime<Utc>,
        view: &mut Value,
    ) -> Result<()> {
        // Повторное открытие старого запроса показывает последнее состояние.
        let now = self.as_of(now);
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
        let (orders, review_orders): (Vec<_>, Vec<_>) = self
            .orders(now)
            .into_iter()
            .partition(|order| order.proceeding.is_some());
        view["deadlines"] = json!(self.deadlines(&orders));
        view["orders"] = json!(orders);
        view["order_review"] = json!(review_orders);
        view["hearing_review"] = json!(review);
        Ok(())
    }

    fn deadlines(&self, orders: &[super::documents::deadlines::Order]) -> Vec<String> {
        let mut plan: Vec<_> = orders
            .iter()
            .filter(|d| d.ours && d.active)
            .map(|d| d.in_plan(orders))
            .collect();
        // Старые текстовые подсказки без ссылки на акт не порождают .ics.
        for d in self
            .profile
            .deadlines
            .iter()
            .filter(|d| d.party == self.client)
        {
            if !orders.iter().any(|order| order.repeats(&d.action, &d.due)) {
                plan.push(format!("{} · {}", d.action, d.due));
            }
        }
        plan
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

    pub(super) fn summary(&self, tx: &CaseSession<'_>, now: DateTime<Utc>) -> Result<Summary> {
        let mut text = format!("Первая сводка · КАД\n{}\n", self.heading());
        let mut members = Vec::new();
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
                if calendar_due(tx, hearing, &attempts, now)? {
                    attached = Some(slot.label());
                }
            } else if hearing.status() == Status::Review {
                active += 1;
                text.push_str("Время заседания требует сверки. ");
                notifications::explain(&mut text, hearing, now);
            } else if hearing.status() == Status::Cancelled {
                if cancellation_reported(tx, hearing, &attempts)? {
                    continue;
                }
                let title = notifications::describe(
                    &hearing.before_current_act(),
                    &Status::Cancelled,
                    &previous,
                );
                writeln!(text, "{title}")?;
                notifications::explain(&mut text, hearing, now);
                members.push((id, None));
                continue;
            }
            for label in previous {
                if hearing.order_warning().is_some()
                    || !upcoming.as_ref().is_some_and(|s| same_time(s, label))
                {
                    writeln!(text, "Проверьте запись в календаре на {label}.")?;
                }
            }
            members.push((id, attached));
        }
        if active == 0 {
            text.push_str("Будущие заседания не указаны.\n");
        }
        let mut shown = 0;
        for deadline in self.deadlines(&self.orders(now)) {
            if !super::orders::append_line(&mut text, &deadline) {
                text.push_str("Остальные сроки смотрите в карточке дела.\n");
                break;
            }
            shown += 1;
        }
        Ok(Summary {
            body: text,
            members,
            shown,
        })
    }
}

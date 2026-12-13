//! Одно актуальное сообщение владельцу из очереди одного заседания.
use chrono::{DateTime, Utc};
use legalflow_hearings::{Fact, Hearing, Identity, Source, Status};
use legalflow_storage::{Attempt, Outcome, Store};
use serde::{Deserialize, Serialize};
use std::fmt::Write;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Context {
    pub hearing: Identity,
    as_of: DateTime<Utc>,
    parties: String,
    title: String,
    recipient: String,
    confirmed_private_chat: bool,
    access: bool,
    subscribed: bool,
    channel_allowed: bool,
}

impl Context {
    pub fn permitted(&self) -> bool {
        self.recipient == "owner"
            && self.confirmed_private_chat
            && self.access
            && self.subscribed
            && self.channel_allowed
    }
}

#[derive(Serialize)]
pub struct Message {
    recipient: String,
    text: String,
    ics: Option<String>,
}

pub fn source_name(source: Source) -> &'static str {
    match source {
        Source::Kad => "КАД",
        Source::Mail => "Почта",
        Source::Pdf => "PDF",
        Source::ActText => "Время по тексту определения",
    }
}

pub fn describe(before: &Status, after: &Status, previous: &[&str]) -> String {
    let mut text = match (before, after) {
        (Status::Scheduled(old), Status::Scheduled(new)) => {
            let title = if old.start == new.start {
                "Изменились сведения о заседании"
            } else {
                "Заседание перенесено"
            };
            format!("{title}. Было {}. Стало {}.", old.label(), new.label())
        }
        (_, Status::Scheduled(slot)) => format!("Назначено заседание. {}", slot.label()),
        (Status::Scheduled(old), Status::Cancelled) => {
            format!("Отменено заседание {}.", old.label())
        }
        (_, Status::Cancelled) => "Заседание отменено.".into(),
        (_, Status::Review) => "Требуется сверка.".into(),
        (_, Status::Empty) => unreachable!("у обработанного заседания есть основание"),
    };
    let mentioned = match (before, after) {
        (Status::Scheduled(old), Status::Cancelled | Status::Scheduled(_)) => Some(old.label()),
        _ => None,
    };
    let mut added = false;
    for &label in previous {
        if mentioned.as_deref() != Some(label) {
            write!(text, " Проверьте запись в календаре на {label}.").unwrap();
            added = true;
        }
    }
    if !added && (mentioned.is_some() || !matches!(after, Status::Scheduled(_))) {
        text.push_str(" Проверьте календарь.");
    }
    text
}

pub fn review_details(history: &mut String, hearing: &Hearing) {
    if let Some(slot) = hearing.selected() {
        writeln!(history, "   Выбор юриста до сверки · {}", slot.label()).unwrap();
    }
    for (fact, act, source) in hearing.current_facts() {
        let detail = match fact {
            Fact::Scheduled(slot) => slot.label(),
            Fact::Cancelled => "отмена".to_string(),
            Fact::Unclear => "данных недостаточно".to_string(),
        };
        writeln!(history, "   {} · {act} · {detail}", source_name(source)).unwrap();
    }
}

// Для неизвестных исходов сохраняем и возможную запись, и последнюю
// подтверждённую. Явный отказ не мог оставить файл у получателя.
fn previous_calendars(attempts: &[Attempt], job: i64) -> Vec<&str> {
    let mut dates = Vec::new();
    for attempt in attempts.iter().rev() {
        if attempt.job >= job || attempt.outcome == Outcome::Rejected {
            continue;
        }
        let Some(label) = attempt.calendar_label.as_deref() else {
            continue;
        };
        if !dates.contains(&label) {
            dates.push(label);
        }
        if attempt.outcome == Outcome::Accepted {
            break;
        }
    }
    dates
}

fn summary(hearing: &Hearing, previous: &[&str], expired: bool) -> String {
    let before = hearing.before_current_act();
    let current = hearing.status();
    let mut text = describe(&before, &current, previous);
    if let Status::Scheduled(_) = current {
        if hearing.selected().is_some() {
            text.push_str(" Время подтверждено юристом.");
        } else if hearing.resolved_by_act() {
            text.push_str(" Время выбрано по тексту определения.");
        }
        if expired {
            text.push_str(" Указанное время уже прошло. Новый файл не выдаётся.");
        }
    }
    text
}

fn message(context: &Context, hearing: &Hearing, summary: &str) -> Message {
    let id = hearing.identity();
    let mut text = format!(
        "{}\n{} · {} · https://court.invalid/{}\n{}\n{}\n",
        context.parties, id.number, context.title, id.case_id, summary, id.court
    );
    if hearing.resolved_by_act() || hearing.status() == Status::Review {
        if hearing.resolved_by_act() {
            text.push_str("Сведения источников расходятся.\n");
        } else {
            text.push_str("Сведения неполны или противоречат друг другу. Файл приостановлен.\n");
        }
        review_details(&mut text, hearing);
    } else {
        for (_, act, source) in hearing.current_facts() {
            let name = match source {
                Source::Kad => "По данным КАД",
                _ => source_name(source),
            };
            writeln!(text, "{name} · {act}").unwrap();
        }
    }
    if hearing.calendar_limit_reached() && hearing.upcoming(context.as_of).is_some() {
        text.push_str("Исчерпаны номера версий календаря. Файл не сформирован.");
    }
    Message {
        recipient: context.recipient.clone(),
        text,
        ics: hearing.calendar(context.as_of),
    }
}

pub fn deliver(
    store: &mut Store,
    context: &Context,
    send: impl FnOnce(Message) -> Option<Outcome>,
) -> Result<()> {
    if !context.permitted() {
        return Ok(());
    }
    let batch = store.delivery(&context.hearing)?;
    let Some(&job) = batch.pending().last() else {
        return Ok(());
    };
    let hearing = batch.history().hearing();
    let previous = previous_calendars(batch.attempts(), job);
    let expired = matches!(hearing.status(), Status::Scheduled(_))
        && hearing.upcoming(context.as_of).is_none();
    if (expired && previous.is_empty())
        || batch
            .attempts()
            .iter()
            .any(|a| a.job == job && a.outcome != Outcome::Rejected)
    {
        return batch.retire();
    }
    let title = summary(hearing, &previous, expired);
    let at = context.as_of.to_rfc3339();
    let date = hearing.calendar_slot(context.as_of).map(|s| s.label());
    let attempt = batch.start(job, &context.recipient, &at, &title, date.as_deref())?;
    transmit(store, context, attempt, send)
}

// После фиксации попытки другой процесс мог принять новый акт.
// Вторую блокировку держим только на время синхронной имитации без сети.
fn transmit(
    store: &mut Store,
    context: &Context,
    attempt: i64,
    send: impl FnOnce(Message) -> Option<Outcome>,
) -> Result<()> {
    let current = store.delivery(&context.hearing)?;
    let Some(last) = current.attempts().last() else {
        return Ok(());
    };
    if !context.permitted() || !current.pending().is_empty() || last.id != attempt {
        return Ok(());
    }
    let hearing = current.history().hearing();
    let expired = matches!(hearing.status(), Status::Scheduled(_))
        && hearing.upcoming(context.as_of).is_none();
    let previous = previous_calendars(current.attempts(), last.job);
    let title = summary(hearing, &previous, expired);
    let notice = message(context, hearing, &title);
    if let Some(outcome) = send(notice) {
        current.finish(attempt, outcome)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use legalflow_matching::{Check, Entry};

    #[test]
    fn late_mail_between_transactions_changes_both_notice_and_receipt() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("chat.sqlite");
        let mut db = Store::open(&path)?;
        let mut other = Store::open(&path)?;
        let data = include_str!("../../../examples/telegram.json");
        let mut input: serde_json::Value = serde_json::from_str(data)?;
        input.as_object_mut().unwrap().remove("reply");
        let context: Context = serde_json::from_value(input)?;
        let id = &context.hearing;
        let check = |data: &str| -> Result<Check> {
            let mut data: serde_json::Value = serde_json::from_str(data)?;
            Ok(serde_json::from_value(data["checks"][0].take())?)
        };
        let initial = check(include_str!("../../../examples/initial.json"))?;
        db.check(id, &initial)?;
        let data = include_str!("../../../examples/cancel-move.json");
        let mut data: serde_json::Value = serde_json::from_str(data)?;
        let cancel: Entry = serde_json::from_value(data["reports"][0].take())?;
        db.record(id, 1, &cancel)?;
        let batch = db.delivery(id)?;
        let title = summary(batch.history().hearing(), &[], false);
        assert!(title.contains("25.01.2030"));
        let job = *batch.pending().last().unwrap();
        let at = context.as_of.to_rfc3339();
        let attempt = batch.start(job, "owner", &at, &title, None)?;
        let mail = check(include_str!("../../../examples/recovered.json"))?;
        other.check(id, &mail)?;
        let mut received = String::new();
        transmit(&mut db, &context, attempt, |message| {
            received = message.text;
            Some(Outcome::Accepted)
        })?;
        assert!(received.contains("28.01.2030"));
        drop(db);
        let mut reopened = Store::open(&path)?;
        let batch = reopened.delivery(id)?;
        let receipt = &batch.attempts()[0];
        assert_eq!(receipt.outcome, Outcome::Accepted);
        assert!(received.contains(&receipt.summary), "{}", receipt.summary);
        Ok(())
    }
}

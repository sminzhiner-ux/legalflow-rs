//! Одно актуальное сообщение владельцу из очереди одного заседания.
use chrono::{DateTime, Utc};
use legalflow_hearings::{Fact, Hearing, Identity, Slot, Source, Status};
use legalflow_storage::{Delivery, Outcome, Store};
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

pub fn describe(before: &Status, after: &Status) -> String {
    match (before, after) {
        (Status::Scheduled(old), Status::Scheduled(new)) => {
            let title = if old.start == new.start {
                "Изменились сведения о заседании"
            } else {
                "Заседание перенесено"
            };
            format!(
                "{title}. Было {}. Стало {}. Проверьте календарь.",
                old.label(),
                new.label()
            )
        }
        (_, Status::Scheduled(slot)) => format!("Назначено заседание. {}", slot.label()),
        (Status::Scheduled(old), Status::Cancelled) => {
            format!("Отменено заседание {}. Проверьте календарь.", old.label())
        }
        (_, Status::Cancelled) => "Заседание отменено. Проверьте календарь.".into(),
        (_, Status::Review) => "Требуется сверка. Проверьте календарь.".into(),
        (_, Status::Empty) => unreachable!("у обработанного заседания есть основание"),
    }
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

fn previous_calendar<'a>(batch: &'a Delivery<'_>, job: i64) -> Option<&'a Slot> {
    batch
        .attempts
        .iter()
        .rev()
        .filter(|a| a.job < job && a.outcome != Outcome::Rejected)
        .find_map(|a| {
            let (_, change) = batch.changes.iter().find(|(id, _)| *id == a.job)?;
            match &change.after {
                Status::Scheduled(slot) => Some(slot),
                _ => None,
            }
        })
}

fn summary(batch: &Delivery<'_>, job: i64) -> Result<String> {
    let hearing = batch.history.hearing();
    let (last, change) = batch.changes.last().ok_or("Нет изменения для отправки")?;
    if job != *last {
        return Err("Задание расходится с историей".into());
    }
    let current = hearing.status();
    let previous = previous_calendar(batch, job);
    let mut text = match &current {
        Status::Cancelled if previous.is_some() => match &change.before {
            Status::Scheduled(old) => format!("Отменено заседание {}.", old.label()),
            _ => "Заседание отменено.".into(),
        },
        Status::Scheduled(slot) if hearing.selected().is_some() => {
            format!("Время подтверждено юристом. {}.", slot.label())
        }
        Status::Scheduled(slot) if hearing.resolved_by_act() => {
            format!("Время выбрано по тексту определения. {}.", slot.label())
        }
        _ => describe(&change.before, &current),
    };
    if let Some(old) = previous
        && (current == Status::Cancelled
            || !matches!(&change.before, Status::Scheduled(slot) if old == slot)
            || hearing.selected().is_some())
    {
        let label = old.label();
        write!(text, " Проверьте прежнюю запись в календаре - {label}.")?;
    }
    Ok(text)
}

fn message(context: &Context, hearing: &Hearing, summary: &str) -> Message {
    let id = hearing.identity();
    let mut text = format!(
        "{}\n{} · {} · https://court.invalid/{}\n{}\n{}\n",
        context.parties, id.number, context.title, id.case_id, summary, id.court
    );
    if hearing.resolved_by_act() || hearing.status() == Status::Review {
        if hearing.resolved_by_act() {
            text.push_str(
                "Сведения источников расходятся. Проверьте прежнюю запись в календаре.\n",
            );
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
    let Some(&job) = batch.pending.last() else {
        return Ok(());
    };
    let hearing = batch.history.hearing();
    let expired = matches!(hearing.status(), Status::Scheduled(_))
        && hearing.upcoming(context.as_of).is_none();
    if expired
        || batch
            .attempts
            .iter()
            .any(|a| a.job == job && a.outcome != Outcome::Rejected)
    {
        return batch.retire();
    }
    let title = summary(&batch, job)?;
    let at = context.as_of.to_rfc3339();
    let attempt = batch.start(job, &context.recipient, &at, &title)?;

    // После фиксации попытки другой процесс мог принять новый акт.
    // Вторую блокировку держим только на время синхронной имитации без сети.
    let current = store.delivery(&context.hearing)?;
    if !context.permitted()
        || !current.pending.is_empty()
        || current.attempts.last().map(|a| a.id) != Some(attempt)
    {
        return Ok(());
    }
    let title = summary(&current, job)?;
    let notice = message(context, current.history.hearing(), &title);
    if let Some(outcome) = send(notice) {
        current.finish(attempt, outcome)?;
    }
    Ok(())
}

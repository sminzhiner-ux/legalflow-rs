//! Одно актуальное сообщение владельцу из очереди одного заседания.
mod dispatch;
pub mod invitations;
pub use dispatch::{
    Part, Selection, Sender, attempt_view, authorized, outstanding_file, owner, queue_updates, result,
    select,
};

#[cfg(test)]
mod recovery;

use chrono::{DateTime, Utc};
use legalflow_hearings::{Action, Fact, Hearing, Identity, Source, Status};
use legalflow_storage::{Attempt, Outcome};
use serde::{Deserialize, Serialize};
use std::fmt::Write;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Context {
    pub hearing: Identity,
    pub as_of: DateTime<Utc>,
    pub parties: String,
    pub title: String,
    #[serde(skip)]
    pub link: Option<String>,
    #[serde(flatten)]
    pub chat: Chat,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Chat {
    #[serde(skip)]
    pub network: bool,
    #[serde(skip)]
    pub deferred_order: Option<String>,
    #[serde(skip)]
    pub deferred_hearing: Option<String>,
    #[serde(skip)]
    pub runtime: Option<std::sync::Arc<crate::cases::calendar::Session>>,
    pub recipient: String,
    confirmed_private_chat: bool,
    access: bool,
    subscribed: bool,
    channel_allowed: bool,
}

impl Context {
    pub fn permitted(&self) -> bool {
        self.chat.permitted()
    }
}

impl Chat {
    pub fn permitted(&self) -> bool {
        self.owner_channel() && self.subscribed
    }

    pub fn owner_channel(&self) -> bool {
        self.recipient == "owner"
            && self.confirmed_private_chat
            && self.access
            && self.channel_allowed
    }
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
    change_description(before, after, previous, None)
}

fn change_description(
    before: &Status,
    after: &Status,
    previous: &[&str],
    correction: Option<Action>,
) -> String {
    let mut text = match (before, after) {
        (_, Status::Scheduled(slot)) if correction.is_some() => {
            let title = match correction {
                Some(Action::Undo {}) => "Отмена правки",
                Some(Action::Automatic {}) => "Возврат к автоматическому выбору",
                _ => "Правка времени юристом",
            };
            match before {
                Status::Scheduled(old) => {
                    format!("{title}. Было {}. Стало {}.", old.label(), slot.label())
                }
                _ => format!("{title}. {}", slot.label()),
            }
        }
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
    if previous.len() > 1
        && let Some(label) = &mentioned
    {
        write!(text, " Проверьте запись в календаре на {label}.").unwrap();
        added = true;
    }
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
pub fn previous_calendars(attempts: &[Attempt], job: i64) -> Vec<&str> {
    let mut dates = Vec::new();
    for attempt in attempts.iter().rev() {
        if attempt.job >= job || attempt.file == Some(Outcome::Rejected) {
            continue;
        }
        let Some(label) = attempt.calendar_label.as_deref() else {
            continue;
        };
        if !dates.contains(&label) {
            dates.push(label);
        }
        if attempt.file == Some(Outcome::Accepted) {
            break;
        }
    }
    dates
}

struct Correction {
    action: Action,
    before: Status,
    announced: bool,
}

fn pending_details(
    hearing: &Hearing,
    attempts: &[Attempt],
    job: i64,
    now: DateTime<Utc>,
    correction: Option<Correction>,
) -> Option<String> {
    if attempts
        .iter()
        .any(|a| a.job == job && a.outcome != Outcome::Rejected)
    {
        return None;
    }
    details(hearing, attempts, job, now, correction)
}

fn details(
    hearing: &Hearing,
    attempts: &[Attempt],
    job: i64,
    now: DateTime<Utc>,
    correction: Option<Correction>,
) -> Option<String> {
    let previous = previous_calendars(attempts, job);
    if let Some(reason) = hearing.order_warning() {
        let mut text = format!("Требуется сверка - {reason}. Файл приостановлен.");
        for label in previous {
            write!(text, " Проверьте запись в календаре на {label}.").unwrap();
        }
        return Some(text);
    }
    let current = hearing.status();
    let mut text = String::new();
    let (action, before) = if let Some(edit) = correction {
        if !edit.announced
            && let Status::Scheduled(old) = hearing.before_current_act()
        {
            match hearing.automatic_status() {
                Status::Scheduled(new) if old.start != new.start => {
                    write!(
                        text,
                        "Заседание перенесено с {} на {}. ",
                        old.label(),
                        new.label()
                    )
                    .unwrap();
                }
                Status::Review => {
                    write!(
                        text,
                        "Источники расходятся. Сверьте, перенесено ли заседание с {}. ",
                        old.label()
                    )
                    .unwrap();
                }
                _ => {}
            }
        }
        (Some(edit.action), edit.before)
    } else {
        (None, hearing.before_current_act())
    };
    text.push_str(&change_description(&before, &current, &previous, action));
    if let Status::Scheduled(_) = current {
        if hearing.selected().is_some() {
            text.push_str(" Время подтверждено юристом.");
        } else if hearing.resolved_by_act() {
            text.push_str(" Время выбрано по тексту определения.");
        }
        if hearing.upcoming(now).is_none() {
            if previous.is_empty() && action.is_none() {
                return None;
            }
            text.push_str(" Указанное время уже прошло. Новый файл не выдаётся.");
        }
    }
    Some(text)
}

fn message(context: &Context, hearing: &Hearing, summary: &str) -> String {
    let id = hearing.identity();
    let link = context
        .link
        .clone()
        .unwrap_or_else(|| format!("https://court.invalid/{}", id.case_id));
    let mut text = format!(
        "{}\n{} · {} · {link}\n{summary}\n{}\n",
        context.parties, id.number, context.title, id.court
    );
    explain(&mut text, hearing, context.as_of);
    text
}

pub fn explain(text: &mut String, hearing: &Hearing, now: DateTime<Utc>) {
    if hearing.order_warning().is_some() {
        review_details(text, hearing);
    } else if hearing.resolved_by_act() || hearing.status() == Status::Review {
        if hearing.resolved_by_act() {
            text.push_str("Сведения источников расходятся.\n");
        } else {
            text.push_str("Сведения неполны или противоречат друг другу. Файл приостановлен.\n");
            writeln!(text, "{}", hearing.review_reason()).unwrap();
        }
        review_details(text, hearing);
    } else {
        for (_, act, source) in hearing.current_facts() {
            let name = match source {
                Source::Kad => "По данным КАД",
                _ => source_name(source),
            };
            writeln!(text, "{name} · {act}").unwrap();
        }
    }
    if hearing.calendar_limit_reached() && hearing.upcoming(now).is_some() {
        text.push_str("Исчерпаны номера версий календаря. Файл не сформирован.");
    }
}

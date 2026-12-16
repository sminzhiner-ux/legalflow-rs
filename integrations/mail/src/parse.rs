//! Два вымышленных текстовых шаблона. Неизвестное поле не игнорируем.
use super::{Change, GUARD, Hearing, Notice, Original};
use chrono::{DateTime, Datelike, NaiveDate, NaiveDateTime, Utc};

pub(super) fn id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

pub(super) fn hearing(line: &str, title: &str) -> Option<Hearing> {
    let fields: Vec<_> = line.strip_prefix("Заседание: ")?.split(" | ").collect();
    let [session, order, rest @ ..] = fields.as_slice() else {
        return None;
    };
    let change = match rest {
        ["отменено"] => Change::Cancelled,
        ["время уточняется"] => Change::Unclear,
        [local, zone] | [local, zone, _] => {
            let local = NaiveDateTime::parse_from_str(local, "%d.%m.%Y %H:%M").ok()?;
            let room = rest.get(2).map(|s| s.to_string());
            if !(1..=9999).contains(&local.year())
                || zone.trim().is_empty()
                || room.as_deref().is_some_and(|r| r.trim().is_empty())
            {
                return None;
            }
            Change::Scheduled(local, zone.to_string(), room)
        }
        _ => return None,
    };
    let order = order.parse().ok()?;
    if !id(session) || order == 0 || order > i32::MAX as u32 || !consistent(title, &change) {
        return None;
    }
    Some(Hearing::Known {
        session: session.to_string(),
        order,
        change,
    })
}

fn action(title: &str) -> &str {
    let action = title.strip_prefix("определение ").unwrap_or_default();
    action
        .strip_suffix(" судебного заседания")
        .unwrap_or(action)
}

pub(super) fn transfer_title(title: &str) -> bool {
    matches!(action(&title.to_lowercase()), "об отложении" | "о переносе")
}

impl Notice {
    pub fn cancellation(&self) -> bool {
        action(&self.title.to_lowercase()) == "об отмене"
    }

    pub fn unlinked_hearing(&self) -> bool {
        self.proceeding.is_none()
            && self.hearing.is_none()
            && matches!(
                action(&self.title.to_lowercase()),
                "об отмене" | "о назначении"
            )
    }
}

fn consistent(title: &str, change: &Change) -> bool {
    let title = title.to_lowercase();
    match change {
        Change::Cancelled => action(&title) == "об отмене",
        _ => action(&title) == "о назначении" || transfer_title(&title),
    }
}

pub(super) fn filename(name: &str) -> bool {
    name.len() <= 255
        && !name.starts_with('.')
        && name.to_ascii_lowercase().ends_with(".pdf")
        && !name.contains(['/', '\\', ':', '<', '>', '|', '*', '?', '"'])
        && !name.chars().any(char::is_control)
}

pub(super) fn notice(
    uid: u32,
    service: &str,
    received_at: DateTime<Utc>,
    number: &str,
    body: &str,
) -> Option<Notice> {
    let mut lines = body.lines();
    if lines.next()? != service {
        return None;
    }
    let subject = lines.next()?;
    let (prefix, suffix, file) = match service {
        "Электронный страж" => {
            ("По делу ", " опубликован судебный акт", "Скачать: ")
        }
        "Мой арбитр" => ("Суд направил документ по делу № ", "", "Вложение: "),
        _ => return None,
    };
    if subject.strip_prefix(prefix)?.strip_suffix(suffix)? != number {
        return None;
    }
    let court = lines.next()?.strip_prefix("Суд: ")?;
    let stage = lines.next()?.strip_prefix("Инстанция: ")?;
    let mut parties = Vec::new();
    let mut line = lines.next()?;
    while let Some(party) = line.strip_prefix("Участник: ") {
        let (role, name) = party.split_once(" | ")?;
        parties.push((role.into(), name.into()));
        line = lines.next()?;
    }
    let proceeding = line.strip_prefix("Производство: ")?;
    let act: Vec<_> = lines.next()?.strip_prefix("Акт: ")?.split(" | ").collect();
    let [event, date, title] = act.as_slice() else {
        return None;
    };
    let date = NaiveDate::parse_from_str(date, "%d.%m.%Y").ok()?;
    let mut tail = lines.next()?;
    let session = if tail.starts_with("Заседание: ") {
        let parsed = hearing(tail, title)?;
        tail = lines.next()?;
        Some(parsed)
    } else {
        None
    };
    if lines.next().is_some()
        || body.lines().any(|s| s.chars().any(char::is_control))
        || !event.split(':').all(id)
        || event.matches(':').count() > 1
        || !(1..=9999).contains(&date.year())
        || title.trim() != *title
        || title.is_empty()
        || parties.is_empty()
    {
        return None;
    }
    let location = tail.strip_prefix(file)?;
    let original = if service == "Электронный страж" {
        location.strip_prefix("https://kad.arbitr.ru/PdfDocument/")?;
        Original::Link(location.into())
    } else {
        if !filename(location) {
            return None;
        }
        Original::Attachment(location.into())
    };
    // В остальных полях ссылки недопустимы.
    if body
        .lines()
        .take_while(|s| *s != tail)
        .any(|s| s.contains("://"))
    {
        return None;
    }
    Some(Notice {
        uid,
        sender: GUARD.into(),
        service: service.into(),
        received_at,
        number: number.into(),
        court: court.into(),
        stage: stage.into(),
        parties,
        proceeding: Some(proceeding.into()),
        event: event.to_string(),
        date,
        title: title.to_string(),
        hearing: session,
        original,
    })
}

//! Учебная HTML-сводка. Читаем только текст и адреса, без браузера и сети.
use super::{GUARD, Notice, Original, parse::hearing};
use chrono::{DateTime, Datelike, NaiveDate, Utc};
use html5gum::{Token, Tokenizer};

const START: &str = "Новая информация по делу";

enum Part {
    Text(String),
    Link(String),
}

fn parts(html: &str) -> Option<Vec<Part>> {
    let mut out = Vec::new();
    let mut stack = Vec::new();
    for token in Tokenizer::new(html) {
        match token.ok()? {
            Token::StartTag(tag) => {
                let name = std::str::from_utf8(&tag.name).ok()?;
                match name {
                    "a" => {
                        if tag.attributes.len() != 1 {
                            return None;
                        }
                        let (key, value) = tag.attributes.iter().next()?;
                        if key.as_slice() != b"href" {
                            return None;
                        }
                        let url = std::str::from_utf8(&value.value).ok()?;
                        out.push(Part::Link(url.into()));
                    }
                    "html" | "body" | "h2" | "table" | "tr" | "td" | "span" | "p"
                        if tag.attributes.is_empty() => {}
                    _ => return None,
                }
                if stack.len() > 32 {
                    return None;
                }
                stack.push(tag.name);
            }
            Token::EndTag(tag) if stack.pop()? == tag.name => {}
            Token::String(s) => {
                let text = std::str::from_utf8(&s.value).ok()?.trim();
                if !text.is_empty() {
                    if text.contains("://") || text.chars().any(char::is_control) {
                        return None;
                    }
                    out.push(Part::Text(text.into()));
                }
            }
            Token::Doctype(_) | Token::Comment(_) => {}
            _ => return None,
        }
    }
    stack.is_empty().then_some(out)
}

fn text<'a>(parts: &mut std::slice::Iter<'a, Part>) -> Option<&'a str> {
    match parts.next()? {
        Part::Text(s) => Some(s),
        _ => None,
    }
}

fn link<'a>(parts: &mut std::slice::Iter<'a, Part>, prefix: &str) -> Option<&'a str> {
    match parts.next()? {
        Part::Link(url) => url.strip_prefix(prefix),
        _ => None,
    }
}

pub(super) fn parse(uid: u32, at: DateTime<Utc>, body: &str) -> Option<Vec<Notice>> {
    let fields = parts(body)?;
    let mut rows = fields.iter();
    let mut notices = Vec::new();
    while !rows.as_slice().is_empty() {
        if text(&mut rows)? != START {
            return None;
        }
        let key = link(&mut rows, "https://kad.arbitr.ru/Card/")?;
        let number = text(&mut rows)?;
        let court = text(&mut rows)?.strip_prefix("Суд: ")?;
        let stage = text(&mut rows)?;
        if text(&mut rows)? != "Истцы" {
            return None;
        }
        let plaintiff = text(&mut rows)?;
        if text(&mut rows)? != "Ответчики" {
            return None;
        }
        let respondent = text(&mut rows)?;
        let first = notices.len();
        while let Some(Part::Text(line)) = rows.as_slice().first() {
            if line == START {
                break;
            }
            let (kind, date) = text(&mut rows)?.split_once(" от ")?;
            let date = NaiveDate::parse_from_str(date, "%d.%m.%Y").ok()?;
            if !(1..=9999).contains(&date.year()) {
                return None;
            }
            let path = link(&mut rows, "https://kad.arbitr.ru/PdfDocument/")?;
            if path.contains(['?', '#']) {
                return None;
            }
            let (_, rest) = path.split_once('/')?;
            let (event, _) = rest.split_once('/')?;
            if !super::parse::id(event) {
                return None;
            }
            let title = format!("{kind} {}", text(&mut rows)?);
            let session = match rows.as_slice().first() {
                Some(Part::Text(s)) if s.starts_with("Заседание: ") => {
                    Some(hearing(text(&mut rows)?, &title)?)
                }
                _ => None,
            };
            notices.push(Notice {
                uid,
                received_at: at,
                sender: GUARD.into(),
                service: "Электронный страж".into(),
                number: number.into(),
                court: court.into(),
                stage: stage.into(),
                parties: vec![
                    ("истец".into(), plaintiff.into()),
                    ("ответчик".into(), respondent.into()),
                ],
                proceeding: Some(key.into()),
                event: event.into(),
                date,
                title,
                hearing: session,
                original: Original::Link(format!("https://kad.arbitr.ru/PdfDocument/{path}")),
            });
        }
        if first == notices.len() {
            return None;
        }
    }
    (!notices.is_empty()).then_some(notices)
}

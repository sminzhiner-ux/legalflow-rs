//! Единая запись одного подтверждённого события по RFC 5545.
//! Выбор даты, адресата и разрешения на выдачу остаётся у вызывающего кода.
use chrono::{DateTime, NaiveDate, Utc};

pub enum Start {
    Timed(DateTime<Utc>),
    Day(NaiveDate),
}

pub struct Event {
    pub key: String,
    pub sequence: u32,
    pub start: Start,
    pub summary: String,
    pub location: Option<String>,
    pub description: String,
}

// RFC 5545, 3.1. Предел задан в октетах, включая пробел продолжения.
fn line(out: &mut String, mut value: &str) {
    let mut limit = 75;
    while value.len() > limit {
        let n = value.floor_char_boundary(limit);
        out.push_str(&value[..n]);
        out.push_str("\r\n ");
        value = &value[n..];
        limit = 74;
    }
    out.push_str(value);
    out.push_str("\r\n");
}

fn text(s: &str) -> String {
    s.replace(['\r', '\0'], " ")
        .replace('\\', "\\\\")
        .replace(',', "\\,")
        .replace(';', "\\;")
        .replace('\n', "\\n")
}

impl Event {
    pub fn encode(&self, now: DateTime<Utc>) -> Option<String> {
        if self.key.is_empty()
            || !self
                .key
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-' | b'_'))
        {
            return None;
        }
        let mut out = String::new();
        let mut add = |s: &str| line(&mut out, s);
        add("BEGIN:VCALENDAR");
        add("VERSION:2.0");
        add(match self.start {
            Start::Timed(_) => "PRODID:-//LegalFlow//Hearings//RU",
            Start::Day(_) => "PRODID:-//LegalFlow//Deadlines//RU",
        });
        add("BEGIN:VEVENT");
        add(&format!("UID:{}@legalflow.invalid", self.key));
        add(&format!("SEQUENCE:{}", self.sequence));
        add(&format!("DTSTAMP:{}", now.format("%Y%m%dT%H%M%SZ")));
        match self.start {
            Start::Timed(at) => {
                add(&format!("DTSTART:{}", at.format("%Y%m%dT%H%M%SZ")));
                add("DURATION:PT30M");
            }
            Start::Day(day) => {
                add(&format!("DTSTART;VALUE=DATE:{}", day.format("%Y%m%d")));
                add(&format!(
                    "DTEND;VALUE=DATE:{}",
                    day.succ_opt()?.format("%Y%m%d")
                ));
            }
        }
        add("CLASS:PRIVATE");
        add(&format!("SUMMARY:{}", text(&self.summary)));
        if let Some(location) = &self.location {
            add(&format!("LOCATION:{}", text(location)));
        }
        add(&format!("DESCRIPTION:{}", text(&self.description)));
        add("END:VEVENT");
        add("END:VCALENDAR");
        Some(out)
    }
}

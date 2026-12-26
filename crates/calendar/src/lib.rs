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

/// Ожидаемые поля одного события. Модель получает значения без готового файла.
pub struct Expected {
    pub product: &'static str,
    pub fields: Vec<(&'static str, String)>,
}

impl Event {
    pub fn prepare(&self, now: DateTime<Utc>) -> Option<Expected> {
        if self.key.is_empty()
            || !self
                .key
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-' | b'_'))
        {
            return None;
        }
        let mut fields = vec![
            ("UID", format!("{}@legalflow.invalid", self.key)),
            ("SEQUENCE", self.sequence.to_string()),
            ("DTSTAMP", now.format("%Y%m%dT%H%M%SZ").to_string()),
        ];
        let product = match self.start {
            Start::Timed(at) => {
                fields.push(("DTSTART", at.format("%Y%m%dT%H%M%SZ").to_string()));
                fields.push(("DURATION", "PT30M".to_string()));
                "-//LegalFlow//Hearings//RU"
            }
            Start::Day(day) => {
                let end = day.succ_opt()?;
                fields.push(("DTSTART;VALUE=DATE", day.format("%Y%m%d").to_string()));
                fields.push(("DTEND;VALUE=DATE", end.format("%Y%m%d").to_string()));
                "-//LegalFlow//Deadlines//RU"
            }
        };
        fields.push(("CLASS", "PRIVATE".to_string()));
        fields.push(("SUMMARY", text(&self.summary)));
        if let Some(location) = &self.location {
            fields.push(("LOCATION", text(location)));
        }
        fields.push(("DESCRIPTION", text(&self.description)));
        Some(Expected { product, fields })
    }

    pub fn encode(&self, now: DateTime<Utc>) -> Option<String> {
        Some(self.prepare(now)?.program())
    }
}

impl Expected {
    pub fn program(&self) -> String {
        let mut out = String::new();
        line(&mut out, "BEGIN:VCALENDAR");
        line(&mut out, "VERSION:2.0");
        line(&mut out, &format!("PRODID:{}", self.product));
        line(&mut out, "BEGIN:VEVENT");
        for (key, value) in &self.fields {
            line(&mut out, &format!("{key}:{value}"));
        }
        line(&mut out, "END:VEVENT");
        line(&mut out, "END:VCALENDAR");
        out
    }

    /// Пропускаем только перестановку известных полей внутри одного события.
    /// Приводим переносы к CRLF и переносу длинных строк по RFC 5545.
    pub fn verify(&self, file: &str) -> Option<String> {
        if file.len() > 65536 {
            return None;
        }
        let unfolded = file
            .replace("\r\n", "\n")
            .replace("\n ", "")
            .replace("\n\t", "");
        let mut rows: Vec<_> = unfolded.lines().collect();
        if rows.len() != self.fields.len() + 6
            || rows[0] != "BEGIN:VCALENDAR"
            || rows[3] != "BEGIN:VEVENT"
            || rows[rows.len() - 2..] != ["END:VEVENT", "END:VCALENDAR"]
        {
            return None;
        }
        if rows[1] != "VERSION:2.0" {
            rows.swap(1, 2);
        }
        if rows[1] != "VERSION:2.0" || rows[2].strip_prefix("PRODID:")? != self.product {
            return None;
        }
        let mut remaining = self.fields.clone();
        for value in &rows[4..rows.len() - 2] {
            let (name, text) = value.split_once(':')?;
            let pos = remaining
                .iter()
                .position(|(k, v)| *k == name && v == text)?;
            remaining.swap_remove(pos);
        }
        let mut output = String::new();
        for row in rows {
            line(&mut output, row);
        }
        Some(output)
    }
}

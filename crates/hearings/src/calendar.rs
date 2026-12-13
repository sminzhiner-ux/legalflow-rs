use crate::{Hearing, Slot, Source};
use chrono::{DateTime, Utc};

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
    s.replace('\\', "\\\\")
        .replace(',', "\\,")
        .replace(';', "\\;")
        .replace('\n', "\\n")
}

impl Hearing {
    pub fn calendar_limit_reached(&self) -> bool {
        self.sequence > crate::MAX_ORDER
    }

    pub fn calendar_slot(&self, now: DateTime<Utc>) -> Option<Slot> {
        if self.calendar_limit_reached() || self.order_warning().is_some() {
            return None;
        }
        self.upcoming(now)
    }

    /// Каждый запрос читает текущее состояние. Старый PDF не является
    /// самостоятельным основанием для выгрузки.
    pub fn calendar(&self, now: DateTime<Utc>) -> Option<String> {
        let slot = self.calendar_slot(now)?;
        let sequence = self.sequence;
        let id = self.identity();
        let mut out = String::new();
        let mut add = |s: &str| line(&mut out, s);
        add("BEGIN:VCALENDAR");
        add("VERSION:2.0");
        add("PRODID:-//LegalFlow//Hearings//RU");
        add("BEGIN:VEVENT");
        add(&format!("UID:{}@legalflow.invalid", id.key()));
        add(&format!("SEQUENCE:{sequence}"));
        add(&format!("DTSTAMP:{}", now.format("%Y%m%dT%H%M%SZ")));
        add(&format!("DTSTART:{}", slot.start.format("%Y%m%dT%H%M%SZ")));
        add("DURATION:PT30M");
        add("CLASS:PRIVATE");
        add(&format!("SUMMARY:Заседание · {}", text(&id.number)));
        let mut location = id.court.clone();
        if let Some(room) = &slot.room {
            location.push_str(&format!(", {room}"));
        }
        add(&format!("LOCATION:{}", text(&location)));
        let mut description = format!("Начало: {}\nДля календаря отведено 30 минут.", slot.label());
        if self.selected().is_some() {
            description.push_str("\nВремя подтверждено юристом.");
        } else if self.resolved_by_act() {
            description.push_str("\nВремя по тексту определения. Сведения источников расходятся.");
        }
        for (_, act, source) in self.current_facts() {
            let label = match source {
                Source::Kad => "По данным КАД",
                Source::Mail => "Судебная почта",
                Source::Pdf => "Судебный акт",
                Source::ActText => "Текст определения",
            };
            description.push_str(&format!("\n{label}: {act}"));
        }
        add(&format!("DESCRIPTION:{}", text(&description)));
        add("END:VEVENT");
        add("END:VCALENDAR");
        Some(out)
    }
}

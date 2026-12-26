use crate::{Hearing, Slot, Source};
use chrono::{DateTime, Utc};
use legalflow_calendar::{Event, Start};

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
        self.event(now)?.encode(now)
    }

    pub fn event(&self, now: DateTime<Utc>) -> Option<Event> {
        let slot = self.calendar_slot(now)?;
        let sequence = self.sequence;
        let id = self.identity();
        let mut location = id.court.clone();
        if let Some(room) = &slot.room {
            location.push_str(&format!(", {room}"));
        }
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
        Some(Event {
            key: id.key(),
            sequence,
            start: Start::Timed(slot.start),
            summary: format!("Заседание · {}", id.number),
            location: Some(location),
            description,
        })
    }
}

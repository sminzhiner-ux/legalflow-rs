//! Единое состояние заседания для плана, уведомлений и календаря.
//! Сопоставление актов разных источников выполняется до передачи сюда.
mod calendar;

use chrono::{DateTime, Datelike, NaiveDateTime, TimeZone, Timelike, Utc};
use chrono_tz::Tz;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Identity {
    pub case_id: String,
    pub proceeding_id: String,
    pub court_id: String,
    pub hearing_id: String,
    pub number: String,
    pub court: String,
}

impl Identity {
    /// Общий ключ истории и календаря. В проверенных идентификаторах нет точек.
    pub fn key(&self) -> String {
        format!(
            "{}.{}.{}.{}",
            self.case_id, self.proceeding_id, self.court_id, self.hearing_id
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    Kad,
    Mail,
    Pdf,
}

/// Один акт во всех источниках имеет одинаковый order. Порядок задаётся
/// по юридической последовательности актов, а не по моменту получения.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Report {
    pub order: u32,
    pub act: String,
    pub source: Source,
    pub decision: Decision,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Decision {
    Scheduled {
        local: NaiveDateTime,
        zone: String,
        room: Option<String>,
    },
    Cancelled {},
    Unclear {},
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct Slot {
    pub start: DateTime<Utc>,
    zone: String,
    pub room: Option<String>,
}

impl Slot {
    pub fn label(&self) -> String {
        let zone: Tz = self.zone.parse().expect("проверенный часовой пояс");
        let local = self.start.with_timezone(&zone);
        let moscow = self.start.with_timezone(&chrono_tz::Europe::Moscow);
        let mut label = format!(
            "{} по времени суда (UTC{})",
            local.format("%d.%m.%Y %H:%M"),
            local.format("%:z")
        );
        if local.naive_local() != moscow.naive_local() {
            label.push_str(&format!(" · {} МСК", moscow.format("%d.%m.%Y %H:%M")));
        }
        if let Some(room) = &self.room {
            label.push_str(&format!(" · {room}"));
        }
        label
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Fact {
    Scheduled(Slot),
    Cancelled,
    Unclear,
}

fn valid_text(s: &str) -> bool {
    !s.trim().is_empty() && !s.chars().any(char::is_control)
}

impl Decision {
    fn resolve(self) -> Result<Fact, &'static str> {
        match self {
            Self::Cancelled {} => Ok(Fact::Cancelled),
            Self::Unclear {} => Ok(Fact::Unclear),
            Self::Scheduled { local, zone, room } => {
                if room.as_deref().is_some_and(|s| !valid_text(s)) {
                    return Err("Некорректное обозначение зала");
                }
                // Не подменяем неизвестное, пропущенное или двусмысленное время.
                let Some(start) = zone
                    .parse::<Tz>()
                    .ok()
                    .and_then(|tz| tz.from_local_datetime(&local).single())
                    .map(|t| t.to_utc())
                else {
                    return Ok(Fact::Unclear);
                };
                if !(1..=9999).contains(&start.year())
                    || local.second() != 0
                    || local.nanosecond() != 0
                {
                    return Err("Дата или точность времени вне поддерживаемого диапазона");
                }
                Ok(Fact::Scheduled(Slot { start, zone, room }))
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub enum Status {
    Empty,
    Scheduled(Slot),
    Cancelled,
    Review,
}

#[derive(Debug)]
pub struct Change {
    pub before: Status,
    pub after: Status,
}

#[derive(Default)]
struct Evidence {
    // Сохраняем происхождение даже при одинаковых решениях.
    facts: BTreeMap<Fact, BTreeSet<(String, Source)>>,
}

impl Evidence {
    fn status(&self) -> Status {
        let mut result = Status::Empty;
        for fact in self.facts.keys() {
            match (&mut result, fact) {
                (Status::Empty, Fact::Cancelled) => result = Status::Cancelled,
                (Status::Empty, Fact::Scheduled(slot)) => result = Status::Scheduled(slot.clone()),
                (Status::Scheduled(a), Fact::Scheduled(b))
                    if a.start == b.start && a.zone == b.zone =>
                {
                    if a.room.is_some() && b.room.is_some() && a.room != b.room {
                        return Status::Review;
                    }
                    if a.room.is_none() {
                        a.room.clone_from(&b.room);
                    }
                }
                _ => return Status::Review,
            }
        }
        result
    }
}

pub struct Hearing {
    identity: Identity,
    orders: BTreeMap<u32, Evidence>,
    acts: BTreeMap<String, u32>,
}

impl Hearing {
    pub fn new(identity: Identity) -> Result<Self, &'static str> {
        for id in [
            &identity.case_id,
            &identity.proceeding_id,
            &identity.court_id,
            &identity.hearing_id,
        ] {
            if id.is_empty()
                || !id
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
            {
                return Err("Недопустимый внутренний идентификатор");
            }
        }
        if !valid_text(&identity.number) || !valid_text(&identity.court) {
            return Err("Укажите номер дела и суд");
        }
        Ok(Self {
            identity,
            orders: BTreeMap::new(),
            acts: BTreeMap::new(),
        })
    }

    pub fn identity(&self) -> &Identity {
        &self.identity
    }

    pub fn status(&self) -> Status {
        self.orders
            .last_key_value()
            .map_or(Status::Empty, |(_, evidence)| evidence.status())
    }

    pub fn current_facts(&self) -> impl Iterator<Item = (&Fact, &str, Source)> {
        self.orders
            .last_key_value()
            .into_iter()
            .flat_map(|(_, evidence)| &evidence.facts)
            .flat_map(|(fact, origins)| {
                origins
                    .iter()
                    .map(move |(act, source)| (fact, act.as_str(), *source))
            })
    }

    pub fn upcoming(&self, now: DateTime<Utc>) -> Option<Slot> {
        match self.status() {
            Status::Scheduled(slot) if slot.start > now => Some(slot),
            _ => None,
        }
    }

    pub fn apply(&mut self, report: Report) -> Result<Option<Change>, &'static str> {
        let Report {
            order,
            act,
            source,
            decision,
        } = report;
        if !valid_text(&act) || order > i32::MAX as u32 {
            return Err("Проверьте основание и порядок акта");
        }
        if self.acts.get(&act).is_some_and(|old| *old != order) {
            return Err("Один акт получил разные номера порядка");
        }
        let fact = decision.resolve()?;
        let before = self.status();
        let same_order = self.orders.keys().next_back() == Some(&order);
        self.acts.insert(act.clone(), order);
        self.orders
            .entry(order)
            .or_default()
            .facts
            .entry(fact)
            .or_default()
            .insert((act, source));
        let after = self.status();
        // Для одного акта совместимые сведения могут лишь дополнить зал.
        // Расхождение по времени или залу уже переведёт заседание на сверку.
        if same_order
            && matches!(&before, Status::Scheduled(_))
            && matches!(&after, Status::Scheduled(_))
        {
            return Ok(None);
        }
        Ok((before != after).then_some(Change { before, after }))
    }
}

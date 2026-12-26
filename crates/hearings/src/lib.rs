//! Единое состояние заседания для плана, уведомлений и календаря.
//! Сопоставление актов разных источников выполняется до передачи сюда.
mod calendar;
mod review;
mod zone;

pub use review::{Action, Edit, Revision};
pub use zone::act_zone;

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
    pub fn case_key(&self) -> String {
        format!("{}.{}.{}", self.case_id, self.proceeding_id, self.court_id)
    }

    /// Общий ключ истории и календаря. В проверенных идентификаторах нет точек.
    pub fn key(&self) -> String {
        format!("{}.{}", self.case_key(), self.hearing_id)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    Kad,
    Mail,
    Pdf,
    /// Время установлено по тексту самого определения.
    ActText,
}

/// Верхняя граница SEQUENCE при передаче события в календарь.
pub const MAX_ORDER: u32 = i32::MAX as u32;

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

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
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
    pub fn local(&self) -> NaiveDateTime {
        let zone: Tz = self.zone.parse().expect("проверенный часовой пояс");
        self.start.with_timezone(&zone).naive_local()
    }

    pub fn zone(&self) -> &str {
        &self.zone
    }

    pub fn matches_local(&self, local: NaiveDateTime, zone: &str) -> bool {
        self.zone == zone
            && zone
                .parse::<Tz>()
                .is_ok_and(|tz| self.start.with_timezone(&tz).naive_local() == local)
    }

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
    choices: Vec<review::Choice>,
}

impl Evidence {
    fn act_time(&self) -> Option<DateTime<Utc>> {
        let mut time = None;
        for (fact, origins) in &self.facts {
            if origins.iter().any(|(_, source)| *source == Source::ActText) {
                let Fact::Scheduled(slot) = fact else {
                    return None;
                };
                if time.is_some_and(|old| old != slot.start) {
                    return None;
                }
                time = Some(slot.start);
            }
        }
        time
    }

    fn status(&self) -> Status {
        self.combined(self.choices.last())
    }

    fn combined(&self, choice: Option<&review::Choice>) -> Status {
        self.assess(choice).unwrap_or(Status::Review)
    }

    fn assess(&self, choice: Option<&review::Choice>) -> Result<Status, &'static str> {
        let act_time = self.act_time();
        let mut result = Status::Empty;
        for (fact, origins) in &self.facts {
            let mut fact = fact.clone();
            if let (Some(choice), Fact::Scheduled(slot)) = (choice, &mut fact) {
                if origins.iter().any(|(_, s)| !choice.accepts(*s, slot)) {
                    return Err("Новые сведения отличаются от проверенных юристом.");
                }
                slot.start = choice.slot.start;
            } else if let (Some(start), Fact::Scheduled(slot)) = (act_time, &mut fact) {
                slot.start = start;
            }
            match (&mut result, &fact) {
                (Status::Empty, Fact::Cancelled) => result = Status::Cancelled,
                (Status::Empty, Fact::Scheduled(slot)) => result = Status::Scheduled(slot.clone()),
                (Status::Scheduled(a), Fact::Scheduled(b))
                    if a.start == b.start && a.zone == b.zone =>
                {
                    if a.room.is_some() && b.room.is_some() && a.room != b.room {
                        return Err("Источники указывают разные залы.");
                    }
                    if a.room.is_none() {
                        a.room.clone_from(&b.room);
                    }
                }
                (_, Fact::Unclear) => {
                    return Err("Сверьте распоряжение, дату, время и часовой пояс.");
                }
                (Status::Scheduled(a), Fact::Scheduled(b)) if a.zone != b.zone => {
                    return Err("Источники указывают разные часовые пояса.");
                }
                (Status::Scheduled(_), Fact::Scheduled(_)) => {
                    return Err("Источники указывают разное время заседания.");
                }
                _ => return Err("Источники расходятся в сведениях об отмене."),
            }
        }
        Ok(result)
    }
}

pub struct Hearing {
    identity: Identity,
    orders: BTreeMap<u32, Evidence>,
    revisions: Vec<Revision>,
    sequence: u32,
    disputed_order: Option<(u32, &'static str)>,
    review_warning: Option<(u32, &'static str)>,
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
            revisions: Vec::new(),
            sequence: 0,
            disputed_order: None,
            review_warning: None,
        })
    }

    pub fn identity(&self) -> &Identity {
        &self.identity
    }

    /// Предшествующий акт по юридическому порядку может поступить позднее.
    /// Учитываем все известные к моменту выдачи уточнения этого акта.
    pub fn before_current_act(&self) -> Status {
        self.current_order()
            .map_or(Status::Empty, |order| self.before(order))
    }

    pub fn before(&self, order: u32) -> Status {
        self.orders
            .range(..order)
            .next_back()
            .map_or(Status::Empty, |(_, evidence)| evidence.status())
    }

    /// Противоречивая запись не меняет подтверждённые факты. До более нового
    /// акта её порядок не позволяет считать текущее приглашение достоверным.
    pub fn dispute_order(&mut self, order: u32, reason: &'static str) {
        if self.disputed_order.is_none_or(|(old, _)| old < order) {
            self.disputed_order = Some((order, reason));
        }
    }

    /// Уточнение принадлежности акта не снимает независимый спор о порядке.
    pub fn set_review(&mut self, order: u32, reason: Option<&'static str>) {
        self.review_warning = reason.map(|text| (order, text));
    }

    pub fn order_warning(&self) -> Option<&'static str> {
        let current = self.current_order();
        self.disputed_order
            .into_iter()
            .chain(self.review_warning)
            .find_map(|(order, reason)| (current <= Some(order)).then_some(reason))
    }

    pub fn cancelled_after(&self, order: Option<u32>) -> bool {
        self.orders
            .iter()
            .rev()
            .any(|(&n, evidence)| Some(n) > order && evidence.status() == Status::Cancelled)
    }

    pub fn current_order(&self) -> Option<u32> {
        self.orders.keys().next_back().copied()
    }

    pub fn status(&self) -> Status {
        self.orders
            .last_key_value()
            .map_or(Status::Empty, |(_, evidence)| evidence.status())
    }

    /// Для объяснения правки отдельно показываем результат самих источников.
    pub fn automatic_status(&self) -> Status {
        self.orders
            .last_key_value()
            .map_or(Status::Empty, |(_, evidence)| evidence.combined(None))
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

    pub fn review_reason(&self) -> &'static str {
        self.order_warning()
            .or_else(|| {
                let (_, evidence) = self.orders.last_key_value()?;
                evidence.assess(evidence.choices.last()).err()
            })
            .unwrap_or("Сверьте распоряжения по этому заседанию.")
    }

    /// Расхождение уже разрешено текстом акта. Юристу достаточно предупреждения.
    pub fn resolved_by_act(&self) -> bool {
        let Status::Scheduled(current) = self.status() else {
            return false;
        };
        self.selected().is_none()
            && self.current_facts().any(
                |(fact, _, _)| matches!(fact, Fact::Scheduled(slot) if slot.start != current.start),
            )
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
        if !valid_text(&act) || order > MAX_ORDER {
            return Err("Проверьте основание и порядок акта");
        }
        let fact = decision.resolve()?;
        let before = self.status();
        let was_resolved = self.resolved_by_act();
        let disputed = self.order_warning().is_some();
        let current = self.current_order();
        if current.is_none() {
            self.sequence = order;
        } else if current < Some(order) {
            self.sequence = order.max(self.sequence.saturating_add(1));
        }
        self.orders
            .entry(order)
            .or_default()
            .facts
            .entry(fact)
            .or_default()
            .insert((act, source));
        let after = self.status();
        // Текст акта может уточнить время уже выданного файла. Если он пришёл
        // первым, расхождение с КАД всё равно требует одного предупреждения.
        if current == Some(order)
            && let (Status::Scheduled(old), Status::Scheduled(new)) = (&before, &after)
        {
            if old.start != new.start {
                self.sequence = self.sequence.saturating_add(1);
            } else if was_resolved || !self.resolved_by_act() {
                return Ok(None);
            }
            return Ok(Some(Change { before, after }));
        }
        if current == Some(order) && before == Status::Review && self.resolved_by_act() {
            self.sequence = self.sequence.saturating_add(1);
        }
        let cleared = disputed && self.order_warning().is_none();
        Ok((before != after || cleared).then_some(Change { before, after }))
    }
}

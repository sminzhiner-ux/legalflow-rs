//! Сопоставление подготовленных записей в пределах одного заседания.
mod checks;
pub mod pdf;
pub use checks::{Check, Progress};

use chrono::{DateTime, NaiveDate, NaiveDateTime, Utc};
use legalflow_hearings::{
    Change, Decision, Edit, Hearing, Identity, MAX_ORDER, Report, Source, Status,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(untagged)]
pub enum Entry {
    Sourced(Record),
    Edit(Edit),
    Review(Review),
    // В старом формате уже заданы факт и его место в истории.
    Legacy(Report),
}

impl Entry {
    pub fn source(&self) -> Option<Source> {
        match self {
            Self::Sourced(record) => Some(record.source),
            Self::Legacy(report) => Some(report.source),
            Self::Edit(_) | Self::Review(_) => None,
        }
    }
}

/// Сомнение в прежнем приглашении не устанавливает дату, отмену или
/// порядковый номер нового акта. Оно относится к уже известному основанию.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Review {
    pub source: Source,
    pub reference: String,
    pub received_at: DateTime<Utc>,
    pub act_date: NaiveDate,
    pub through_order: u32,
    pub reason: Reason,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_by: Option<String>,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    Transfers,
    Unlinked,
    Act,
}

impl Reason {
    pub fn message(self) -> &'static str {
        match self {
            Self::Transfers => "указаны разные переносы с одной даты",
            Self::Unlinked => "требуется проверить, к какому заседанию относится определение",
            Self::Act => "различаются реквизиты одного судебного акта",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Record {
    pub source: Source,
    pub record_id: String,
    pub received_at: DateTime<Utc>,
    pub act: String,
    pub act_date: NaiveDate,
    pub act_id: Option<String>,
    pub order: Option<u32>,
    pub decision: Option<Decision>,
}

pub struct History {
    hearing: Hearing,
    reviews: BTreeMap<(Source, String), (NaiveDate, Reason)>,
    legacy: BTreeMap<String, u32>,
    records: Vec<(Record, Link)>,
}

#[derive(Clone, Copy)]
pub enum Link {
    Confirmed { warning: Option<&'static str> },
    Unconfirmed(&'static str),
}

struct Matched {
    report: Report,
    warning: Option<&'static str>,
}

fn valid(value: &str) -> bool {
    !value.is_empty() && value.trim() == value && !value.chars().any(char::is_control)
}

impl History {
    pub fn new(id: Identity) -> Result<Self, &'static str> {
        Ok(Self {
            hearing: Hearing::new(id)?,
            reviews: BTreeMap::new(),
            legacy: BTreeMap::new(),
            records: Vec::new(),
        })
    }

    pub fn hearing(&self) -> &Hearing {
        &self.hearing
    }

    /// Письмо о следующем переносе может ссылаться на уточнённое время,
    /// которого нет в исходных строках КАД и почты.
    pub fn confirms_time(&self, act: &str, order: u32, local: NaiveDateTime, zone: &str) -> bool {
        self.hearing.current_order() == Some(order)
            && self.hearing.order_warning().is_none()
            && self
                .confirmed()
                .any(|r| r.order == Some(order) && r.act_id.as_deref() == Some(act))
            && matches!(self.hearing.status(), Status::Scheduled(s) if s.matches_local(local, zone))
    }

    pub fn records(&self) -> impl Iterator<Item = (&Record, Link)> {
        self.records.iter().map(|(record, link)| (record, *link))
    }

    fn confirmed(&self) -> impl Iterator<Item = &Record> {
        self.records().filter_map(|(record, link)| match link {
            Link::Confirmed { .. } => Some(record),
            Link::Unconfirmed(_) => None,
        })
    }

    pub fn needs_review(&self, review: &Review) -> bool {
        if review.resolved_by.is_some() {
            return self.reviews.get(&(review.source, review.reference.clone()))
                == Some(&(review.act_date, review.reason));
        }
        let Some(current) = self.hearing.current_order() else {
            return false;
        };
        current <= review.through_order
            || self.confirmed().any(|r| {
                r.order == Some(current)
                    && r.act_date <= review.act_date
                    && matches!(r.decision, Some(Decision::Scheduled { .. }))
            })
    }

    fn sync_reviews(&mut self, order: u32) {
        let reason = self
            .reviews
            .values()
            .max_by_key(|(date, _)| *date)
            .map(|(_, reason)| reason.message());
        self.hearing.set_review(order, reason);
    }

    pub fn apply(&mut self, entry: Entry) -> Result<Option<Change>, &'static str> {
        let record = match entry {
            Entry::Review(review) => {
                if !valid(&review.reference)
                    || review.through_order > MAX_ORDER
                    || review.resolved_by.as_deref().is_some_and(|id| !valid(id))
                {
                    return Err("Проверьте основание сверки");
                }
                if self.needs_review(&review) {
                    let order = self.hearing.current_order().unwrap_or(review.through_order);
                    let key = (review.source, review.reference);
                    if review.resolved_by.is_some() {
                        self.reviews.remove(&key);
                    } else {
                        self.reviews.insert(key, (review.act_date, review.reason));
                    }
                    self.sync_reviews(order);
                }
                return Ok(None);
            }
            Entry::Edit(edit) => {
                let order = self
                    .confirmed()
                    .find(|r| r.act_id.as_ref() == Some(&edit.act_id))
                    .and_then(|r| r.order)
                    .ok_or("Укажите подтверждённый акт для сверки")?;
                return self.hearing.revise(order, edit);
            }
            Entry::Legacy(report) => return self.apply_legacy(report),
            Entry::Sourced(record) => record,
        };
        if !valid(&record.record_id) || !valid(&record.act) {
            return Err("Проверьте идентификатор записи и название акта");
        }
        if self.records().any(|(old, _)| old == &record) {
            return Ok(None);
        }
        let (change, link) = match self.identify(&record) {
            Ok(Matched { report, warning }) => {
                // Пришедшая позднее копия более раннего назначения не
                // объясняет противоречие или возможную последующую отмену.
                if self.hearing.current_order() < Some(report.order) {
                    self.reviews.retain(|_, (day, _)| {
                        record.act_date <= *day
                            && !matches!(report.decision, Decision::Cancelled {})
                    });
                    if !self.reviews.is_empty() {
                        self.sync_reviews(report.order);
                    }
                }
                (self.hearing.apply(report)?, Link::Confirmed { warning })
            }
            Err(why) => {
                if let Some(order) = record.order.filter(|&n| n <= MAX_ORDER)
                    && record.act_id.as_deref().is_some_and(valid)
                    && record.decision.is_some()
                {
                    // Спор затрагивает обе позиции одного акта, в том числе
                    // когда первым поступил вариант с большим номером.
                    let limit = self
                        .confirmed()
                        .filter(|old| old.act_id == record.act_id)
                        .filter_map(|old| old.order)
                        .fold(order, u32::max);
                    self.hearing.dispute_order(limit, why);
                }
                (None, Link::Unconfirmed(why))
            }
        };
        self.records.push((record, link));
        Ok(change)
    }

    fn identify(&self, record: &Record) -> Result<Matched, &'static str> {
        let Some(id) = record.act_id.as_deref().filter(|s| valid(s)) else {
            return Err("не установлено, к какому акту относится запись");
        };
        let Some(order) = record.order.filter(|&n| n <= MAX_ORDER) else {
            return Err("не установлен порядок актов");
        };
        if self.legacy.values().any(|&old| old == order) {
            return Err("нет подтверждения связи с записью старого формата");
        }
        // Предупреждение о реквизитах не должно скрывать расхождение
        // времени по уже установленному акту.
        let mut warning = None;
        if let Some((old, _)) = self
            .records()
            .find(|(old, _)| old.source == record.source && old.record_id == record.record_id)
        {
            if old.act_id != record.act_id || old.order != record.order {
                return Err("изменилась привязка записи источника к акту");
            }
            warning = Some("изменилось содержимое записи источника");
        }
        for old in self.confirmed() {
            let same_act = old.act_id.as_deref() == Some(id);
            if same_act != (old.order == Some(order)) {
                return Err("идентификатор акта и его порядок противоречат истории");
            }
            if same_act && old.act_date != record.act_date {
                warning = Some("различаются даты одного акта");
            }
        }
        let report = Report {
            order,
            act: record.act.clone(),
            source: record.source,
            decision: record.decision.clone().ok_or("нет сведений о заседании")?,
        };
        Ok(Matched { report, warning })
    }

    fn apply_legacy(&mut self, report: Report) -> Result<Option<Change>, &'static str> {
        if report.source == Source::ActText {
            return Err("Для текста определения нужен подтверждённый ключ акта");
        }
        let order = report.order;
        if self.confirmed().any(|old| old.order == Some(order)) {
            return Err("Нельзя подтвердить связь по старому формату");
        }
        // Сохраняем ограничение и проверку целостности старых учебных файлов.
        if self.legacy.get(&report.act).is_some_and(|&n| n != order) {
            return Err("Один акт получил разные номера порядка");
        }
        let title = report.act.clone();
        let change = self.hearing.apply(report)?;
        self.legacy.insert(title, order);
        Ok(change)
    }
}

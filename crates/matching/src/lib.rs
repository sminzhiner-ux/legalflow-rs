//! Сопоставление подготовленных записей в пределах одного заседания.
use chrono::{DateTime, NaiveDate, Utc};
use legalflow_hearings::{Change, Decision, Hearing, Identity, Report, Source};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(untagged)]
pub enum Entry {
    Sourced(Record),
    // В старом формате уже заданы факт и его место в истории.
    Legacy(Report),
}

impl Entry {
    pub fn source(&self) -> Source {
        match self {
            Self::Sourced(record) => record.source,
            Self::Legacy(report) => report.source,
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
    legacy: BTreeMap<String, u32>,
    records: Vec<(Record, Option<&'static str>)>,
}

fn valid(value: &str) -> bool {
    !value.is_empty() && value.trim() == value && !value.chars().any(char::is_control)
}

impl History {
    pub fn new(id: Identity) -> Result<Self, &'static str> {
        Ok(Self {
            hearing: Hearing::new(id)?,
            legacy: BTreeMap::new(),
            records: Vec::new(),
        })
    }

    pub fn hearing(&self) -> &Hearing {
        &self.hearing
    }

    pub fn records(&self) -> impl Iterator<Item = (&Record, Option<&'static str>)> {
        self.records.iter().map(|(record, why)| (record, *why))
    }

    pub fn apply(&mut self, entry: Entry) -> Result<Option<Change>, &'static str> {
        let record = match entry {
            Entry::Legacy(report) => return self.apply_legacy(report),
            Entry::Sourced(record) => record,
        };
        if !valid(&record.record_id) || !valid(&record.act) {
            return Err("Проверьте идентификатор записи и название акта");
        }
        if self.records().any(|(old, _)| old == &record) {
            return Ok(None);
        }
        let (change, reason) = match self.identify(&record) {
            Ok(report) => (self.hearing.apply(report)?, None),
            Err(why) => (None, Some(why)),
        };
        self.records.push((record, reason));
        Ok(change)
    }

    fn identify(&self, record: &Record) -> Result<Report, &'static str> {
        if self
            .records()
            .any(|(old, _)| old.source == record.source && old.record_id == record.record_id)
        {
            return Err("изменилось содержимое записи источника");
        }
        let Some(id) = record.act_id.as_deref().filter(|s| valid(s)) else {
            return Err("не установлено, к какому акту относится запись");
        };
        let Some(order) = record.order.filter(|&n| n <= i32::MAX as u32) else {
            return Err("не установлен порядок актов");
        };
        if self.legacy.values().any(|&old| old == order) {
            return Err("нет подтверждения связи с записью старого формата");
        }
        for (old, reason) in self.records() {
            if reason.is_some() {
                continue;
            }
            let same_act = old.act_id.as_deref() == Some(id);
            if same_act != (old.order == Some(order)) {
                return Err("идентификатор акта и его порядок противоречат истории");
            }
            if same_act && old.act_date != record.act_date {
                return Err("различаются даты одного акта");
            }
        }
        Ok(Report {
            order,
            act: record.act.clone(),
            source: record.source,
            decision: record.decision.clone().ok_or("нет сведений о заседании")?,
        })
    }

    fn apply_legacy(&mut self, report: Report) -> Result<Option<Change>, &'static str> {
        let order = report.order;
        if self
            .records()
            .any(|(old, reason)| reason.is_none() && old.order == Some(order))
        {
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

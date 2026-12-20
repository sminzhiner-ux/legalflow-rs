//! Реквизиты, прочитанные из текста документа, без готового времени из карточки.
use super::{History, Link, Record};
use chrono::{DateTime, NaiveDate, NaiveTime, Utc};
use legalflow_hearings::{Decision, Identity, Source, act_zone};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Text {
    #[serde(default)]
    pub numbers: Vec<String>,
    #[serde(default)]
    pub separate: bool,
    #[serde(default)]
    pub findings: Vec<Finding>,
    pub warning: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Set,
    Move,
    Break,
    Cancel,
    Conflict,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Finding {
    pub kind: Kind,
    pub page: u32,
    pub quote: String,
    pub day: Option<NaiveDate>,
    pub at: Option<NaiveTime>,
    pub previous: Option<NaiveDate>,
    pub zone: Option<String>,
    pub room: Option<String>,
    pub reason: Option<String>,
    pub continuation: Option<String>,
    pub prefix: Option<String>,
    pub note: Option<(u32, String)>,
    #[serde(default)]
    pub video: bool,
}

pub struct Document<'a> {
    pub case_key: &'a str,
    pub section: Option<&'a str>,
    pub stage: &'a str,
    pub event: &'a str,
    pub digest: &'a str,
    pub received_at: DateTime<Utc>,
}

pub struct Row<'a> {
    pub date: NaiveDate,
    pub section: Option<(&'a str, &'a str, &'a str)>,
    pub session: Option<(&'a str, u32)>,
    pub disputed: bool,
}

pub struct Matched<'a> {
    pub id: &'a Identity,
    pub record: Record,
    pub warning: Option<String>,
}

const ACT: &str = "Сверьте акт, производство и связь с заседанием.";
const CASE: &str = "Сверьте номер дела и предмет спора на первой странице оригинала.";
const UNLINKED: &str = "Не установлена связь с заседанием и порядком актов.";
const CONDITIONAL: &str = "Распоряжение зависит от условия";

fn number(s: &str) -> String {
    s.to_lowercase().replace('a', "а")
}

// Отдельная проверка сохранённого источника и подтверждённых позиций журнала.
// Номер дела и совпадение даты сами по себе не выбирают заседание.
impl Document<'_> {
    fn basis<'a>(
        &self,
        rows: &[Row<'_>],
        histories: &'a [History],
    ) -> Result<(&'a History, &'a Record), &'static str> {
        let mut found: Option<(&History, &Record)> = None;
        for history in histories {
            for (record, link) in history.records() {
                if record.act_id.as_deref() != Some(self.event)
                    || !matches!(record.source, Source::Kad | Source::Mail)
                {
                    continue;
                }
                if !matches!(link, Link::Confirmed { .. })
                    || found.is_some_and(|(prior, old)| {
                        prior.hearing().identity().key() != history.hearing().identity().key()
                            || old.act_date != record.act_date
                            || old.order != record.order
                    })
                {
                    return Err(ACT);
                }
                found = Some((history, record));
            }
        }
        let (history, record) = found.ok_or(UNLINKED)?;
        let id = history.hearing().identity();
        let order = record.order.ok_or(UNLINKED)?;
        let expected = format!("{}.{}.{}", id.case_id, id.proceeding_id, id.court_id);
        if self.case_key != expected || rows.is_empty() {
            return Err(ACT);
        }
        for row in rows {
            if row.date != record.act_date || row.disputed {
                return Err(ACT);
            }
            if let Some((session, position)) = row.session
                && (session != id.hearing_id || position != order)
            {
                return Err(ACT);
            }
            match (self.section, row.section) {
                (None, None) if !self.event.contains(':') => {}
                (Some(selected), Some((section, court, stage)))
                    if selected == section
                        && court == id.court
                        && stage == self.stage
                        && self.event.split_once(':').map(|(key, _)| key) == Some(section)
                        && id.hearing_id.starts_with(&format!("{section}_")) => {}
                _ => return Err(ACT),
            }
        }
        Ok((history, record))
    }

    pub fn reconcile<'a>(
        &self,
        text: &Text,
        rows: &[Row<'_>],
        histories: &'a [History],
    ) -> Result<Matched<'a>, &'static str> {
        if text.warning.is_some() {
            return Err("Откройте оригинал и проверьте текст определения.");
        }
        let (history, basis) = self.basis(rows, histories)?;
        let id = history.hearing().identity();
        if text.separate
            || text.numbers.len() != 1
            || number(&text.numbers[0]) != number(&id.number)
        {
            return Err(CASE);
        }
        let mut direct = text.findings.iter().filter(|f| !f.conditional());
        let first = direct.next().or_else(|| text.findings.first());
        let Some(finding) = first else {
            return Err("В тексте не найдено распоряжение о заседании. Проверьте оригинал.");
        };
        let result = if direct.next().is_some() {
            Err("В одном акте несколько указаний. Сверьте каждое заседание.")
        } else {
            finding.decision(history, basis)
        };
        let mut act = format!(
            "PDF от {} · стр. {}",
            basis.act_date.format("%d.%m.%Y"),
            finding.page
        );
        let (decision, warning) = match result {
            Ok(decision) if finding.video && finding.room.is_some() => (
                decision,
                Some("Сверьте зал суда и место участия по видеосвязи."),
            ),
            Ok(decision) => (decision, None),
            Err(reason) => (Decision::Unclear {}, Some(reason)),
        };
        if let Some(reason) = warning {
            act.push_str(" · ");
            act.push_str(reason);
        }
        Ok(Matched {
            id,
            record: Record {
                source: Source::ActText,
                record_id: format!("pdf:{}:{}", self.event, self.digest),
                received_at: self.received_at,
                act,
                act_date: basis.act_date,
                act_id: basis.act_id.clone(),
                order: basis.order,
                decision: Some(decision),
            },
            warning: warning.map(str::to_owned),
        })
    }
}

impl Finding {
    pub fn conditional(&self) -> bool {
        self.reason.as_deref() == Some(CONDITIONAL)
    }

    fn decision(&self, history: &History, basis: &Record) -> Result<Decision, &str> {
        if let Some(why) = self.reason.as_deref() {
            return Err(why);
        }
        let day = self.day.ok_or("Не установлена дата заседания.")?;
        let prior = history
            .confirmed()
            .filter(|r| r.order < basis.order)
            .filter_map(|r| r.order)
            .max();
        let target = if self.kind == Kind::Cancel {
            Some(day)
        } else {
            self.previous
        };
        if let Some(previous) = target
            && history
                .confirmed()
                .filter(|r| r.order == prior)
                .any(|r| match &r.decision {
                    Some(Decision::Scheduled { local, .. }) => local.date() != previous,
                    _ => true,
                })
        {
            return Err("Сверьте прежнюю дату заседания и последовательность актов.");
        }
        if self.kind == Kind::Cancel {
            return Ok(Decision::Cancelled {});
        }
        if self.kind == Kind::Conflict || day < basis.act_date {
            return Err("Сверьте вид распоряжения и дату акта.");
        }
        let local = day.and_time(self.at.ok_or("Не установлено время до минуты.")?);
        let mut court = None;
        for r in history.confirmed().filter(|r| r.order == basis.order) {
            if matches!(r.source, Source::Kad | Source::Mail)
                && let Some(Decision::Scheduled { zone, .. }) = &r.decision
                && court.replace(zone.as_str()).is_some_and(|z| z != zone)
            {
                return Err("Сведения о часовом поясе суда расходятся.");
            }
        }
        let zone = act_zone(local, self.zone.as_deref(), court)
            .ok_or("Не установлен однозначный часовой пояс суда.")?;
        let room = self
            .room
            .as_ref()
            .filter(|_| !self.video)
            .map(|s| format!("зал {s}"));
        Ok(Decision::Scheduled { local, zone, room })
    }
}

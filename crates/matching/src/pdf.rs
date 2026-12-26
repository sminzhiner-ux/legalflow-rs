//! Реквизиты, прочитанные из текста документа, без готового времени из карточки.
use super::{History, Link, Reason, Record, Review};
use chrono::{DateTime, NaiveDate, NaiveTime, Utc};
use legalflow_hearings::{Decision, Identity, Source, Status, act_zone};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Text {
    #[serde(default)]
    pub numbers: Vec<String>,
    #[serde(default)]
    pub separate: bool,
    #[serde(default)]
    pub findings: Vec<Finding>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub instructions: Vec<Instruction>,
    pub warning: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Instruction {
    pub page: u32,
    pub quote: String,
    pub role: String,
    pub action: String,
    pub day: Option<NaiveDate>,
    pub condition: Option<String>,
    pub prerequisite: Option<(String, String)>,
    pub provides: Option<(String, Option<String>)>,
    pub reason: Option<String>,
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
    #[serde(default)]
    pub conditional: bool,
}

pub struct Document<'a> {
    pub case_key: &'a str,
    pub section: Option<&'a str>,
    pub stage: &'a str,
    pub event: &'a str,
    pub digest: &'a str,
    pub events: &'a BTreeSet<String>,
    pub received_at: DateTime<Utc>,
}

pub struct Row<'a> {
    pub date: NaiveDate,
    pub section: Option<(&'a str, &'a str, &'a str)>,
    pub session: Option<(&'a str, u32)>,
    pub disputed: bool,
}

pub struct Matched<'a> {
    id: &'a Identity,
    record: Record,
    pub warning: Option<String>,
}

impl Matched<'_> {
    pub fn id(&self) -> &Identity {
        self.id
    }

    pub fn record(&self) -> &Record {
        &self.record
    }
}

const ACT: &str = "Сверьте акт, производство и связь с заседанием.";
const CASE: &str = "Сверьте номер дела и предмет спора на первой странице оригинала.";
const UNLINKED: &str = "Не установлена связь с заседанием и порядком актов.";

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
        for row in rows {
            if row.date != record.act_date
                || !self.belongs(row, id)
                || row
                    .session
                    .is_some_and(|s| s != (id.hearing_id.as_str(), order))
            {
                return Err(ACT);
            }
        }
        Ok((history, record))
    }

    fn belongs(&self, row: &Row<'_>, id: &Identity) -> bool {
        if self.case_key != id.case_key() || row.disputed {
            return false;
        }
        self.in_proceeding(row, &id.court)
            && self
                .section
                .is_none_or(|s| id.hearing_id.starts_with(&format!("{s}_")))
    }

    fn in_proceeding(&self, row: &Row<'_>, expected: &str) -> bool {
        match (self.section, row.section) {
            (None, None) => !self.event.contains(':'),
            (Some(selected), Some((section, court, stage))) => {
                selected == section
                    && court == expected
                    && stage == self.stage
                    && self.event.split_once(':').map(|(key, _)| key) == Some(section)
            }
            _ => false,
        }
    }

    /// Поручение может быть в акте без назначения заседания.
    pub fn verify_instruction(
        &self,
        text: &Text,
        rows: &[Row<'_>],
        case_number: &str,
        court: &str,
    ) -> Result<(), &'static str> {
        self.verify(text, rows)?;
        if number(&text.numbers[0]) != number(case_number)
            || rows.iter().any(|r| !self.in_proceeding(r, court))
        {
            return Err(CASE);
        }
        Ok(())
    }

    fn reference(&self) -> String {
        format!("pdf:{}:{}", self.event, self.digest)
    }

    fn verify(&self, text: &Text, rows: &[Row<'_>]) -> Result<(), &'static str> {
        if self.events.len() != 1 || !self.events.contains(self.event) {
            return Err("Один PDF указан у разных актов. Сверьте ссылки на оригинал.");
        }
        if rows.is_empty()
            || rows
                .iter()
                .any(|row| row.date != rows[0].date || row.disputed)
        {
            return Err(ACT);
        }
        if text.warning.is_some() {
            return Err("Откройте оригинал и проверьте текст определения.");
        }
        if text.separate || text.numbers.len() != 1 {
            return Err(CASE);
        }
        Ok(())
    }

    /// Прямое указание на прежнюю дату позволяет предупредить об опасности
    /// пользоваться старым файлом. Порядок актов из даты не выводим.
    pub fn precautions<'a>(
        &self,
        text: &Text,
        rows: &[Row<'_>],
        histories: &'a [History],
    ) -> Vec<(&'a Identity, Review)> {
        if self.verify(text, rows).is_err() || rows.iter().any(|s| s.session.is_some()) {
            return vec![];
        }
        let mut direct = text.findings.iter().filter(|f| !f.conditional);
        let Some(f) = direct.next() else {
            return vec![];
        };
        if direct.next().is_some() || f.reason.is_some() {
            return vec![];
        }
        let Some(day) = (match f.kind {
            Kind::Move | Kind::Break => f.previous,
            Kind::Cancel => f.day,
            _ => None,
        }) else {
            return vec![];
        };
        let date = rows[0].date;
        let candidates = histories.iter().filter_map(|history| {
            let h = history.hearing();
            let id = h.identity();
            let Status::Scheduled(slot) = h.status() else {
                return None;
            };
            if slot.local().date() != day
                || number(&text.numbers[0]) != number(&id.number)
                || rows.iter().any(|r| !self.belongs(r, id))
                || (f.kind == Kind::Cancel && f.at.is_some_and(|at| at != slot.local().time()))
            {
                return None;
            }
            let order = h.current_order()?;
            history
                .confirmed()
                .filter(|r| r.order == Some(order))
                .all(|r| r.act_date <= date && r.act_id.as_deref() != Some(self.event))
                .then_some((id, order))
        });
        // Отмена без часов может относиться к каждому из заседаний этого
        // производства в указанный день. Перенос требует единственной связи.
        let targets: Vec<_> = candidates
            .map(|(id, order)| (id, self.review(date, order, None)))
            .collect();
        if f.kind != Kind::Cancel && targets.len() != 1 {
            return vec![];
        }
        targets
    }

    fn review(&self, date: NaiveDate, order: u32, resolved_by: Option<String>) -> Review {
        Review {
            source: Source::ActText,
            reference: self.reference(),
            received_at: self.received_at,
            act_date: date,
            through_order: order,
            reason: Reason::Unlinked,
            resolved_by,
        }
    }

    pub fn clarification(&self, matched: &Matched<'_>) -> Review {
        self.review(matched.record.act_date, 0, Some(self.event.to_owned()))
    }

    pub fn reconcile<'a>(
        &self,
        text: &Text,
        rows: &[Row<'_>],
        histories: &'a [History],
    ) -> Result<Matched<'a>, &'static str> {
        self.verify(text, rows)?;
        let (history, basis) = self.basis(rows, histories)?;
        let id = history.hearing().identity();
        if number(&text.numbers[0]) != number(&id.number) {
            return Err(CASE);
        }
        let mut direct = text.findings.iter().filter(|f| !f.conditional);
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
                record_id: self.reference(),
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
    fn decision(&self, history: &History, basis: &Record) -> Result<Decision, &str> {
        if self.conditional {
            return Err("Назначение зависит от условия. Проверьте, выполнено ли оно.");
        }
        if let Some(why) = self.reason.as_deref() {
            return Err(why);
        }
        let day = self.day.ok_or("Не установлена дата заседания.")?;
        let target = if self.kind == Kind::Cancel {
            Some(day)
        } else {
            self.previous
        };
        if let Some(previous) = target {
            let order = basis.order.ok_or(UNLINKED)?;
            let Status::Scheduled(slot) = history.hearing().before(order) else {
                return Err("Не установлено прежнее заседание. Сверьте последовательность актов.");
            };
            if slot.local().date() != previous {
                return Err("Сверьте прежнюю дату заседания и последовательность актов.");
            }
            if self.kind == Kind::Cancel {
                if self.at.is_some_and(|time| time != slot.local().time())
                    || act_zone(slot.local(), self.zone.as_deref(), Some(slot.zone())).is_none()
                {
                    return Err("Часы или пояс в отмене расходятся с прежним назначением.");
                }
                return Ok(Decision::Cancelled {});
            }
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

#[test]
fn instructions_need_one_act_in_the_selected_proceeding_even_without_a_hearing() {
    let mut text = Text {
        numbers: vec!["д-011/2030".into()],
        ..Text::default()
    };
    let mut input = Document {
        case_key: "romashka11.first.demo",
        section: Some("first"),
        stage: "Первая инстанция",
        event: "first:a41",
        digest: "study",
        events: &BTreeSet::from(["first:a41".into()]),
        received_at: "2030-01-15T09:10:00Z".parse().unwrap(),
    };
    let rows = [Row {
        date: "2030-01-14".parse().unwrap(),
        section: Some(("first", "Учебный суд Москвы", "Первая инстанция")),
        session: None,
        disputed: false,
    }];
    let check = |input: &Document<'_>, text: &Text| {
        input.verify_instruction(text, &rows, "Д-011/2030", "Учебный суд Москвы")
    };
    assert!(check(&input, &text).is_ok());
    input.section = Some("second");
    assert!(check(&input, &text).is_err());
    input.section = Some("first");
    text.separate = true;
    assert!(check(&input, &text).is_err());
    text.separate = false;
    text.numbers[0] = "д-012/2030".into();
    assert!(check(&input, &text).is_err());
}

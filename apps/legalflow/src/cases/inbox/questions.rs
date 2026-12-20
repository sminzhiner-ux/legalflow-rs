//! Запрос на сверку принадлежит выбранному рассмотрению. Первое известное
//! назначение может появиться уже после письма о возможной отмене.
use super::{Case, Notice, Page, Source};
use crate::cases::history::{Event, Instance};
use chrono::{DateTime, NaiveDate, NaiveDateTime, Utc};
use legalflow_hearings::Decision;
use legalflow_mail::{Change, Hearing};
use legalflow_matching::{Reason, Review};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[derive(Deserialize, Serialize, PartialEq, Eq)]
pub(in crate::cases) struct Question {
    uid: u32,
    received_at: DateTime<Utc>,
    instance: Option<Instance>,
    event: String,
    act_date: NaiveDate,
    previous: Option<(NaiveDateTime, String)>,
    cancellation: bool,
    reason: Reason,
}

fn previous(n: &Notice) -> Option<(NaiveDateTime, String)> {
    let Hearing::Transfer {
        previous,
        change: Change::Scheduled(_, zone, _),
    } = n.hearing.as_ref()?
    else {
        return None;
    };
    Some((*previous, zone.clone()))
}

impl Case {
    pub(super) fn flag(&mut self, page: &Page, n: &Notice, reason: Reason) -> Option<usize> {
        // Назначение без времени само по себе не опровергает часы,
        // которые могут поступить из карточки суда.
        if reason == Reason::Unlinked && !n.cancellation() {
            return None;
        }
        let instance = self.section(page, n).ok()?;
        let basis = previous(n);
        // Два переноса с одной даты остаются спорными и при получении
        // более раннего определения последним.
        let mut act_date = n.date;
        if basis.is_some() {
            for old in self.archive.notices() {
                if previous(old) == basis {
                    act_date = act_date.max(old.date);
                }
            }
        }
        let question = Question {
            uid: n.uid,
            received_at: n.received_at,
            instance,
            event: n.event.clone(),
            act_date,
            previous: basis,
            cancellation: n.cancellation(),
            reason,
        };
        if let Some(index) = self.mail_questions.iter().position(|q| q == &question) {
            return Some(index + 1);
        }
        self.mail_questions.push(question);
        Some(self.mail_questions.len())
    }

    // Квитанцию приёма не переписываем. Уточнение касается заседания,
    // само спорное письмо не становится принятым судебным актом.
    pub(super) fn clarify(&self, rows: &mut [Value], view: &Value) {
        for row in rows
            .iter_mut()
            .filter(|row| row["case_link"].is_string() && row["case_link"] == view["link"])
        {
            let Some(slot) = view["plan"].as_array().and_then(|plan| {
                plan.iter().find(|p| {
                    p["hearing"] == row["hearing"]
                        && p["order"] == row["order"]
                        && p["calendar"] == true
                })
            }) else {
                continue;
            };
            row["warning"] = json!("При приёме письма время требовало сверки.");
            row["clarification"] = json!(format!(
                "Сверка завершена. В плане {}.",
                slot["time"].as_str().unwrap_or_default()
            ));
        }
        for (index, question) in self.mail_questions.iter().enumerate() {
            let confirmed = self
                .kad
                .history()
                .iter()
                .any(|s| s.review.is_none() && question.confirms_cancellation(&s.event));
            if !confirmed {
                continue;
            }
            for row in rows.iter_mut().filter(|r| {
                r["question"] == index + 1
                    && r["uid"] == question.uid
                    && r["choices"][0]["link"] == self.profile.link()
            }) {
                row["clarification"] = json!("КАД уточнил, какое заседание отменено.");
            }
        }
    }

    pub(in crate::cases) fn mail_reviews(&self, reviews: &mut Vec<(String, Review)>) {
        if self.mail_questions.is_empty() {
            return;
        }
        let facts: Vec<_> = self
            .kad
            .history()
            .iter()
            .chain(self.mail.history())
            .filter(|s| s.review.is_none() && s.event.hearing.is_some())
            .map(|s| &s.event)
            .collect();
        // Список только пополняется. Две строки одного письма с одной датой
        // должны иметь разные основания и при восстановлении истории.
        for (index, question) in self.mail_questions.iter().enumerate() {
            let (targets, resolved_by) = question.targets(&facts);
            for (id, order) in targets {
                reviews.push((
                    id,
                    Review {
                        source: Source::Mail,
                        reference: format!("Письмо № {}, основание {}", question.uid, index + 1),
                        received_at: question.received_at,
                        act_date: question.act_date,
                        through_order: order,
                        reason: question.reason,
                        resolved_by: resolved_by.clone(),
                    },
                ));
            }
        }
    }
}

impl Question {
    fn confirms_cancellation(&self, e: &Event) -> bool {
        self.cancellation
            && e.instance == self.instance
            && e.id.rsplit(':').next() == Some(self.event.as_str())
            && e.date == self.act_date
            && e.hearing
                .as_ref()
                .is_some_and(|h| matches!(h.decision, Decision::Cancelled {}))
    }

    fn targets(&self, facts: &[&Event]) -> (BTreeMap<String, u32>, Option<String>) {
        let mut same_act = BTreeMap::new();
        let mut possible = BTreeMap::<String, u32>::new();
        let mut resolved_by = None;
        for e in facts.iter().filter(|e| e.instance == self.instance) {
            let Some(h) = &e.hearing else {
                continue;
            };
            let direct = e.id.rsplit(':').next() == Some(self.event.as_str());
            if self.confirms_cancellation(e) {
                // Уточнение должно дойти и до остальных возможных заседаний.
                resolved_by = Some(e.id.clone());
            }
            let Decision::Scheduled { local, zone, .. } = &h.decision else {
                continue;
            };
            if direct {
                same_act.insert(h.id.clone(), h.order);
            }
            let old_time = self
                .previous
                .as_ref()
                .is_some_and(|(at, tz)| at == local && tz == zone);
            if e.date <= self.act_date && (self.cancellation || old_time) {
                let order = possible.entry(h.id.clone()).or_default();
                *order = (*order).max(h.order);
            }
        }
        let indirect = same_act.is_empty() && (self.cancellation || possible.len() == 1);
        if resolved_by.is_some() || indirect {
            (possible, resolved_by)
        } else {
            (same_act, None)
        }
    }
}

//! Проверяем новые записи сразу по всему производству. Отчёт сохраняем
//! по каждому письму после сверки с единой историей заседаний.
use super::resolve::Problem;
use super::{Case, CaseSession, Notice, Page, Request, Result};
use legalflow_hearings::{Decision, Status};
use legalflow_kad::pdf;
use legalflow_mail::{Hearing, Original};
use legalflow_matching::{History, Reason};
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub(super) struct Item {
    pub letter: usize,
    pub notice: Notice,
    pub disputed: Option<&'static str>,
}

#[derive(Default)]
pub(super) struct Outcome {
    uid: u32,
    pub accepted: Vec<Value>,
    pub warnings: Vec<Value>,
    pub interrupted: bool,
}

impl Outcome {
    pub fn new(uid: u32) -> Self {
        Self {
            uid,
            ..Self::default()
        }
    }

    pub fn save(
        self,
        tx: &CaseSession<'_>,
        results: &mut Vec<Value>,
        review: &mut Vec<Value>,
    ) -> Result<()> {
        let uid = self.uid;
        review.extend_from_slice(&self.warnings);
        if self.interrupted {
            results.push(json!({"uid":uid,"status":"Чтение прервано"}));
            return Ok(());
        }
        let status = if self.warnings.is_empty() {
            "Полностью"
        } else if self.accepted.is_empty() {
            "На сверке"
        } else {
            "Частично"
        };
        results.push(json!({"uid":uid,"status":status,"accepted":self.accepted}));
        let warnings = (!self.warnings.is_empty())
            .then(|| serde_json::to_string(&self.warnings))
            .transpose()?;
        tx.record_mail(uid, warnings.as_deref())
    }
}

pub(super) fn warning(notice: &Notice, reason: &str, choices: Vec<Value>) -> Value {
    let mut row = json!({
        "uid":notice.uid, "warning":reason, "choices":choices, "number":notice.number,
        "court":notice.court, "date":notice.date, "title":notice.title,
        "received_at":notice.received_at
    });
    // До подтверждения ссылки нельзя сохранять даже части её пути.
    if !matches!(notice.original, Original::Link(_)) {
        row["event"] = json!(notice.event);
    }
    if let Some(Hearing::Transfer { previous, change }) = &notice.hearing {
        row["previous"] = json!(previous);
        row["change"] = json!(change);
    }
    row
}

fn conflicts<'a>(
    saved: impl Iterator<Item = &'a Notice>,
    items: &'a [Item],
) -> BTreeMap<String, Reason> {
    let mut acts = BTreeMap::new();
    let mut bases = BTreeMap::new();
    let mut review = BTreeMap::new();
    for n in saved.chain(items.iter().map(|row| &row.notice)) {
        if n.proceeding.is_some() {
            continue;
        }
        let kind = pdf::act_kind(&n.title);
        if let Some(old) = acts.insert(&n.event, (n.date, kind))
            && old != (n.date, kind)
        {
            review.insert(n.event.clone(), Reason::Act);
        }
        if let Some(Hearing::Transfer { previous, change }) = &n.hearing
            && let Some((key, target)) = bases.insert(previous, (&n.event, change))
            && (key != &n.event || target != change)
        {
            review.insert(key.clone(), Reason::Transfers);
            review.insert(n.event.clone(), Reason::Transfers);
        }
    }
    review
}

struct Accepted {
    item: Item,
    session: Option<String>,
    result: &'static str,
}

#[derive(Default)]
pub(super) struct Batch {
    accepted: Vec<Accepted>,
}

impl Batch {
    pub fn report(self, tx: &CaseSession<'_>, case: &Case, outcomes: &mut [Outcome]) -> Result<()> {
        for accepted in self.accepted {
            let outcome = &mut outcomes[accepted.item.letter];
            let n = &accepted.item.notice;
            if n.proceeding.is_none()
                && let Some(key) = accepted.session
            {
                let (history, _) = tx.hearing(&case.profile.identity(&key))?;
                let h = history.hearing();
                if h.order_warning().is_some() || h.status() == Status::Review {
                    let mut row = warning(
                        n,
                        "Сверьте основания и время заседания. Выдача файла приостановлена.",
                        Vec::new(),
                    );
                    row["case_link"] = json!(case.profile.link());
                    row["hearing"] = json!(key);
                    row["order"] = json!(h.current_order());
                    outcome.warnings.push(row);
                    continue;
                }
            }
            outcome.accepted.push(json!({
                "number":n.number, "event":n.event, "result":accepted.result
            }));
        }
        Ok(())
    }
}

impl Case {
    fn linked(&self, page: &Page, n: &Notice) -> bool {
        let Ok(instance) = self.section(page, n) else {
            return false;
        };
        self.evidence(page).any(|e| {
            e.instance == instance
                && e.id.rsplit(':').next() == Some(n.event.as_str())
                && e.date == n.date
                && e.hearing.as_ref().is_some_and(|h| {
                    matches!(
                        (&h.decision, n.cancellation()),
                        (Decision::Scheduled { .. }, false) | (Decision::Cancelled {}, true)
                    )
                })
        })
    }

    fn competing(&self, page: &Page, n: &Notice, histories: &[History]) -> bool {
        let Ok(instance) = self.section(page, n) else {
            return false;
        };
        let Ok(anchor) = self.anchor(page, instance.as_ref(), n, histories) else {
            return false;
        };
        self.evidence(page).any(|e| {
            e.instance == instance
                && e.date <= n.date
                && e.hearing.as_ref().is_some_and(|h| {
                    h.id == anchor.id
                        && h.order > anchor.order
                        && matches!(h.decision, Decision::Scheduled { .. })
                })
        })
    }

    pub(super) fn prepare(
        &mut self,
        tx: &CaseSession<'_>,
        req: &Request,
        page: &mut Page,
        mut items: Vec<Item>,
        outcomes: &mut [Outcome],
    ) -> Result<Batch> {
        let mut batch = Batch::default();
        if items.is_empty() {
            return Ok(batch);
        }
        let mut histories = Vec::new();
        if items
            .iter()
            .any(|i| matches!(i.notice.hearing, Some(Hearing::Transfer { .. })))
        {
            for id in self.hearings(tx)? {
                histories.push(tx.hearing(&id)?.0);
            }
        }
        let disputed = conflicts(self.archive.notices(), &items);
        // Старые строки источника остаются на своих местах. Внутри нового
        // приёма следующий перенос опирается на более раннее определение.
        items.sort_by_key(|i| (i.notice.date, i.notice.unlinked_hearing()));
        for item in items {
            let n = &item.notice;
            let outcome = &mut outcomes[item.letter];
            let mut reason = disputed.get(&n.event).copied();
            if n.unlinked_hearing() && !self.linked(page, n) {
                reason = Some(Reason::Unlinked);
            } else if item.disputed.is_some() && reason.is_none() {
                reason = Some(Reason::Act);
            }
            if let Some(reason) = reason {
                let message = item.disputed.unwrap_or_else(|| reason.message());
                let choices = vec![req.choose(&self.profile)];
                let mut row = warning(n, message, choices);
                if let Some(index) = self.flag(page, n, reason)
                    && n.cancellation()
                {
                    row["question"] = json!(index);
                }
                outcome.warnings.push(row);
                continue;
            }
            let result = self.resolve(page, n, &histories).and_then(|event| {
                let session = event.hearing.as_ref().map(|h| h.id.clone());
                let result = self.add_notice(page, n, event)?;
                Ok((session, result))
            });
            match result {
                Ok((session, result)) => batch.accepted.push(Accepted {
                    item,
                    session,
                    result,
                }),
                Err(problem) => {
                    if n.proceeding.is_none() {
                        match problem {
                            Problem::Timing if self.competing(page, n, &histories) => {
                                let _ = self.flag(page, n, Reason::Transfers);
                            }
                            Problem::Act if self.linked(page, n) => {
                                let _ = self.flag(page, n, Reason::Act);
                            }
                            _ => {}
                        }
                    }
                    let choices = vec![req.choose(&self.profile)];
                    outcome
                        .warnings
                        .push(warning(n, problem.message(), choices));
                }
            }
        }
        Ok(batch)
    }
}

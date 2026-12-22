//! Перед выдачей истории и описи нужен один снимок базы.
use super::{Case, Result};
use crate::notifications::Context;
use chrono::{DateTime, Utc};
use legalflow_hearings::{Identity, Source};
use legalflow_kad::CARD;
use legalflow_matching::History;
use legalflow_storage::{CaseSession, Store};

pub(super) const STALE: &str = "В деле есть более новые сведения. Проверьте время запроса.";
const READING: &str = "Вложение ещё обрабатывается. Время будет уточнено.";

impl Case {
    pub(super) fn early_first_page(&self, at: DateTime<Utc>) -> bool {
        self.kad.success().is_none() && self.mail.attempted() > Some(at)
    }

    pub(super) fn delay(&self, history: &History, at: DateTime<Utc>) -> Option<&'static str> {
        if self.archive.awaiting_text(history) {
            return Some(READING);
        }
        let newer = history
            .records()
            .any(|(r, _)| r.source == Source::ActText && r.received_at > at)
            || history
                .hearing()
                .revisions()
                .iter()
                .any(|r| r.edit.edited_at > at);
        newer.then_some(STALE)
    }
}

fn check(
    payload: Option<String>,
    history: &History,
    now: DateTime<Utc>,
) -> Result<Option<&'static str>> {
    let Some(json) = payload else {
        // У отдельных сценариев replay нет карточки и очереди оригиналов.
        return Ok(None);
    };
    let case: Case = serde_json::from_str(&json)?;
    Ok(case.delay(history, now))
}

pub(crate) fn link(id: &Identity) -> String {
    format!("{CARD}{}", id.case_key())
}

pub(crate) fn snapshot(
    store: &mut Store,
    id: &Identity,
    now: DateTime<Utc>,
) -> std::result::Result<(History, Option<&'static str>), String> {
    let invalid = "Не удалось восстановить заседание.";
    let (history, payload) = store.load_with_case(id, &link(id)).map_err(|_| invalid)?;
    let delay = check(payload, &history, now).map_err(|_| invalid)?;
    Ok((history, delay))
}

pub(crate) fn delayed(tx: &CaseSession<'_>, history: &History, now: DateTime<Utc>) -> Result<bool> {
    let Some(case) = Case::read(tx, &link(history.hearing().identity()))? else {
        return Ok(false);
    };
    Ok(case.as_of(now) > now || case.delay(history, now).is_some())
}

pub(crate) fn context(tx: &CaseSession<'_>, input: &Context) -> Result<Option<Context>> {
    let id = &input.hearing;
    let Some(case) = Case::read(tx, &link(id))? else {
        return Ok(None);
    };
    Ok(Some(case.context(id.clone(), input.as_of, &input.chat)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use legalflow_matching::{Entry, Reason, Review};
    use serde_json::Value;

    #[test]
    fn resolving_another_sessions_cancellation_only_releases_a_missing_file() -> Result<()> {
        let sample: Value =
            serde_json::from_str(include_str!("../../../../examples/automatic.json"))?;
        let id: Identity = serde_json::from_value(sample["hearing"].clone())?;
        let entries: Vec<Entry> = serde_json::from_value(sample["reports"].clone())?;
        let at = "2030-01-15T12:00:00Z".parse()?;
        for issued in [false, true] {
            let tmp = tempfile::tempdir()?;
            let mut store = Store::open(&tmp.path().join("db"))?;
            store.record(&id, 1, &entries[0])?;
            let tx = store.case_session()?;
            if issued {
                let (history, _) = tx.hearing(&id)?;
                let date = history.hearing().calendar_slot(at).unwrap().label();
                let msg = tx.begin_text("demo", None, "owner", &at.to_rfc3339(), "Назначено")?;
                tx.include(msg, &id, "Назначено", Some(&date))?;
                tx.finish()?;
                store
                    .case_session()?
                    .text_reply(msg, legalflow_storage::Outcome::Accepted)?;
                let tx = store.case_session()?;
                let attempt = tx.hearing(&id)?.1[0].id;
                let call = tx.begin_file(attempt, &at.to_rfc3339(), &date)?;
                tx.finish()?;
                store
                    .case_session()?
                    .file_reply(call, legalflow_storage::Outcome::Accepted)?;
            } else {
                tx.retire(&id)?;
                tx.finish()?;
            }
            let tx = store.case_session()?;
            let mut hold = Review {
                source: Source::ActText,
                reference: "pdf:a2:romashka".into(),
                received_at: at,
                act_date: at.date_naive(),
                through_order: 1,
                reason: Reason::Unlinked,
                resolved_by: None,
            };
            Case::apply_review(&tx, &id, hold.clone(), true, at)?;
            assert!(tx.hearing(&id)?.0.hearing().calendar(at).is_none());
            let msg = tx.begin_text("demo", None, "owner", &at.to_rfc3339(), "Сверка")?;
            tx.include(msg, &id, "Сверка", None)?;
            tx.finish()?;
            store
                .case_session()?
                .text_reply(msg, legalflow_storage::Outcome::Accepted)?;
            let tx = store.case_session()?;
            hold.resolved_by = Some("a2".into());
            Case::apply_review(&tx, &id, hold.clone(), true, at)?;
            Case::apply_review(&tx, &id, hold, true, at)?;
            assert!(tx.hearing(&id)?.0.hearing().calendar(at).is_some());
            assert_eq!(tx.pending(&id)?.len(), usize::from(!issued));
            tx.finish()?;
        }
        Ok(())
    }
}

//! До запуска Chromium и перед записью сценарий заново проверяет состояние дела.
use super::{Action, Card, Case, Mode, Page, Receipt, Request, Result, card, valid_link};
use legalflow_hearings::Source;
use legalflow_kad::Failure;
use legalflow_storage::{CaseSession, Store};
use serde::Deserialize;
use serde_json::{Value, json};

pub(super) type Reply = std::result::Result<Vec<Value>, Failure>;

impl Request {
    pub(super) fn lookup(&self, store: &mut Store, query: &str) -> Result<Reply> {
        let dir = self.pages.as_deref().ok_or("Не указана папка страниц")?;
        if valid_link(query) {
            return Ok(legalflow_kad::read_card(dir, query).map(|card| vec![card]));
        }
        let results = match legalflow_kad::search(dir, query) {
            Ok(results) => results,
            Err(error) => return Ok(Err(error)),
        };
        let [row] = results.as_slice() else {
            return Ok(Ok(results));
        };
        let mismatch = Failure::Unavailable("результаты поиска и карточка различаются");
        let Ok(found) = Card::deserialize(row) else {
            return Ok(Err(mismatch));
        };
        let tx = store.case_session()?;
        if tx.paused_since()?.is_some() {
            return Ok(Err(Failure::Confirmation));
        }
        tx.finish()?;
        let card = match legalflow_kad::read_card(dir, &found.profile.link()) {
            Ok(card) => card,
            Err(error) => return Ok(Err(error)),
        };
        if !Card::deserialize(&card).is_ok_and(|c| found.profile.same_case(&c.profile)) {
            return Ok(Err(mismatch));
        }
        Ok(Ok(vec![card]))
    }

    pub(super) fn supplied(&self, query: &str, source: Source) -> Reply {
        let matches: Vec<_> = self
            .cards
            .iter()
            .flatten()
            .filter(|raw| card::matches(raw, query))
            .cloned()
            .collect();
        if source == Source::Kad
            && matches
                .iter()
                .any(|raw| raw["kad"]["confirmation_required"] == true)
        {
            return Err(Failure::Confirmation);
        }
        Ok(matches)
    }

    pub(super) fn confirmation(
        &self,
        tx: CaseSession<'_>,
        saved: Option<Case>,
        received: &mut Vec<Receipt>,
    ) -> Result<Value> {
        if tx.paused_since()?.is_some() || self.pause(&tx, received)? {
            return self.paused_view(tx, saved);
        }
        Ok(json!({"warning": "Доступ уже восстановлен."}))
    }

    // Сохраняем явный выбор по известной ссылке даже при сбое или паузе.
    pub(super) fn selected(
        &self,
        tx: &CaseSession<'_>,
        saved: Option<Case>,
    ) -> Result<Option<Case>> {
        match self.action {
            Action::Monitor => Ok(saved),
            Action::Open if valid_link(&self.query) && self.mode == Some(Mode::Monitor) => {
                Ok(Case::read(tx, &self.query)?.filter(|case| case.mode.is_none()))
            }
            _ => Ok(None),
        }
    }

    pub(super) fn failed(
        &self,
        tx: CaseSession<'_>,
        saved: Option<Case>,
        reason: &str,
    ) -> Result<Value> {
        let selected = matches!(self.action, Action::Monitor | Action::Open);
        let existing = if selected {
            self.selected(&tx, saved)?
        } else {
            saved
        };
        let Some(mut case) = existing else {
            return Ok(json!({"warning": format!("КАД - {reason}.")}));
        };
        if selected {
            case.mode = Some(Mode::Monitor);
        }
        self.record_failure(tx, case, reason)
    }

    pub(super) fn record_failure(
        &self,
        tx: CaseSession<'_>,
        mut case: Case,
        reason: &str,
    ) -> Result<Value> {
        if case.mode == Some(Mode::Monitor) && case.kad.attempted() != Some(self.as_of) {
            case.kad
                .advance(&Page::failure(reason), Source::Kad, self.as_of)?;
            case.save(tx, self, &[])?;
        }
        let mut view = case.view(self.as_of, false);
        if view["warning"].is_null() {
            view["warning"] = json!(format!("КАД - {reason}."));
        }
        Ok(view)
    }

    pub(super) fn preview(&self, card: &Card, mut view: Value) -> Value {
        if self.pages.is_some() {
            match Page::deserialize(&card.kad) {
                Ok(page) if page.complete => {
                    let history: Vec<_> = page
                        .events
                        .iter()
                        .map(|event| json!({"event":event, "received_at":self.as_of}))
                        .collect();
                    view["kad_history"] = json!(history);
                }
                _ => view["warning"] = json!("КАД - история прочитана не полностью."),
            }
        }
        view
    }
}

impl Page {
    pub(super) fn failure(reason: &str) -> Self {
        Self {
            complete: false,
            events: Vec::new(),
            error: Some(reason.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simultaneous_success_cannot_hide_a_challenge_on_monitor() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("cases.db");
        let mut db = Store::open(&path)?;
        let mut other = Store::open(&path)?;
        let example = include_str!("../../../../examples/case.json");
        let mut input: Request = serde_json::from_str(example)?;
        input.mode = Some(Mode::MailOnly);
        let open = input.process(&mut db, &mut vec![], &mut vec![], |_| unreachable!())?;
        input.action = Action::Monitor;
        input.query = open["link"].as_str().unwrap().into();

        let mut delayed: Request = serde_json::from_str(example)?;
        delayed.query = input.query.clone();
        delayed.action = Action::Monitor;
        delayed.pages = Some(tmp.path().into());
        delayed.cards = None;
        let mut messages = Vec::new();
        let result = delayed.process(&mut db, &mut vec![], &mut messages, |_| {
            let mut summary = Vec::new();
            input.process(&mut other, &mut vec![], &mut summary, |_| unreachable!())?;
            assert_eq!(summary.len(), 1);
            Ok(Err(Failure::Confirmation))
        })?;
        assert!(result["paused_since"].is_string());
        assert_eq!(messages.len(), 1);
        let tx = db.case_session()?;
        assert_eq!(tx.pauses()?.len(), 1);
        assert_eq!(Case::read(&tx, &input.query)?.unwrap().kad.len(), 40);
        Ok(())
    }
}

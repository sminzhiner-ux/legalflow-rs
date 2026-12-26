//! До запуска Chromium и перед записью сценарий заново проверяет состояние дела.
use super::{Action, Card, Case, Mode, Page, Request, Result, card, valid_link};
use legalflow_hearings::Source;
use legalflow_kad::{Failure, Restriction};
use legalflow_storage::{CaseSession, Store};
use serde::Deserialize;
use serde_json::{Value, json};

pub(super) type Reply = std::result::Result<Vec<Value>, Failure>;

impl Request {
    pub(super) fn isolated_pages(&self) -> Option<&std::path::Path> {
        let Some(super::Pages::Local(path)) = &self.pages else {
            return None;
        };
        std::env::var_os("LEGALFLOW_KAD_SOCKET").map(|_| path.as_path())
    }

    // Привязка бота относится к проверенному производству. Сверяем весь
    // профиль и при первом показе сторон, и после нажатия прежней кнопки.
    fn checked_card(&self, query: &str, raw: Value) -> Reply {
        if self.chat.network {
            let error = Failure::Unavailable("сверьте разрешённую карточку КАД");
            let mut profiles = self
                .cards
                .iter()
                .flatten()
                .filter(|card| card::matches(card, query));
            let expected = Card::deserialize(profiles.next().ok_or(error.clone())?)
                .map_err(|_| error.clone())?
                .profile;
            let actual = Card::deserialize(&raw).map_err(|_| error.clone())?.profile;
            if profiles.next().is_some()
                || expected.validate().is_err()
                || !expected.same_case(&actual)
                || expected.stage != actual.stage
                || expected.title != actual.title
                || expected.court_link() != actual.court_link()
            {
                return Err(error);
            }
        }
        Ok(vec![raw])
    }

    pub(super) fn lookup(&self, store: &mut Store, query: &str) -> Result<Reply> {
        let dir = match &self.pages {
            Some(super::Pages::Live) => return Ok(legalflow_kad::live::read(query, &self.home)),
            Some(super::Pages::Local(dir)) => dir,
            None => return Err("Не указан источник КАД".into()),
        };
        if (self.chat.network || self.intake_only)
            && (!dir.is_absolute() || self.isolated_pages().is_none())
        {
            return Ok(Err(Failure::Unavailable("проверьте отдельный браузер")));
        }
        if valid_link(query) || legalflow_kad::public_id(query).is_some() {
            let result = legalflow_kad::read_card(dir, query);
            return Ok(result.and_then(|raw| self.checked_card(query, raw)));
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
        if let Some(start) = tx.paused_since()?
            && self.restore.map(super::schedule::stamp) != Some(start)
        {
            return Ok(Err(Failure::Confirmation(Restriction::challenge(
                "карточка",
            ))));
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
            return Err(Failure::Confirmation(Restriction::challenge("карточка")));
        }
        if source == Source::Kad
            && let [row] = matches.as_slice()
            && let Some(seconds) = row["kad"]["retry_after_503"].as_i64()
            && seconds > 0
        {
            return Err(Failure::Confirmation(Restriction {
                stage: "карточка",
                reason: "КАД временно недоступен",
                temporary: true,
                retry_seconds: Some(seconds),
                profile: None,
            }));
        }
        Ok(matches)
    }

    pub(super) fn confirmation(
        &self,
        tx: CaseSession<'_>,
        saved: Option<Case>,
        block: &Restriction,
    ) -> Result<Value> {
        let checked = block.profile.as_deref();
        let key = checked
            .and_then(|raw| Card::deserialize(raw).ok())
            .map(|c| c.profile.link());
        let query = key.as_deref().unwrap_or(&self.query);
        if tx.paused_since()?.is_some() || self.pause(&tx, query, None, block)? {
            if self.action == Action::Open
                && self.mode == Some(Mode::Monitor)
                && let Some(client) = &self.client
                && let Some(raw) = checked
                && let Ok(card) = Card::deserialize(raw)
                && card.profile.validate().is_ok()
                && card.profile.parties.iter().any(|p| p.id == *client)
                && Case::read(&tx, &card.profile.link())?.is_none()
            {
                let mut case = Case::initial(&card.profile, client.clone(), self.mode);
                case.kad.start(self.as_of);
                let mut view = case.view(&tx, self.as_of, true)?;
                view["paused_since"] = json!(tx.paused_since()?);
                case.put(&tx)?;
                view["warning"] = json!(super::recovery::warning(&tx, self.as_of)?);
                tx.finish()?;
                return Ok(view);
            }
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
            if self.action == Action::Open
                && valid_link(&self.query)
                && let Some(case) = Case::read(&tx, &self.query)?
            {
                let view = case.view(&tx, self.as_of, false)?;
                return Ok(self.preview_error(view, Some(&case), reason));
            }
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
            case.put(&tx)?;
        }
        let mut view = case.view(&tx, self.as_of, false)?;
        tx.finish()?;
        if view["warning"].is_null() {
            view["warning"] = json!(format!("КАД - {reason}."));
        }
        Ok(view)
    }

    pub(super) fn preview_error(
        &self,
        mut view: Value,
        case: Option<&Case>,
        reason: &str,
    ) -> Value {
        if let Some(saved) = case
            && saved.mode == Some(Mode::Monitor)
        {
            view["gap"] = saved.gap(self.as_of);
        }
        let mut warning = format!("КАД - {reason}. История не обновлена.");
        if let Some(mail) = case.and_then(|saved| saved.mail.warning()) {
            warning.push('\n');
            warning.push_str(mail);
        }
        view["warning"] = json!(warning);
        view
    }

    // Сверяем прежние записи так же, как при обходе. Меняем только
    // снимок для показа, чтобы плановая проверка позже сообщила о переносе.
    pub(super) fn preview(&self, card: &Card, mut known: Option<Case>, mut view: Value) -> Value {
        if self.pages.is_none() {
            return view;
        }
        let Ok(page) = Page::deserialize(&card.kad) else {
            return self.preview_error(view, known.as_ref(), "история не распознана");
        };
        if !page.complete {
            let reason = page.error.as_deref().unwrap_or("история неполна");
            return self.preview_error(view, known.as_ref(), reason);
        }
        let mut empty = super::Stream::default();
        let history = match &mut known {
            Some(case) => &mut case.kad,
            None => &mut empty,
        };
        let live = matches!(self.pages, Some(super::Pages::Live));
        if history.append(&page, self.as_of, live).is_err() {
            return self.preview_error(view, known.as_ref(), "требуется сверка истории");
        }
        view["kad_count"] = json!(history.len());
        view["kad_history"] = json!(history.history());
        if let Some(case) = &mut known {
            case.profile = card.profile.clone();
            view["card"] = json!(case.heading());
        }
        view["preview"] = json!(true);
        view
    }
}

impl Page {
    pub(super) fn failure(reason: &str) -> Self {
        Self {
            complete: false,
            sections: Vec::new(),
            current: None,
            inbox: false,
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
        delayed.pages = Some(super::super::Pages::Local(tmp.path().into()));
        delayed.cards = None;
        let mut messages = Vec::new();
        let result = delayed.process(&mut db, &mut vec![], &mut messages, |_| {
            let mut summary = Vec::new();
            input.process(&mut other, &mut vec![], &mut summary, |_| unreachable!())?;
            assert_eq!(summary.len(), 1);
            Ok(Err(Failure::Confirmation(Restriction::challenge(
                "карточка",
            ))))
        })?;
        assert!(result["paused_since"].is_string());
        assert_eq!(messages.len(), 1);
        let tx = db.case_session()?;
        assert_eq!(tx.pauses()?.len(), 1);
        assert_eq!(Case::read(&tx, &input.query)?.unwrap().kad.len(), 40);
        Ok(())
    }
}

#[cfg(test)]
mod control_tests {
    use super::*;
    use crate::cases::Pages;

    #[test]
    fn stop_during_first_read_wins_over_the_old_monitor_request() -> Result<()> {
        stopped(None)?;
        stopped(Some(Mode::MailOnly))
    }

    fn stopped(mode: Option<Mode>) -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("cases.db");
        let mut db = Store::open(&path)?;
        let mut other = Store::open(&path)?;
        let raw = include_str!("../../../../examples/case.json");
        let mut input: Request = serde_json::from_str(raw)?;
        input.mode = mode;
        let view = input.process(&mut db, &mut vec![], &mut vec![], |_| unreachable!())?;
        input.action = Action::Monitor;
        input.query = view["link"].as_str().unwrap().into();
        let mut stop: Request = serde_json::from_str(raw)?;
        stop.query = input.query.clone();
        stop.action = Action::Stop;
        input.pages = Some(Pages::Local(tmp.path().into()));
        let mut messages = Vec::new();
        let result = input.process(&mut db, &mut vec![], &mut messages, |_| {
            stop.process(&mut other, &mut vec![], &mut vec![], |_| unreachable!())?;
            Ok(input.supplied(&input.query, Source::Kad))
        })?;
        assert_eq!(result["mode"], "mail_only");
        assert!(messages.is_empty());
        Ok(())
    }
}

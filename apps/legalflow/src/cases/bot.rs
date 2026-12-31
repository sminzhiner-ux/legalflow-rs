//! Один исполнитель команд на установку. До подтверждения позиции храним
//! действие, до обращения в сеть - неопределённый исход. Тексты чата не нужны.
mod checks;
mod copies;
mod correction;
mod deadlines;
use super::{Action, Card, Case, Mode, Request, Result};
use crate::notifications::{Part, Sender, authorized, result};
use crate::telegram::api::Api;
use chrono::{DateTime, Utc};
use legalflow_hearings::{Identity, Status};
use legalflow_storage::{CaseSession, Outcome, Store};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;
use std::time::{Duration, SystemTime};

#[derive(Clone, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Policy {
    owner: i64,
    private_chat: i64,
    since: i64,
    cases: BTreeMap<String, Grant>,
}

#[derive(Clone, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Grant {
    since: i64,
    subscribed: bool,
}

impl Policy {
    fn read(path: &Path) -> Result<Self> {
        let data: Self = serde_json::from_slice(&std::fs::read(path)?)?;
        if data.owner <= 0 || data.since <= 0 || data.cases.values().any(|g| g.since <= 0) {
            return Err("Проверьте права Telegram.".into());
        }
        Ok(data)
    }

    fn bound(&self) -> bool {
        self.private_chat == self.owner
    }

    fn allows(&self, link: &str, automatic: bool) -> bool {
        self.bound()
            && (link.is_empty()
                || self
                    .cases
                    .get(link)
                    .is_some_and(|g| !automatic || g.subscribed))
    }
}

#[derive(Clone, Serialize, Deserialize)]
enum Command {
    Open,
    Party(super::card::Party),
    Set(Mode),
    Calendar(Identity, String),
    Deadlines(deadlines::Choice),
    Correction(correction::Choice),
    Checks(usize, i64),
}

#[derive(Clone, Serialize, Deserialize)]
struct Task {
    link: String,
    command: Command,
}

#[derive(Default, Serialize, Deserialize)]
struct State {
    mock: bool,
    used: BTreeMap<String, String>,
    requests: Vec<Value>,
    awaiting_text: BTreeMap<String, i64>,
    offset: i64,
    serial: u64,
    policy: Option<Policy>,
    buttons: BTreeMap<String, Task>,
    #[serde(default)]
    waiting: BTreeMap<String, Task>,
    #[serde(default)]
    prompts: BTreeMap<i64, Task>,
    pending: Option<Task>,
    uncertain: bool,
    #[serde(default)]
    copy_warning: Option<copies::Warning>,
}

pub(super) fn saved_policy(tx: &CaseSession<'_>) -> Result<bool> {
    Ok(State::load(tx)?.policy.is_some())
}

pub(super) fn handover(tx: &CaseSession<'_>) -> Result<(Value, bool)> {
    let Some(saved) = tx.telegram()? else {
        return Ok((Value::Null, false));
    };
    let state: State = serde_json::from_str(&saved)?;
    let retry = state.copy_warning.is_some_and(|warning| warning.waiting());
    let chat = json!({
        "имитация":state.mock, "позиция":state.offset,
        "обработка":state.pending.is_some(), "ожидают":state.waiting.len(),
        "без_подтверждения":state.uncertain
    });
    Ok((chat, retry))
}

pub(super) fn reserve(db: &mut Store, mock: bool) -> Result<()> {
    let tx = db.case_session()?;
    if tx.telegram()?.is_none() {
        let state = State {
            mock,
            ..State::default()
        };
        return state.save(tx);
    }
    if State::load(&tx)?.mock != mock {
        return Err("Используйте отдельную базу для проверки Telegram.".into());
    }
    Ok(())
}

impl State {
    fn load(tx: &CaseSession<'_>) -> Result<Self> {
        match tx.telegram()? {
            Some(data) => Ok(serde_json::from_str(&data)?),
            None => Ok(Self::default()),
        }
    }

    fn save(&self, tx: CaseSession<'_>) -> Result<()> {
        tx.save_telegram(&serde_json::to_string(self)?)?;
        tx.finish()
    }

    fn button(&mut self, link: &str, label: &str, command: Command) -> Value {
        self.serial += 1;
        let key = format!(
            "lf40:{}:{}",
            self.policy.as_ref().unwrap().since,
            self.serial
        );
        self.buttons.insert(
            key.clone(),
            Task {
                link: link.into(),
                command,
            },
        );
        json!([{"text":label, "callback_data":key}])
    }

    fn calendar(
        &mut self,
        tx: &CaseSession<'_>,
        case: &Case,
        now: DateTime<Utc>,
    ) -> Result<Vec<Value>> {
        let link = case.profile.link();
        let mut rows = Vec::new();
        for id in case.hearings(tx)? {
            let (history, _) = tx.hearing(&id)?;
            if case.delay(&history, now).is_some() {
                continue;
            }
            if let Some(slot) = history.hearing().calendar_slot(now) {
                let label = format!("В календарь · {}", slot.label());
                let action = Command::Calendar(id, String::new());
                rows.push(self.button(&link, &label, action));
            }
            if let Some(edit) = self.correction_button(tx, &link, &history)? {
                rows.push(edit);
            }
        }
        Ok(rows)
    }

    fn synchronize(&mut self, tx: CaseSession<'_>, policy: &Policy) -> Result<()> {
        if let Some(old) = &self.policy {
            if old.owner != policy.owner || old.since > policy.since {
                return Err("Сверьте привязку владельца.".into());
            }
            let changed = |link: &str| {
                !policy.allows(link, false)
                    || link.is_empty() && old.cases != policy.cases
                    || !old.bound()
                    || old.since != policy.since
                    || old.cases.get(link).map(|g| g.since)
                        != policy.cases.get(link).map(|g| g.since)
            };
            self.buttons.retain(|_, task| !changed(&task.link));
            self.prompts.retain(|_, task| !changed(&task.link));
            self.waiting.retain(|_, task| !changed(&task.link));
            if self.pending.as_ref().is_some_and(|t| changed(&t.link)) {
                self.pending = None;
            }
        }
        for link in tx.keys()? {
            if policy.allows(&link, true)
                && self.policy.as_ref().is_none_or(|old| {
                    old.allows(&link, true)
                        && old.since == policy.since
                        && old.cases.get(&link) == policy.cases.get(&link)
                })
            {
                continue;
            }
            for notice in tx.notices(&link)? {
                tx.dismiss(notice.id)?;
            }
            if let Some(case) = Case::read(&tx, &link)? {
                for id in case.hearings(&tx)? {
                    tx.retire(&id)?;
                }
            }
            tx.skip_files(&link)?;
        }
        self.policy = Some(policy.clone());
        self.save(tx)
    }

    fn incoming(&mut self, update: &Value, policy: &Policy, req: &Request) -> Option<Task> {
        let callback = &update["callback_query"];
        let (from, msg) = if callback.is_object() {
            (&callback["from"], &callback["message"])
        } else {
            (&update["message"]["from"], &update["message"])
        };
        if from["id"] != policy.owner
            || from["is_bot"] != false
            || msg["chat"]["id"] != policy.owner
            || msg["chat"]["type"] != "private"
            || !msg["sender_chat"].is_null()
            || !msg["business_connection_id"].is_null()
        {
            return None;
        }
        let date = msg["date"].as_i64()?;
        // Во время getUpdates Telegram может уже перейти на следующую
        // секунду. Начало опроса не является верхней границей даты команды.
        if date < policy.since {
            return None;
        }
        if callback.is_object() {
            let key = callback["data"].as_str()?;
            let task = self.buttons.get(key)?;
            if !task.link.is_empty() && date < policy.cases.get(&task.link)?.since {
                return None;
            }
            if self.waiting.values().any(|other| {
                use deadlines::Choice::File;
                task.link == other.link
                    && match (&task.command, &other.command) {
                        (Command::Calendar(a, _), Command::Calendar(b, _)) => a.key() == b.key(),
                        (Command::Deadlines(File(a, _)), Command::Deadlines(File(b, _))) => a == b,
                        _ => false,
                    }
            }) {
                return None;
            }
            if let Command::Calendar(id, _) = &task.command {
                return Some(Task {
                    link: task.link.clone(),
                    command: Command::Calendar(id.clone(), key.into()),
                });
            }
            if let Command::Deadlines(choice) = &task.command
                && let Some(command) = choice.file_request(key)
            {
                return Some(Task {
                    link: task.link.clone(),
                    command,
                });
            }
            if matches!(task.command, Command::Checks(..)) {
                return self.buttons.remove(key);
            }
            let selected = self.buttons.remove(key)?;
            self.clear_menu(&selected.link);
            return Some(selected);
        }
        if msg["reply_to_message"].is_object()
            && let Some(reply) = self.reply(msg, date)
        {
            return Some(reply);
        }
        let text = msg["text"].as_str()?;
        if text.trim().to_lowercase() == "проверки" {
            return Some(Task {
                link: String::new(),
                command: Command::Checks(0, date),
            });
        }
        if let Some(check) = checks::query(text, date) {
            return Some(check);
        }
        let (query, command) = deadlines::query(text)?;
        let mut matches = req.cards.as_ref()?.iter().filter_map(|raw| {
            let card = Card::deserialize(raw).ok()?;
            let p = card.profile;
            p.validate().ok()?;
            let link = p.link();
            let grant = policy.cases.get(&link)?;
            let selected =
                query.is_empty() || p.number == query || p.court_link() == query || link == query;
            (date >= grant.since && selected).then_some(link)
        });
        let link = matches.next()?;
        matches.next().is_none().then_some(Task { link, command })
    }

    fn clear_menu(&mut self, link: &str) {
        self.prompts.retain(|_, t| t.link != link);
        self.buttons.retain(|_, t| {
            t.link != link
                || matches!(
                    t.command,
                    Command::Calendar(..) | Command::Deadlines(deadlines::Choice::File(..))
                )
        });
    }
}

#[derive(Clone)]
pub(super) struct Channel {
    db: PathBuf,
    source: PathBuf,
    clock: Option<DateTime<Utc>>,
    path: PathBuf,
    policy: Policy,
    api: Api,
}

impl Channel {
    fn at(&self) -> DateTime<Utc> {
        self.clock.unwrap_or_else(|| SystemTime::now().into())
    }

    pub(super) fn current(&self, link: &str, automatic: bool) -> bool {
        let now = self.at();
        let at = now.timestamp();
        let Ok(req) = Request::settings(&self.source, now, None) else {
            return false;
        };
        req.chat.owner_channel()
            && (!automatic || link.is_empty() || req.chat.permitted())
            && self.policy.since <= at
            && self.policy.cases.get(link).is_none_or(|g| g.since <= at)
            && self.policy.allows(link, automatic)
            && Policy::read(&self.path).is_ok_and(|p| p == self.policy)
    }

    pub(super) fn send(&self, req: &Request, link: &str, part: Part<'_>) -> Result<Outcome> {
        let mut rows = Vec::new();
        if let Part::Text(_, files, dispatch) = &part
            && !link.is_empty()
        {
            let mut db = Store::open(&self.db)?;
            let tx = db.case_session()?;
            if !authorized(&tx, &req.chat)? {
                return Ok(Outcome::Rejected);
            }
            let mut state = State::load(&tx)?;
            if let Some(case) = Case::read(&tx, link)? {
                if *files {
                    rows = state.calendar(&tx, &case, req.as_of)?;
                } else {
                    state.review_buttons(&tx, &case, req.as_of, *dispatch, &mut rows)?;
                }
                let screen = deadlines::Screen::Dispatch(*dispatch);
                state.order_buttons(&tx, &mut rows, &case, req.as_of, screen)?;
            }
            state.save(tx)?;
        }
        if !self.current(link, true) {
            return Ok(Outcome::Rejected);
        }
        let chat = self.policy.owner;
        Ok(match part {
            Part::Text(body, _, _) => self.api.text(chat, body, rows),
            Part::File(file) => self.api.file(chat, file),
        })
    }
}

impl State {
    // Позиция команды и ожидание файла сохраняются вместе. Остальные
    // нажатия, включая скрытие срока, не ждут ответа модели или повтора.
    fn park(&mut self, tx: CaseSession<'_>, task: &Task, key: &str) -> Result<()> {
        self.used.remove(key);
        self.pending = None;
        self.waiting.insert(key.into(), task.clone());
        self.save(tx)
    }

    fn requested(
        &mut self,
        db: &mut Store,
        req: &Request,
        channel: &Channel,
        task: &Task,
        id: &Identity,
        key: &str,
    ) -> Result<()> {
        let target = super::calendar::Target::hearing(id, false);
        let blocked = target.blocked(db, &req.chat, channel.at())?;
        let tx = db.case_session()?;
        let link = &task.link;
        let case = Case::read(&tx, link)?.ok_or("Дело недоступно")?;
        let (history, attempts) = tx.hearing(id)?;
        let hearing = history.hearing();
        let now = req.as_of;
        let delayed = blocked || case.as_of(now) > now || case.delay(&history, now).is_some();
        let missing = "Сверьте заседание по акту. Не удалось подтвердить оригинал.";
        let event = if delayed { None } else { hearing.event(now) };
        let label = if event.is_some() {
            hearing
                .calendar_slot(now)
                .map(|s| s.label())
                .unwrap_or_default()
        } else if !delayed && hearing.status() == Status::Cancelled {
            "Заседание отменено. Проверьте прежнюю запись в календаре.".into()
        } else if blocked {
            missing.into()
        } else {
            "Сейчас нет подтверждённой даты для календаря.".into()
        };
        self.pending = None;
        if self.used.get(key) == Some(&label) {
            // Кнопку нажали до попытки отправить перенос. Если ответ на текст
            // потерян, автоматического файла не было. Разрешаем явный запрос.
            let retry = self.awaiting_text.get(key).is_some_and(|before| {
                attempts.last().is_some_and(|a| {
                    a.id > *before && a.outcome == Outcome::Unknown && a.file.is_none()
                })
            });
            if !retry {
                return self.save(tx);
            }
        }
        self.awaiting_text.remove(key);
        self.used.insert(key.into(), label.clone());
        // Если очередь ещё должна выдать эту версию, кнопка использует
        // ту же попытку. Отказ или потеря ответа останутся в file_calls.
        let sender = Sender {
            chat: &req.chat,
            now,
            delayed: None,
            send: &mut |_| None,
        };
        let subscribed = channel.policy.allows(link, true);
        if event.is_some() && subscribed && authorized(&tx, &req.chat)? {
            if !tx.pending(id)?.is_empty() {
                let before = attempts.last().map_or(0, |a| a.id);
                self.awaiting_text.insert(key.into(), before);
                return self.save(tx);
            }
            if sender.waiting_file(&tx, &history, &attempts)?.is_some() {
                return self.save(tx);
            }
        }
        let file = if let Some(event) = event {
            let Some(file) = target.file(&tx, &req.chat, event, now)? else {
                return self.park(tx, task, key);
            };
            Some(file)
        } else {
            None
        };
        let prior = self.uncertain;
        self.uncertain = true;
        let index = self.requests.len();
        self.requests.push(json!({
            "hearing":id,"at":now,"label":label,"file":file.is_some(),
            "result":result(Outcome::Unknown)
        }));
        self.save(tx)?;
        let chat = channel.policy.owner;
        let outcome = if !channel.current(link, false) || !req.can_view(db) {
            Outcome::Rejected
        } else if let Some(file) = file {
            if let Some(data) = file.checked(db, &req.chat)?
                && req.can_view(db)
                && channel.current(link, false)
            {
                channel.api.file(chat, &data)
            } else if req.can_view(db) && channel.current(link, false) {
                self.requests[index]["file"] = json!(false);
                let verify = "Сверьте заседание по карточке. Файл сейчас недоступен.";
                self.used.insert(key.into(), verify.into());
                self.save(db.case_session()?)?;
                if req.can_view(db) && channel.current(link, false) {
                    channel.api.text(chat, verify, Vec::new())
                } else {
                    Outcome::Rejected
                }
            } else {
                Outcome::Rejected
            }
        } else {
            channel.api.text(chat, &label, Vec::new())
        };
        self.requests[index]["result"] = json!(result(outcome));
        self.uncertain = prior || outcome == Outcome::Unknown;
        if outcome == Outcome::Rejected {
            return self.park(db.case_session()?, task, key);
        }
        self.save(db.case_session()?)
    }

    fn perform(&mut self, db: &mut Store, req: &Request, channel: &Channel) -> Result<()> {
        let Some(task) = self.pending.clone() else {
            return Ok(());
        };
        let link = &task.link;
        if !channel.current(link, false) || !req.can_view(db) {
            return Err("Нет доступа.".into());
        }
        let mut rows = Vec::new();
        if let Command::Calendar(id, key) = &task.command {
            return self.requested(db, req, channel, &task, id, key);
        }
        if let Command::Deadlines(choice) = &task.command {
            return self.deadlines(db, req, channel, &task, choice);
        }
        if let Command::Correction(choice) = &task.command {
            return self.correct(db, req, channel, &task, choice);
        }
        if let Command::Checks(page, asked) = task.command {
            return self.checks(db, req, channel, &task, page, asked);
        }
        let mut open = req.clone();
        open.query = link.clone();
        open.mode = None;
        open.client = None;
        open.action = match &task.command {
            Command::Party(party) => {
                let matching = req.cards.iter().flatten().any(|raw| {
                    Card::deserialize(raw).is_ok_and(|card| {
                        card.profile.link() == *link && card.profile.parties.contains(party)
                    })
                });
                if matching {
                    open.client = Some(party.id.clone());
                }
                Action::Open
            }
            Command::Set(Mode::Monitor) => Action::Monitor,
            Command::Set(Mode::MailOnly) => Action::Stop,
            _ => Action::Open,
        };
        let view =
            open.accept_source(db, &mut Vec::new(), |store| open.lookup(store, &open.query))?;
        if matches!(task.command, Command::Set(_))
            && open.bind_active(db, Some(&channel.path)).is_err()
        {
            eprintln!("Сверьте папки учебных дел.");
        }
        let tx = db.case_session()?;
        self.clear_menu(link);
        let body = if let Some(prompt) = view["prompt"].as_str() {
            for p in view["parties"].as_array().into_iter().flatten() {
                let party = serde_json::from_value::<super::card::Party>(p.clone())?;
                let label = format!("{} · {}", party.name, party.role);
                rows.push(self.button(link, &label, Command::Party(party)));
            }
            format!("{} · {}\n{prompt}", view["number"], view["title"])
        } else if let Some(case) = Case::read(&tx, link)? {
            if matches!(task.command, Command::Set(Mode::Monitor))
                && case.mode == Some(Mode::Monitor)
                && tx.notices(link)?.iter().any(|n| n.body.is_none())
                && channel.policy.allows(link, true)
                && authorized(&tx, &req.chat)?
            {
                // Первая сводка уже в общей очереди. Не дублируем её ответом.
                self.pending = None;
                return self.save(tx);
            }
            let mode = match case.mode {
                Some(Mode::Monitor) => "Дело на контроле",
                Some(Mode::MailOnly) => "Только почта",
                None => "Выберите режим",
            };
            if case.mode != Some(Mode::Monitor) {
                let monitor = Command::Set(Mode::Monitor);
                rows.push(self.button(link, "Взять на контроль", monitor));
            }
            if case.mode != Some(Mode::MailOnly) {
                let mail = Command::Set(Mode::MailOnly);
                rows.push(self.button(link, "Только почта", mail));
            }
            if case.mode.is_some() {
                rows.push(self.checks_button(link));
            }
            rows.extend(self.calendar(&tx, &case, req.as_of)?);
            let summary = case.summary(&tx, req.as_of)?;
            let screen = deadlines::Screen::Summary(summary.shown);
            self.order_buttons(&tx, &mut rows, &case, req.as_of, screen)?;
            let summary = summary.body;
            let details = summary.split_once('\n').map_or("", |(_, text)| text);
            let warning = view["warning"].as_str().unwrap_or_default();
            format!("{mode}\n{details}{warning}")
        } else {
            "Проверьте реквизиты дела и доступность карточки.".into()
        };

        let prior = self.uncertain;
        self.pending = None;
        self.uncertain = true;
        self.save(tx)?;
        let outcome = if !req.can_view(db) || !channel.current(link, false) {
            Outcome::Rejected
        } else {
            channel.api.text(channel.policy.owner, &body, rows)
        };
        self.uncertain = prior || outcome == Outcome::Unknown;
        if outcome == Outcome::Rejected {
            self.pending = Some(task);
        }
        self.save(db.case_session()?)
    }
}

impl Channel {
    fn cycle(
        &self,
        mut runtime: super::calendar::Session,
        now: DateTime<Utc>,
        stop: &AtomicBool,
    ) -> Result<bool> {
        let mut req = Request::settings(&self.source, now, None)?;
        runtime.channel = Some(self.clone());
        req.chat.runtime = Some(Arc::new(runtime));
        req.chat.network = true;
        req.delayed = None;
        let mut db = Store::open(&self.db)?;
        let mut state = State::load(&db.case_session()?)?;
        state.synchronize(db.case_session()?, &self.policy)?;
        if !self.current("", false) || !req.can_view(&mut db) {
            return Err("Нет привязки.".into());
        }
        if self.commands(&mut db, &req, &mut state, stop).is_err() {
            eprintln!("Команда отложена. Проверьте доступ и сведения дела.");
        }
        // Могла сорваться первая запись нажатия или сброс уже записанного.
        let pending = state.pending.or(State::load(&db.case_session()?)?.pending);
        req.network = Some(self.clone());
        let links = db.case_session()?.keys()?;
        for link in links {
            if stop.load(Ordering::Relaxed) {
                break;
            }
            if self.current(&link, true) {
                req.as_of = self.at();
                // Задерживаем только затронутое вложение, в том числе при
                // отказе Telegram. Отмену заседания передаём немедленно.
                req.chat.deferred_hearing = match &pending {
                    Some(Task {
                        command: Command::Correction(choice),
                        ..
                    }) => choice.deferred(),
                    _ => None,
                };
                req.chat.deferred_order = match &pending {
                    Some(Task {
                        link: card,
                        command: Command::Deadlines(choice),
                    }) if card == &link => choice.deferred(),
                    _ => None,
                };
                let mut view = json!({"link":link});
                if req.dispatch(&mut db, &mut view, &mut Vec::new()).is_err() {
                    eprintln!("Проверьте очередь доставки дела.");
                }
            }
        }
        if !stop.load(Ordering::Relaxed) && self.current("", false) {
            req.alerts(&mut db)?;
            if self.warn_copy(&req, &mut db)? {
                return Ok(true);
            }
        }
        Ok(state.uncertain || db.case_session()?.uncertain()?)
    }

    fn commands(
        &self,
        db: &mut Store,
        req: &Request,
        state: &mut State,
        stop: &AtomicBool,
    ) -> Result<()> {
        let waiting: Vec<_> = state.waiting.keys().cloned().collect();
        state.perform(db, req, self)?;
        let mut poll_failed = false;
        if state.pending.is_none() && !stop.load(Ordering::Relaxed) {
            let updates = self.api.updates(state.offset);
            poll_failed = updates.is_none();
            for update in updates.into_iter().flatten() {
                if stop.load(Ordering::Relaxed) || !self.current("", false) {
                    break;
                }
                let id = update["update_id"]
                    .as_i64()
                    .ok_or("Нет номера обновления")?;
                if id < state.offset {
                    continue;
                }
                let task = state.incoming(&update, &self.policy, req);
                let tx = db.case_session()?;
                state.pending = checks::resolve(task, &tx, self)?;
                state.offset = id.checked_add(1).ok_or("Проверьте позицию")?;
                state.save(tx)?;
                if let Some(key) = update["callback_query"]["id"].as_str() {
                    self.api.answer(key);
                }
                state.perform(db, req, self)?;
                if state.pending.is_some() {
                    break;
                }
            }
        }
        for key in waiting {
            if state.pending.is_some() || stop.load(Ordering::Relaxed) {
                break;
            }
            state.pending = state.waiting.remove(&key);
            state.perform(db, req, self)?;
        }
        if poll_failed {
            eprintln!("Проверьте связь с Telegram и получение команд.");
        }
        Ok(())
    }
}

pub(super) fn listen(
    source: &Path,
    runtime: super::calendar::Session,
    path: &Path,
    api: Api,
    ticks: Receiver<DateTime<Utc>>,
    stop: Arc<AtomicBool>,
    controlled: bool,
) {
    let Ok(mut now) = ticks.recv() else {
        return;
    };
    while !stop.load(Ordering::Relaxed) {
        let result = Policy::read(path).and_then(|policy| {
            let channel = Channel {
                db: runtime.db.clone(),
                source: source.into(),
                clock: controlled.then_some(now),
                path: path.into(),
                policy,
                api: api.clone(),
            };
            channel.cycle(runtime.clone(), now, &stop)
        });
        match result {
            Ok(true) => eprintln!("Результат неизвестен. Сверьте сообщение или файл с чатом."),
            Err(_) => eprintln!("Проверьте привязку, права и очередь Telegram."),
            Ok(false) => (),
        }
        if controlled {
            println!("{}", json!({"telegram":result.ok()}));
            let Ok(next) = ticks.recv() else {
                return;
            };
            now = next;
        } else {
            std::thread::sleep(Duration::from_secs(1));
            now = SystemTime::now().into();
        }
    }
}

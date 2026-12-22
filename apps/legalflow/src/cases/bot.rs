//! Один исполнитель команд на установку. До подтверждения позиции храним
//! действие, до обращения в сеть - неопределённый исход. Тексты чата не нужны.
use super::{Action, Card, Case, Mode, Request, Result};
use crate::notifications::{Part, authorized};
use crate::telegram::api::Api;
use chrono::{DateTime, Utc};
use legalflow_hearings::Identity;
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
    private_chat: Option<i64>,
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
        self.private_chat == Some(self.owner)
    }

    fn allows(&self, link: &str, automatic: bool) -> bool {
        self.bound()
            && (link.is_empty()
                || self.cases.get(link).is_some_and(|g| !automatic || g.subscribed))
    }
}

#[derive(Clone, Serialize, Deserialize)]
enum Command {
    Open,
    Party(String),
    Set(Mode),
    Calendar(Identity),
}

#[derive(Clone, Serialize, Deserialize)]
struct Task {
    link: String,
    command: Command,
}

#[derive(Default, Serialize, Deserialize)]
struct State {
    offset: i64,
    serial: u64,
    policy: Option<Policy>,
    buttons: BTreeMap<String, Task>,
    pending: Option<Task>,
    uncertain: bool,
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
        let key = format!("lf40:{}:{}", self.policy.as_ref().unwrap().since, self.serial);
        self.buttons.insert(key.clone(), Task { link: link.into(), command });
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
            if case.delay(&history, now).is_none()
                && let Some(slot) = history.hearing().calendar_slot(now)
            {
                let label = format!("В календарь · {}", slot.label());
                rows.push(self.button(&link, &label, Command::Calendar(id)));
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
                    || !old.bound()
                    || old.since != policy.since
                    || old.cases.get(link).map(|g| g.since) != policy.cases.get(link).map(|g| g.since)
            };
            self.buttons.retain(|_, task| !changed(&task.link));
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
        if date < policy.since {
            return None;
        }
        if callback.is_object() {
            let key = callback["data"].as_str()?;
            let task = self.buttons.get(key)?;
            if date < policy.cases.get(&task.link)?.since {
                return None;
            }
            let selected = self.buttons.remove(key)?;
            if !matches!(selected.command, Command::Calendar(_)) {
                self.clear_menu(&selected.link);
            }
            return Some(selected);
        }
        let query = msg["text"].as_str()?.strip_prefix("/lf40 ")?.trim();
        let mut matches = req.cards.as_ref()?.iter().filter_map(|raw| {
            let card = Card::deserialize(raw).ok()?;
            let p = card.profile;
            p.validate().ok()?;
            let link = p.link();
            let grant = policy.cases.get(&link)?;
            (date >= grant.since && (p.number == query || p.court_link() == query || link == query))
                .then_some(link)
        });
        let link = matches.next()?;
        matches.next().is_none().then_some(Task { link, command: Command::Open })
    }

    fn clear_menu(&mut self, link: &str) {
        self.buttons.retain(|_, t| t.link != link || matches!(t.command, Command::Calendar(_)));
    }
}

#[derive(Clone)]
pub(super) struct Channel {
    db: PathBuf,
    path: PathBuf,
    policy: Policy,
    api: Api,
}

impl Channel {
    fn current(&self, link: &str, automatic: bool) -> bool {
        self.policy.allows(link, automatic)
            && Policy::read(&self.path).is_ok_and(|p| p == self.policy)
    }

    pub(super) fn send(&self, req: &Request, link: &str, part: Part<'_>) -> Result<Outcome> {
        let mut rows = Vec::new();
        if matches!(part, Part::Text(_, true)) && !link.is_empty() {
            let mut db = Store::open(&self.db)?;
            let tx = db.case_session()?;
            if !authorized(&tx, &req.chat)? {
                return Ok(Outcome::Rejected);
            }
            let mut state = State::load(&tx)?;
            if let Some(case) = Case::read(&tx, link)? {
                rows = state.calendar(&tx, &case, req.as_of)?;
            }
            state.save(tx)?;
        }
        if !self.current(link, true) {
            return Ok(Outcome::Rejected);
        }
        let chat = self.policy.owner;
        Ok(match part {
            Part::Text(body, _) => self.api.text(chat, body, rows),
            Part::File(file) => self.api.file(chat, file),
        })
    }
}

impl State {
    fn perform(&mut self, db: &mut Store, req: &Request, channel: &Channel) -> Result<()> {
        let Some(task) = self.pending.clone() else {
            return Ok(());
        };
        let link = &task.link;
        if !channel.current(link, false) || !req.can_view(db) {
            return Err("Нет доступа.".into());
        }
        let mut rows = Vec::new();
        let mut file = None;
        let body = if let Command::Calendar(id) = &task.command {
            let tx = db.case_session()?;
            if let Some(case) = Case::read(&tx, link)? {
                let (history, _) = tx.hearing(id)?;
                if case.as_of(req.as_of) == req.as_of && case.delay(&history, req.as_of).is_none() {
                    file = history.hearing().calendar(req.as_of);
                }
            }
            "Сейчас нет подтверждённой даты для календаря.".to_string()
        } else {
            let mut open = req.clone();
            open.query = link.clone();
            open.mode = None;
            open.client = None;
            open.action = match &task.command {
                Command::Party(id) => {
                    open.client = Some(id.clone());
                    Action::Open
                }
                Command::Set(Mode::Monitor) => Action::Monitor,
                Command::Set(Mode::MailOnly) => Action::Stop,
                _ => Action::Open,
            };
            let view = open.accept_source(db, &mut Vec::new(), |_| unreachable!())?;
            let tx = db.case_session()?;
            self.clear_menu(link);
            if let Some(prompt) = view["prompt"].as_str() {
                for p in view["parties"].as_array().into_iter().flatten() {
                    let party = serde_json::from_value::<super::card::Party>(p.clone())?;
                    let label = format!("{} · {}", party.name, party.role);
                    rows.push(self.button(link, &label, Command::Party(party.id)));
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
                    rows.push(self.button(link, "Взять на контроль", Command::Set(Mode::Monitor)));
                }
                if case.mode != Some(Mode::MailOnly) {
                    rows.push(self.button(link, "Только почта", Command::Set(Mode::MailOnly)));
                }
                rows.extend(self.calendar(&tx, &case, req.as_of)?);
                let summary = case.summary(&tx, req.as_of)?.body;
                let details = summary.split_once('\n').map_or("", |(_, text)| text);
                let warning = view["warning"].as_str().unwrap_or_default();
                format!("{mode}\n{details}{warning}")
            } else {
                "Проверьте реквизиты дела и доступность карточки.".into()
            }
        };

        let prior = self.uncertain;
        self.pending = None;
        self.uncertain = true;
        self.save(db.case_session()?)?;
        let outcome = if !req.can_view(db) || !channel.current(link, false) {
            Outcome::Rejected
        } else if let Some(file) = file {
            channel.api.file(channel.policy.owner, &file)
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
    fn cycle(&self, source: &Path, now: DateTime<Utc>, stop: &AtomicBool) -> Result<bool> {
        let mut req = Request::settings(source, now, None)?;
        req.delayed = None;
        let mut db = Store::open(&self.db)?;
        let mut state = State::load(&db.case_session()?)?;
        state.synchronize(db.case_session()?, &self.policy)?;
        if !self.policy.bound() || !req.can_view(&mut db) {
            return Err("Нет привязки.".into());
        }
        state.perform(&mut db, &req, self)?;
        let mut poll_failed = false;
        if state.pending.is_none() && !stop.load(Ordering::Relaxed) {
            let updates = self.api.updates(state.offset);
            poll_failed = updates.is_none();
            for update in updates.into_iter().flatten() {
                if stop.load(Ordering::Relaxed) || !self.current("", false) {
                    break;
                }
                let id = update["update_id"].as_i64().ok_or("Нет номера обновления")?;
                if id < state.offset {
                    continue;
                }
                state.pending = state.incoming(&update, &self.policy, &req);
                state.offset = id.checked_add(1).ok_or("Проверьте позицию")?;
                state.save(db.case_session()?)?;
                if let Some(key) = update["callback_query"]["id"].as_str() {
                    self.api.answer(key);
                }
                state.perform(&mut db, &req, self)?;
                if state.pending.is_some() {
                    break;
                }
            }
        }
        req.network = Some(self.clone());
        let links = db.case_session()?.keys()?;
        for link in links {
            if stop.load(Ordering::Relaxed) {
                break;
            }
            if self.current(&link, true) {
                req.dispatch(&mut db, &mut json!({"link":link}), &mut Vec::new())?;
            }
        }
        if !stop.load(Ordering::Relaxed) && self.current("", false) {
            req.alerts(&mut db)?;
        }
        if poll_failed {
            eprintln!("Проверьте связь с Telegram и получение команд.");
        }
        Ok(state.uncertain || db.case_session()?.uncertain()?)
    }
}

pub(super) fn listen(
    source: &Path,
    db: &Path,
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
                db: db.into(),
                path: path.into(),
                policy,
                api: api.clone(),
            };
            channel.cycle(source, now, &stop)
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

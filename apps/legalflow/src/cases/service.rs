//! Единственный цикл учебной службы. Между пробуждениями нет транзакции.
//! Прогресс каждого дела хранит обычный приём источника, а не таймер.
use super::{Action, Request, Result, delivery, inbox, recovery::Recovery, schedule};
use chrono::{DateTime, Utc};
use legalflow_storage::{Outcome, Store};
use serde_json::{Value, json};
use std::fs::File;
use std::io::{self, BufRead, Write};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, SystemTime};

type Time = DateTime<Utc>;

struct Service<'a> {
    source: &'a Path,
    db: &'a Path,
    mail: &'a Path,
    store: Store,
    round: Option<Time>,
    replies: Vec<i64>,
    stopping: Arc<AtomicBool>,
    bound: bool,
}

impl Service<'_> {
    fn request(&self, now: Time, restore: Option<Time>) -> Result<Request> {
        let mut data: Value = serde_json::from_slice(&std::fs::read(self.source)?)?;
        if !data.is_object() {
            return Err("Проверьте настройки службы.".into());
        }
        // Файл только описывает учебные ответы. Команды открытия дела,
        // выбора режима и восстановления из него не выполняем.
        let delay = data["delay_text"] == true;
        data.as_object_mut().unwrap().remove("delay_text");
        let telegram = data.as_object_mut().and_then(|o| o.remove("telegram"));
        let binding = data.as_object_mut().and_then(|o| o.remove("binding"));
        data["action"] = json!("schedule");
        data["as_of"] = json!(now);
        let mut req: Request = serde_json::from_value(data)?;
        req.bot = telegram.as_ref().and_then(|v| crate::telegram_bot::BotApi::from_value(v).ok().flatten());
        if req.bot.is_none() && telegram.is_some() {
            return Err("Проверьте настройки Telegram.".into());
        }
        if let Some(b) = binding.as_ref().and_then(|v| v.as_object()) {
            req.binding = match (b.get("chat_id").and_then(|v| v.as_i64()), b.get("user_id").and_then(|v| v.as_i64())) {
                (Some(c), Some(u)) => Some((
                    c,
                    u,
                    b.get("rebind").and_then(|v| v.as_bool()).unwrap_or(false),
                )),
                _ => return Err("Проверьте привязку чата.".into()),
            };
        }
        req.query.clear();
        req.batch = None;
        req.restore = restore;
        req.restore_pdf = None;
        req.delayed = delay.then(Default::default);
        Ok(req)
    }

    fn retry(&mut self) -> Result<Option<Time>> {
        let tx = self.store.case_session()?;
        let retry = Recovery::load(&tx)?.and_then(|pause| pause.automatic_retry());
        tx.finish()?;
        Ok(retry)
    }

    fn tick(&mut self, now: Time, restore: Option<Time>) -> Result<(Value, Time)> {
        let mut req = self.request(now, restore)?;
        let tx = self.store.case_session()?;
        if !req.chat.can_collect(&tx)? {
            return Err("Нет доступа.".into());
        }
        tx.finish()?;
        if restore.is_some() {
            if !req.can_view(&mut self.store) {
                req.restore = None;
            } else if let Ok(dir) = self.mail.canonicalize()
                && inbox::separate(self.db, &dir)?
            {
                req.mail_root = Some(dir);
            }
        }
        let (round, next) = schedule::rounds(now)?;
        let mut calls = Vec::new();
        let mut warnings = Vec::new();
        if self.round != Some(round)
            || req.restore.is_some()
            || self.retry()?.is_some_and(|at| at <= now)
        {
            let stopping = &self.stopping;
            if req.cards.is_none() {
                warnings.push("Нет учебного ответа КАД.");
            } else if req
                .sweep(
                    self.db,
                    &mut self.store,
                    &mut calls,
                    &mut Vec::new(),
                    || stopping.load(Ordering::Relaxed),
                )
                .is_err()
            {
                warnings.push("Не завершён обход КАД.");
            } else {
                self.round = Some(round);
            }
        }

        req.action = Action::Inbox;
        req.intake_only = true;
        let mail = match req.read_mail(self.db, self.mail) {
            Ok(report) => report,
            Err(_) => json!({"warning":"Не удалось проверить учебную почту."}),
        };
        req.intake_only = false;
        if !req.can_view(&mut self.store) {
            return Err("Нет доступа.".into());
        }
        // Привязка задаётся только доверенным источником в настройках службы,
        // а не сообщением из чата. Применяем её один раз за запуск: повторный
        // вызов в каждом цикле не должен отменять отзыв. Явная повторная
        // привязка возможна только флагом rebind в том же доверенном файле.
        if let (Some(api), Some((chat_id, user_id, rebind))) = (&req.bot, req.binding) {
            if !self.bound {
                let tx = self.store.case_session()?;
                let existing = tx.binding(chat_id)?;
                tx.finish()?;
                if existing.is_none() || rebind {
                    let tx = self.store.case_session()?;
                    tx.bind_chat(chat_id, user_id, &now.to_rfc3339())?;
                    tx.finish()?;
                }
                // Только после успешного решения: сбой не должен скрыть привязку.
                self.bound = true;
            }
            if let Err(_) = super::telegram::poll(
                &mut self.store,
                api,
                &req.chat,
                now,
                req.cards.as_ref(),
            ) {
                warnings.push("Telegram временно недоступен.");
            }
        } else if let Some(api) = &req.bot {
            if let Err(_) = super::telegram::poll(
                &mut self.store,
                api,
                &req.chat,
                now,
                req.cards.as_ref(),
            ) {
                warnings.push("Telegram временно недоступен.");
            }
        }
        // Передаём и задания КАД, в том числе при ошибке ящика.
        req.action = Action::Schedule;
        let mut received = Vec::new();
        for id in self.replies.drain(..) {
            self.store
                .case_session()?
                .text_reply(id, Outcome::Accepted)?;
        }
        let tx = self.store.case_session()?;
        let links = tx.keys()?;
        tx.finish()?;
        for link in links {
            let mut view = json!({"link":link});
            if req
                .dispatch(&mut self.store, &mut view, &mut received)
                .is_err()
            {
                warnings.push("Проверьте историю доставки по делу.");
            }
        }
        match req.alerts(&mut self.store) {
            Ok(alerts) => received.extend(alerts),
            Err(_) => warnings.push("Проверьте доставку предупреждения КАД."),
        }
        self.replies = req
            .delayed
            .take()
            .map(|q| q.into_inner())
            .unwrap_or_default();
        let mut report = req.status(&mut self.store, true)?;
        report["service_delivery"] = delivery::service_history(&mut self.store)?;
        report["as_of"] = json!(now);
        report["calls"] = json!(calls);
        report["received"] = json!(received);
        report["waiting_text"] = json!(self.replies.len());
        report["warnings"] = json!(warnings);
        for key in ["warning", "review", "mail_results", "mail_log"] {
            report[key] = mail[key].clone();
        }
        if !req.can_view(&mut self.store) {
            return Err("Нет доступа.".into());
        }
        let wake = self.retry()?.filter(|at| *at > now).unwrap_or(next);
        Ok((report, next.min(wake)))
    }

    fn publish(&mut self, now: Time, restore: Option<Time>) -> Result<Duration> {
        let error = "Проверьте настройки службы, доступ владельца и базу.";
        let (report, next) = match self.tick(now, restore) {
            Ok((report, next)) => (report, Some(next)),
            Err(_) => (json!({"as_of":now,"warning":error}), None),
        };
        let mut out = io::stdout().lock();
        writeln!(out, "{report}")?;
        out.flush()?;
        let Some(next) = next else {
            return Ok(Duration::from_secs(60));
        };
        let remaining = next - Time::from(SystemTime::now());
        Ok(remaining
            .to_std()
            .unwrap_or(Duration::from_secs(1))
            .clamp(Duration::from_secs(1), Duration::from_secs(60)))
    }
}

pub(crate) fn run(source: &Path, db: &Path, mail: &Path, controlled: bool) -> Result<()> {
    // Отсутствующий каталог не создаём. При появлении ящика read_mail
    // заново сверит его с базой и всеми архивами перед чтением.
    match mail.canonicalize() {
        Ok(dir) if !inbox::separate(db, &dir)? => {
            return Err("Храните ящик отдельно от базы.".into());
        }
        Ok(_) => (),
        Err(err) if err.kind() == io::ErrorKind::NotFound => (),
        Err(err) => return Err(err.into()),
    }
    let store = Store::open(db)?;
    let mut path = db.canonicalize()?.into_os_string();
    path.push(".service-lock");
    let lock = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .read(true)
        .open(path)?;
    lock.try_lock()?;
    let stopping = Arc::new(AtomicBool::new(false));
    let mut service = Service {
        source,
        db,
        mail,
        store,
        round: None,
        replies: Vec::new(),
        stopping: stopping.clone(),
        bound: false,
    };
    if controlled {
        for line in io::stdin().lock().lines() {
            let line = line?;
            if line == "stop" {
                break;
            }
            let (time, restore) = match line.split_once(" restore ") {
                Some((time, since)) => (time, Some(since.parse()?)),
                None => (line.as_str(), None),
            };
            service.publish(time.parse()?, restore)?;
        }
        return Ok(());
    }

    let (send, commands) = mpsc::sync_channel(1);
    std::thread::spawn(move || {
        for line in io::stdin().lock().lines().map_while(|line| line.ok()) {
            if line == "stop" {
                stopping.store(true, Ordering::Relaxed);
                break;
            }
            if let Some(since) = line.strip_prefix("restore ")
                && let Ok(at) = since.parse::<Time>()
                && send.send(at).is_err()
            {
                return;
            }
        }
    });
    let mut restore = None;
    while !service.stopping.load(Ordering::Relaxed) {
        let wait = service.publish(SystemTime::now().into(), restore.take())?;
        match commands.recv_timeout(wait) {
            Ok(at) => restore = Some(at),
            Err(RecvTimeoutError::Timeout) => (),
            Err(RecvTimeoutError::Disconnected) => {
                if !service.stopping.load(Ordering::Relaxed) {
                    std::thread::sleep(wait);
                }
            }
        }
    }
    Ok(())
}

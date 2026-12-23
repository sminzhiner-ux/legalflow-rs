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
    telegram: Option<PathBuf>,
    round: Option<Time>,
    replies: Vec<i64>,
    stopping: Arc<AtomicBool>,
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
        data["action"] = json!("schedule");
        data["as_of"] = json!(now);
        let mut req: Request = serde_json::from_value(data)?;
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
        // Передаём и задания КАД, в том числе при ошибке ящика.
        let telegram_sent = match &self.telegram { Some(path) => crate::telegram_api::poll_file(&mut self.store, path, now).unwrap_or_default(), None => Vec::new() };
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
        report["warnings"] = json!(warnings); report["telegram_sent"] = json!(telegram_sent);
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

pub(crate) fn run(source: &Path, db: &Path, mail: &Path, controlled: bool, telegram: Option<&Path>) -> Result<()> {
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
    let mut service = Service { telegram: telegram.map(Path::to_owned),
        source,
        db,
        mail,
        store,
        round: None,
        replies: Vec::new(),
        stopping: stopping.clone(),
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

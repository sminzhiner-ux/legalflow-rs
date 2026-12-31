//! Единственный цикл учебной службы. Между пробуждениями нет транзакции.
//! Прогресс каждого дела хранит обычный приём источника, а не таймер.
use super::documents::{bindings, retrieval, retrieval::Retrieval};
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
    policy: Option<&'a Path>,
    store: Store,
    round: Option<Time>,
    originals: Retrieval,
    files: Option<mpsc::Sender<(Time, bool)>>,
    replies: Vec<i64>,
    stopping: Arc<AtomicBool>,
    bot: Option<mpsc::Sender<Time>>,
    runtime: super::calendar::Session,
}

impl Request {
    pub(super) fn settings(path: &Path, now: Time, restore: Option<Time>) -> Result<Request> {
        let mut data: Value = serde_json::from_slice(&std::fs::read(path)?)?;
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
        if let Some(dir) = std::env::var_os("LEGALFLOW_KAD_PAGES") {
            req.pages = Some(super::Pages::Local(dir.into()));
        }
        req.query.clear();
        req.batch = None;
        req.restore = restore;
        req.restore_pdf = None;
        req.delayed = delay.then(Default::default);
        Ok(req)
    }
}

impl Service<'_> {
    fn resume(&mut self, now: Time) -> Result<()> {
        self.runtime.queued.store(false, Ordering::Relaxed);
        let mut req = Request::settings(self.source, now, None)?;
        req.intake_only = true;
        req.chat.network = self.bot.is_some();
        req.chat.runtime = Some(Arc::new(self.runtime.clone()));
        req.resume_saved(self.db, &mut self.store)
    }

    fn retry(&mut self) -> Result<Option<Time>> {
        let tx = self.store.case_session()?;
        let retry = Recovery::load(&tx)?.and_then(|pause| pause.automatic_retry());
        tx.finish()?;
        Ok(retry)
    }

    fn tick(&mut self, now: Time, restore: Option<Time>) -> Result<(Value, Time)> {
        let mut req = Request::settings(self.source, now, restore)?;
        req.chat.network = self.bot.is_some();
        req.chat.runtime = Some(Arc::new(self.runtime.clone()));
        req.intake_only = true;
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
        let mut reset = false;
        if self.round != Some(round)
            || req.restore.is_some()
            || self.retry()?.is_some_and(|at| at <= now)
        {
            let stopping = &self.stopping;
            if req.cards.is_none() && req.pages.is_none() {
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
                reset = true;
            }
        }

        if req.bind_active(&mut self.store, self.policy).is_err() {
            warnings.push("Сверьте папки учебных дел.");
        }
        // Ссылки в учебных письмах читаются только из каталога ящика.
        let originals = req.clone();
        req.pages = None;
        req.action = Action::Inbox;
        let mail = match req.read_mail(self.db, self.mail) {
            Ok(report) => report,
            Err(_) => json!({"warning":"Не удалось проверить учебную почту."}),
        };
        self.runtime
            .mail_failed
            .store(mail["mail_complete"] != true, Ordering::Relaxed);
        if (!mail["warning"].is_null() || self.runtime.queued.load(Ordering::Relaxed))
            && self.resume(now).is_err()
        {
            warnings.push("Проверьте чтение сохранённых актов.");
        }
        self.originals.wake(reset);
        let failed = match &self.files {
            Some(wake) => wake.send((now, reset)).is_err(),
            None => self
                .originals
                .next(originals, &mut self.store, &mut calls)
                .is_err(),
        };
        if failed {
            warnings.push("Проверьте получение акта КАД.");
        }
        if self.bot.is_some() {
            let wake = self.retry()?.filter(|at| *at > now).unwrap_or(next);
            let report = json!({"as_of":now,"warnings":warnings,"mail_warning":mail["warning"]});
            return Ok((report, next.min(wake)));
        }
        req.intake_only = false;
        if !req.can_view(&mut self.store) {
            return Err("Нет доступа.".into());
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
            Err(_) => {
                self.runtime.mail_failed.store(true, Ordering::Relaxed);
                (json!({"as_of":now,"warning":error}), None)
            }
        };
        let mut out = io::stdout().lock();
        writeln!(out, "{report}")?;
        out.flush()?;
        drop(out);
        if let Some(bot) = &self.bot {
            bot.send(now)?;
        }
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

pub(crate) fn information(db: &Path) -> Result<Value> {
    Store::case_snapshot(db, |tx| {
        let since = tx.paused_since()?.map(|s| s.parse::<Time>()).transpose()?;
        let (chat, copy_retry) = super::bot::handover(tx)?;
        Ok(json!({
            "пауза_кад":since, "чат":chat,
            "автоматическая_доставка":delivery::outstanding(tx, copy_retry)?,
            "неизвестная_доставка":tx.uncertain()?
        }))
    })
}

pub(crate) fn run(
    (source, db, mail): (&Path, &Path, &Path),
    controlled: bool,
    bot: Option<(&Path, Option<u16>)>,
) -> Result<()> {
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
    let mut store = Store::open(db)?;
    let mut path = db.canonicalize()?.into_os_string();
    path.push(".service-lock");
    let lock = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .read(true)
        .open(path)?;
    lock.try_lock()?;
    let policy = bot.map(|(path, _)| path);
    bindings::verify_paths(&mut store, db, source, mail, policy)?;
    let stopping = Arc::new(AtomicBool::new(false));
    if let Some((path, port)) = bot {
        super::bot::reserve(&mut store, path, port.is_some())?;
    } else if store.case_session()?.telegram()?.is_some() {
        return Err("Для базы бота нужна настройка Telegram.".into());
    }
    std::thread::scope(|scope| {
        let (send, receive) = mpsc::channel();
        let runtime =
            super::calendar::Session::start(db, source, mail, stopping.clone(), controlled)?;
        let worker = if let Some((path, port)) = bot {
            let api =
                crate::telegram::api::Api::new(port).ok_or("Проверьте настройки Telegram.")?;
            let stop = stopping.clone();
            let shared = runtime.clone();
            Some(scope.spawn(move || {
                super::bot::listen(source, shared, path, api, receive, stop, controlled);
            }))
        } else {
            None
        };
        // Только при пошаговом испытании без чата результат загрузки
        // включается прямо в отчёт команды. В службе и чате очередь отдельная.
        let files = if controlled && bot.is_none() {
            None
        } else {
            let (wake, tasks) = mpsc::channel();
            let shared = runtime.clone();
            let network = bot.is_some();
            scope.spawn(move || retrieval::serve(shared, network, tasks));
            Some(wake)
        };
        let mut service = Service {
            source,
            db,
            mail,
            policy,
            files,
            store,
            round: None,
            originals: Retrieval::default(),
            replies: Vec::new(),
            stopping: stopping.clone(),
            bot: worker.map(|_| send),
            runtime,
        };
        let result = drive(&mut service, controlled);
        stopping.store(true, Ordering::Relaxed);
        result
    })
}

fn drive(service: &mut Service<'_>, controlled: bool) -> Result<()> {
    let stopping = service.stopping.clone();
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
        let deadline = std::time::Instant::now() + wait;
        while !service.stopping.load(Ordering::Relaxed) {
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            if remaining.is_zero() {
                break;
            }
            let wake = remaining.min(Duration::from_secs(1));
            match commands.recv_timeout(wake) {
                Ok(at) => {
                    restore = Some(at);
                    break;
                }
                Err(RecvTimeoutError::Timeout) => (),
                Err(RecvTimeoutError::Disconnected) => std::thread::sleep(wake),
            }
            if service.runtime.queued.load(Ordering::Relaxed) {
                let now = SystemTime::now().into();
                if service.resume(now).is_err() {
                    eprintln!("Проверьте чтение сохранённых актов.");
                }
                if let Some(wake) = &service.files {
                    wake.send((now, false))?;
                }
            }
        }
    }
    Ok(())
}

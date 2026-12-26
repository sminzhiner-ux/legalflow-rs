//! Только учебная служба может выполнять задания с материалами дела.
use super::{Case, Request, Result, bot::Channel, inbox, output};
use crate::ai::access::{Access, Files, Task};
use crate::ai::registry::{Job, Output, hash};
use crate::notifications::{Chat, authorized, owner};
use chrono::{DateTime, Utc};
use legalflow_calendar::{Event, Expected};
use legalflow_hearings::Identity;
use legalflow_storage::{CaseSession, Store};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Instant, SystemTime};

type Time = DateTime<Utc>;

#[derive(Clone)]
pub(crate) struct Session {
    pub(super) db: PathBuf,
    pub(super) source: PathBuf,
    pub(super) mail: PathBuf,
    pub(super) session: String,
    active: Arc<AtomicUsize>,
    pub(super) queued: Arc<AtomicBool>,
    pub(super) mail_failed: Arc<AtomicBool>,
    pub(super) stop: Arc<AtomicBool>,
    controlled: bool,
    pub(super) channel: Option<Channel>,
}

impl Session {
    pub(super) fn start(
        db: &Path,
        source: &Path,
        mail: &Path,
        stop: Arc<AtomicBool>,
        controlled: bool,
    ) -> Result<Self> {
        let boot = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH)?;
        Ok(Self {
            db: db.to_owned(),
            source: source.to_owned(),
            mail: mail.to_owned(),
            session: hash((boot, std::process::id()))?,
            active: Arc::default(),
            queued: Arc::default(),
            mail_failed: Arc::new(AtomicBool::new(true)),
            stop,
            controlled,
            channel: None,
        })
    }

    pub(super) fn now(&self, at: Time) -> Time {
        if self.controlled {
            at
        } else {
            SystemTime::now().into()
        }
    }

    pub(super) fn access(&self, tx: &CaseSession<'_>) -> Option<Access> {
        let files = Files::selected()?;
        let root = &files.root;
        let mail = self.mail.canonicalize().ok()?;
        if root.starts_with(&mail)
            || mail.starts_with(root)
            || !inbox::separate(&self.db, root).ok()?
        {
            return None;
        }
        for key in tx.keys().ok()? {
            if super::documents::stored_overlap(&tx.load(&key).ok()??, root).ok()? {
                return None;
            }
        }
        files.read()
    }

    fn allowed(&self, tx: &CaseSession<'_>, target: &Target, at: Time) -> Result<bool> {
        let mut req = Request::settings(&self.source, at, None)?;
        req.chat.network = self.channel.is_some();
        if self.stop.load(Ordering::Relaxed)
            || self
                .channel
                .as_ref()
                .is_some_and(|c| !c.current(&target.link, target.automatic))
        {
            return Ok(false);
        }
        if target.automatic {
            authorized(tx, &req.chat)
        } else {
            Ok(owner(tx, &req.chat)?.is_some())
        }
    }
}

#[derive(Clone)]
enum Which {
    Hearing(Identity),
    Order(String),
}

#[derive(Clone)]
pub(crate) struct Target {
    link: String,
    which: Which,
    automatic: bool,
}

impl Target {
    pub(crate) fn hearing(id: &Identity, automatic: bool) -> Self {
        Self {
            link: output::link(id),
            which: Which::Hearing(id.clone()),
            automatic,
        }
    }

    pub(super) fn order(link: &str, ticket: &str, automatic: bool) -> Self {
        Self {
            link: link.to_owned(),
            which: Which::Order(ticket.to_owned()),
            automatic,
        }
    }

    fn verified(
        &self,
        store: &mut Store,
        runtime: &Session,
        now: Time,
    ) -> Result<Option<Vec<String>>> {
        let tx = store.case_session()?;
        if !runtime.allowed(&tx, self, now)? {
            return Ok(None);
        }
        let Some(case) = Case::read(&tx, &self.link)? else {
            return Ok(None);
        };
        let originals = self.event(&tx, now)?.and_then(|i| i.originals);
        tx.finish()?;
        // Диск проверяем без транзакции, затем возвращаемся за свежей карточкой.
        Ok(originals.filter(|files| case.archive.unchanged(files)))
    }

    /// Если основание пропало, кнопку можно повторить после восстановления.
    /// Автоматическая очередь ждёт, не записывая отказ от имени Telegram.
    pub(crate) fn blocked(&self, store: &mut Store, chat: &Chat, at: Time) -> Result<bool> {
        let Some(runtime) = &chat.runtime else {
            return Ok(false);
        };
        let verified = self.verified(store, runtime, runtime.now(at))?;
        let now = runtime.now(at);
        let tx = store.case_session()?;
        if !runtime.allowed(&tx, self, now)? {
            return Ok(true);
        }
        let Some(input) = self.event(&tx, now)? else {
            return Ok(self.automatic);
        };
        if input.independent.is_some() || verified.is_some() && verified == input.originals {
            return Ok(false);
        }
        if self.automatic {
            let key = input.key()?;
            if let Some(mut job) = Job::load(&tx, &key)?
                && !job.warned
                && let Some(case) = Case::read(&tx, &self.link)?
            {
                let kind = match self.which {
                    Which::Hearing(_) => "Сверьте заседание",
                    Which::Order(_) => "Сверьте срок",
                };
                let warning = format!(
                    "{}\n{kind} по акту. При выдаче файла не удалось подтвердить оригинал.",
                    case.heading()
                );
                tx.queue_notice(&self.link, Some(&warning))?;
                job.warned = true;
                job.save(&tx, &key)?;
                tx.finish()?;
            }
        }
        Ok(true)
    }

    fn event(&self, tx: &CaseSession<'_>, now: Time) -> Result<Option<Input>> {
        let Some(case) = Case::read(tx, &self.link)? else {
            return Ok(None);
        };
        if case.as_of(now) > now || self.automatic && case.mode.is_none() {
            return Ok(None);
        }
        let (event, originals, independent) = match &self.which {
            Which::Hearing(id) => {
                let (history, _) = tx.hearing(id)?;
                if case.delay(&history, now).is_some() || case.profile.key() != id.case_key() {
                    return Ok(None);
                }
                let hearing = history.hearing();
                (
                    hearing.event(now),
                    case.archive.grounds(&history),
                    hearing.without_original(now),
                )
            }
            Which::Order(ticket) => {
                let Some(order) = case
                    .orders(now)
                    .into_iter()
                    .find(|o| o.ticket() == *ticket && (!self.automatic || o.visible()))
                else {
                    return Ok(None);
                };
                let sha = order.key.split_once('.').map(|(s, _)| vec![s.into()]);
                (order.event(&case), sha, None)
            }
        };
        Ok(event.map(|event| Input {
            proceeding: case.profile.key(),
            originals,
            independent,
            event,
        }))
    }
}

struct Input {
    proceeding: String,
    originals: Option<Vec<String>>,
    independent: Option<Event>,
    event: Event,
}

impl Input {
    fn key(&self) -> Result<String> {
        hash(("calendar", &self.event.key, self.event.sequence))
    }

    fn data(&self, at: Time) -> Result<(String, Expected)> {
        let expected = self.event.prepare(at).ok_or("Неполное событие")?;
        let key = hash((&self.originals, expected.product, &expected.fields))?;
        Ok((key, expected))
    }

    fn permit<'a>(&self, access: &'a Option<Access>) -> Option<crate::ai::access::Permit<'a>> {
        access
            .as_ref()?
            .permit(Task::Calendar, &self.proceeding, self.originals.as_deref()?)
            .ok()
    }
}

pub(crate) struct File {
    target: Target,
    as_of: Time,
    stamp: Time,
    expected: Expected,
    proof: Option<(String, String, Vec<usize>)>,
}

impl File {
    pub(crate) fn blocked(&self, store: &mut Store, chat: &Chat) -> Result<bool> {
        self.target.blocked(store, chat, self.as_of)
    }

    pub(crate) fn current(&self, tx: &CaseSession<'_>, chat: &Chat) -> Result<bool> {
        let Some(runtime) = &chat.runtime else {
            return Ok(true);
        };
        let now = runtime.now(self.as_of);
        Ok(runtime.allowed(tx, &self.target, now)?
            && self
                .target
                .event(tx, now)?
                .and_then(|input| input.event.prepare(self.stamp))
                .is_some_and(|e| {
                    e.product == self.expected.product && e.fields == self.expected.fields
                }))
    }

    /// Повторная проверка в самом конце, после записи попытки выдачи.
    pub(crate) fn checked(&self, store: &mut Store, chat: &Chat) -> Result<Option<String>> {
        let Some(runtime) = &chat.runtime else {
            return Ok(Some(self.expected.program()));
        };
        let verified = self
            .target
            .verified(store, runtime, runtime.now(self.as_of))?;
        let at = runtime.now(self.as_of);
        let tx = store.case_session()?;
        if !runtime.allowed(&tx, &self.target, at)? {
            return Ok(None);
        }
        let Some(current) = self.target.event(&tx, at)? else {
            return Ok(None);
        };
        let unchanged = verified.is_some() && verified == current.originals;
        let (input, expected) = current.data(self.stamp)?;
        if expected.product != self.expected.product || expected.fields != self.expected.fields {
            return Ok(None);
        }
        if !unchanged {
            return Ok(current.independent.and_then(|e| e.encode(self.stamp)));
        }
        if let Some((original, code, order)) = &self.proof {
            let key = current.key()?;
            let mut job = Job::load(&tx, &key)?.ok_or("Задание недоступно")?;
            if *original == input
                && job.input == input
                && matches!(&job.result, Output::Calendar(saved) if saved == order)
                && current
                    .permit(&runtime.access(&tx))
                    .is_some_and(|p| p.code == *code)
                && let Some(file) = expected.reuse(order)
            {
                return Ok(Some(file));
            }
            job.result = Output::Program;
            job.save(&tx, &key)?;
            tx.finish()?;
        }
        Ok(Some(expected.program()))
    }
}

impl Target {
    /// None оставляет вложение в текущей очереди. Текст ждёт только доставки.
    pub(crate) fn file(
        self,
        tx: &CaseSession<'_>,
        chat: &Chat,
        event: Event,
        now: Time,
    ) -> Result<Option<File>> {
        let Some(expected) = event.prepare(now) else {
            return Ok(None);
        };
        let mut file = File {
            target: self,
            as_of: now,
            stamp: now,
            expected,
            proof: None,
        };
        let Some(runtime) = &chat.runtime else {
            return Ok(Some(file));
        };
        let Some(input) = file.target.event(tx, now)? else {
            return Ok(None);
        };
        let key = input.key()?;
        let access = runtime.access(tx);
        let permit = input.permit(&access);
        if let Some(mut job) = Job::load(tx, &key)? {
            let (data, expected) = input.data(job.at)?;
            let valid = job.input == data
                && permit
                    .as_ref()
                    .is_some_and(|p| Some(&p.code) == job.code.as_ref());
            match job.result {
                Output::Queued if valid && job.current(&runtime.session) => {
                    if runtime.schedule(tx, &file.target, &key, &mut job)? {
                        return Ok(None);
                    }
                }
                Output::Waiting if valid && job.current(&runtime.session) => return Ok(None),
                Output::Calendar(order) if valid => {
                    file.stamp = job.at;
                    file.expected = expected;
                    file.proof = Some((data, job.code.unwrap(), order));
                }
                Output::Queued | Output::Waiting | Output::Calendar(_) => {
                    job.result = Output::Program;
                    job.save(tx, &key)?;
                }
                _ => (),
            }
            return Ok(Some(file));
        }
        let timeout = permit.as_ref().map_or(0, |p| p.route.timeout_ms);
        let kind = match file.target.which {
            Which::Hearing(_) => "Заседание",
            Which::Order(_) => "Срок",
        };
        let mut job = Job::new(
            kind,
            input.data(now)?.0,
            now,
            runtime.session.clone(),
            timeout,
        );
        if let Some(p) = permit
            && runtime.allowed(tx, &file.target, now)?
        {
            job.code = Some(p.code);
            if runtime.schedule(tx, &file.target, &key, &mut job)? {
                return Ok(None);
            }
        }
        job.save(tx, &key)?;
        Ok(Some(file))
    }
}

pub(super) struct Active(Arc<AtomicUsize>);

impl Drop for Active {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

impl Session {
    pub(super) fn reserve(&self) -> Option<Active> {
        self.active
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
                (n < 8).then_some(n + 1)
            })
            .ok()?;
        Some(Active(self.active.clone()))
    }

    fn schedule(
        &self,
        tx: &CaseSession<'_>,
        target: &Target,
        key: &str,
        job: &mut Job,
    ) -> Result<bool> {
        let Some(guard) = self.reserve() else {
            if job.result != Output::Queued {
                job.result = Output::Queued;
                job.save(tx, key)?;
            }
            return Ok(true);
        };
        job.result = Output::Waiting;
        job.save(tx, key)?;
        let runtime = self.clone();
        let target = target.clone();
        let id = key.to_owned();
        let now = job.at;
        let thread = std::thread::Builder::new().spawn(move || {
            let _guard = guard;
            if runtime.calendar(&target, &id, now).is_err() {
                eprintln!("Проверьте выполнение задания календаря.");
            }
        });
        if thread.is_err() {
            job.result = Output::Program;
            job.save(tx, key)?;
        }
        Ok(thread.is_ok())
    }

    fn calendar(&self, target: &Target, key: &str, at: Time) -> Result<()> {
        // Другое соединение увидит задание только после фиксации.
        let mut store = Store::open(&self.db)?;
        let tx = store.case_session()?;
        let Some(mut job) = Job::load(&tx, key)? else {
            return Ok(());
        };
        if job.result != Output::Waiting || job.called || !job.current(&self.session) {
            return Ok(());
        }
        job.called = true;
        job.save(&tx, key)?;
        tx.finish()?;
        // Фиксация могла ждать читателя. Полномочия на передачу, оригиналы,
        // маршрут и ключ получаем после неё, без записи между сверкой и сетью.
        let verified = target.verified(&mut store, self, self.now(at))?;
        let tx = store.case_session()?;
        let mut job = Job::load(&tx, key)?.ok_or("Задание недоступно")?;
        let access = self.access(&tx);
        let prepare = || -> Option<_> {
            let now = self.now(at);
            let input = target.event(&tx, now).ok()??;
            let (data, expected) = input.data(at).ok()?;
            let permit = input.permit(&access)?;
            if job.result != Output::Waiting
                || verified.is_none()
                || verified != input.originals
                || data != job.input
                || Some(&permit.code) != job.code.as_ref()
            {
                return None;
            }
            let call = permit.route.prepare(&crate::ai::prompt(&expected))?;
            if !self.allowed(&tx, target, self.now(at)).ok()? || !job.current(&self.session) {
                return None;
            }
            Some((expected, call))
        };
        let Some((expected, call)) = prepare() else {
            job.called = false;
            job.result = Output::Program;
            job.save(&tx, key)?;
            return tx.finish();
        };
        drop(tx);
        let start = Instant::now();
        let answer = call();
        let elapsed = start.elapsed().as_millis() as u64;
        let verified = target.verified(&mut store, self, self.now(at))?;
        let tx = store.case_session()?;
        let mut job = Job::load(&tx, key)?.ok_or("Задание недоступно")?;
        job.sent = answer.as_ref().and_then(|a| a.input);
        job.received = answer.as_ref().and_then(|a| a.output);
        job.elapsed_ms = Some(elapsed);
        if job.result == Output::Waiting {
            let now = self.now(at);
            let fresh = target.event(&tx, now)?;
            let access = self.access(&tx);
            let valid = verified.is_some()
                && self.allowed(&tx, target, now)?
                && fresh.is_some_and(|input| {
                    verified == input.originals
                        && input.data(at).is_ok_and(|(data, _)| job.input == data)
                        && input
                            .permit(&access)
                            .is_some_and(|p| Some(p.code) == job.code)
                });
            job.result = if !valid {
                Output::Obsolete
            } else if job.current(&self.session) {
                answer
                    .and_then(|a| a.content)
                    .and_then(|file| expected.order(&file))
                    .map_or(Output::Program, Output::Calendar)
            } else {
                Output::Program
            };
        }
        job.save(&tx, key)?;
        tx.finish()
    }
}

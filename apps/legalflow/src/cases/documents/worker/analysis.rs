//! Только распорядительные страницы проверенного документа. Сетевой вызов
//! не владеет очередью PDF и не останавливает приём следующего письма.
use super::super::text::{Readings, rows};
use super::{Batch, Case, Request, Result, exclusive};
use crate::ai::access::Task;
use crate::ai::reading;
use crate::ai::registry::{Job, Output, hash};
use crate::cases::calendar::Session;
use crate::notifications::owner;
use legalflow_ai::Answer;
use legalflow_matching::pdf::{Document, Text};
use legalflow_pdf::Sections;
use legalflow_storage::{CaseSession, Store};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Instant;

struct Work {
    runtime: Arc<Session>,
    network: bool,
    batch: Batch,
    link: String,
    digest: String,
    key: String,
}

struct Response {
    body: Option<Answer>,
    elapsed_ms: u64,
    pages: Vec<(u32, String)>,
}

fn version(case: &Case, tx: &CaseSession<'_>, sha: &str) -> Result<String> {
    let mut hearings = Vec::new();
    for id in case.hearings(tx)? {
        let (history, _) = tx.hearing(&id)?;
        let hearing = history.hearing();
        hearings.push((
            id.key(),
            hearing.current_order(),
            hearing.order_warning(),
            hearing.status(),
            hearing.revisions().len(),
        ));
    }
    hash((
        case.profile.key(),
        &case.profile.number,
        &case.profile.court,
        &case.profile.stage,
        case.archive.section(&case.profile.proceeding_id),
        &case.client,
        case.mode,
        case.archive.generation,
        case.archive.pdf_owners().get(sha),
        sha,
        hearings,
    ))
}

// Задание, которое должна закончить программа, и карточку меняем одной
// транзакцией. Повторное чтение с диска не повторяет сетевое обращение.
pub(super) fn record_local(tx: &CaseSession<'_>, case: &Case, results: &Readings) -> Result<()> {
    let proceeding = case.profile.key();
    for (sha, ready) in results.local() {
        let key = hash(("document", &proceeding, sha))?;
        if let Some(mut job) = Job::load(tx, &key)?
            && matches!(
                job.result,
                Output::Queued | Output::Waiting | Output::LocalPending
            )
        {
            job.result = if ready {
                Output::Program
            } else {
                Output::LocalPending
            };
            job.save(tx, &key)?;
        }
    }
    Ok(())
}

pub(super) fn schedule(
    req: &Request,
    store: &mut Store,
    batch: &Batch,
    snapshot: &Case,
    sha: &str,
    bytes: &[u8],
) -> Result<bool> {
    let Some(runtime) = &req.chat.runtime else {
        return Ok(false);
    };
    let tx = store.case_session()?;
    let proceeding = snapshot.profile.key();
    let key = hash(("document", &proceeding, sha))?;
    let old = Job::load(&tx, &key)?;
    if let Some(job) = &old {
        match job.result {
            Output::Waiting if job.current(&runtime.session) => return Ok(true),
            Output::Queued | Output::Waiting => (),
            _ => return Ok(false),
        }
    }
    let access = runtime.access(&tx);
    let permit = access.as_ref().and_then(|a| {
        a.permit(Task::Document, &proceeding, &[sha.to_owned()])
            .ok()
    });
    let Some(permit) = permit else {
        return Ok(false);
    };
    let input = version(snapshot, &tx, sha)?;
    let mut job = if let Some(job) = old {
        if !job.current(&runtime.session)
            || job.input != input
            || job.code.as_ref() != Some(&permit.code)
        {
            return Ok(false);
        }
        job
    } else {
        let mut job = Job::new(
            "Разбор акта",
            input,
            req.as_of,
            runtime.session.clone(),
            permit.route.timeout_ms,
        );
        job.code = Some(permit.code);
        job
    };
    let Some(guard) = runtime.reserve() else {
        runtime.queued.store(true, Ordering::Relaxed);
        job.result = Output::Queued;
        job.save(&tx, &key)?;
        tx.finish()?;
        return Ok(true);
    };
    job.result = Output::Waiting;
    job.save(&tx, &key)?;
    tx.finish()?;
    let work = Work {
        runtime: runtime.clone(),
        network: req.chat.network,
        batch: batch.clone(),
        link: req.query.clone(),
        key,
        digest: sha.into(),
    };
    let data = bytes.to_vec();
    let worker = std::thread::Builder::new().spawn(move || {
        let _guard = guard;
        if work.process(&data).is_err() {
            work.runtime.queued.store(true, Ordering::Relaxed);
            eprintln!("Проверьте результат чтения судебного акта.");
        }
    });
    Ok(worker.is_ok())
}

impl Work {
    fn request(&self, job: &Job) -> Result<Request> {
        let now = self.runtime.now(job.at);
        let mut req = Request::settings(&self.runtime.source, now, None)?;
        req.query.clone_from(&self.link);
        req.chat.network = self.network;
        req.intake_only = true;
        Ok(req)
    }

    fn bound(&self, case: &Case, header: &Text) -> bool {
        let owners = case.archive.pdf_owners();
        let Some(events) = owners.get(&self.digest) else {
            return false;
        };
        let Some(event) = events.first() else {
            return false;
        };
        let mut received = None;
        for doc in &case.archive.entries {
            if &doc.event != event {
                continue;
            }
            if let Some(file) = &doc.file {
                if file.sha256 != self.digest {
                    return false;
                }
                if doc.error.is_none() && doc.folder.is_some() {
                    received = received.or(doc.received_at);
                }
            }
        }
        let Some(received_at) = received else {
            return false;
        };
        let profile = &case.profile;
        let key = profile.key();
        let document = Document {
            case_key: &key,
            section: case.archive.section(&profile.proceeding_id),
            stage: &profile.stage,
            event,
            digest: &self.digest,
            events,
            received_at,
        };
        document
            .verify_instruction(
                header,
                &rows(&case.kad, &case.mail, event),
                &profile.number,
                &profile.court,
            )
            .is_ok()
    }

    fn valid(&self, tx: &CaseSession<'_>, case: &Case, job: &Job, header: &Text) -> Result<bool> {
        Ok(job.result == Output::Waiting
            && job.current(&self.runtime.session)
            && !self.runtime.stop.load(Ordering::Relaxed)
            && case.mode.is_some()
            && self.bound(case, header)
            && job.input == version(case, tx, &self.digest)?
            && owner(tx, &self.request(job)?.chat)?.is_some())
    }

    fn disk(&self, db: &mut Store) -> Result<bool> {
        let tx = db.case_session()?;
        let case = self.batch.current(&tx, &self.link)?;
        tx.finish()?;
        Ok(case.is_some_and(|c| c.archive.unchanged(std::slice::from_ref(&self.digest))))
    }

    fn ask(&self, db: &mut Store, source: Sections) -> Result<Option<Response>> {
        let tx = db.case_session()?;
        let mut job = Job::load(&tx, &self.key)?.ok_or("Нет задания")?;
        let Some(case) = self.batch.current(&tx, &self.link)? else {
            return Ok(None);
        };
        if job.called || !self.valid(&tx, &case, &job, &source.header)? {
            return Ok(None);
        }
        job.called = true;
        job.save(&tx, &self.key)?;
        tx.finish()?;

        let prompt = reading::prompt(&source.pages);
        if !self.disk(db)? {
            return Ok(None);
        }
        let tx = db.case_session()?;
        let Some(case) = self.batch.current(&tx, &self.link)? else {
            return Ok(None);
        };
        let job = Job::load(&tx, &self.key)?.ok_or("Нет задания")?;
        if !self.valid(&tx, &case, &job, &source.header)? {
            return Ok(None);
        }
        let Some(access) = self.runtime.access(&tx) else {
            return Ok(None);
        };
        let Ok(permit) = access.permit(
            Task::Document,
            &case.profile.key(),
            std::slice::from_ref(&self.digest),
        ) else {
            return Ok(None);
        };
        if job.code.as_ref() != Some(&permit.code) {
            return Ok(None);
        }
        let Some(call) = permit.route.prepare(&prompt) else {
            return Ok(None);
        };
        if !job.current(&self.runtime.session) || self.runtime.stop.load(Ordering::Relaxed) {
            return Ok(None);
        }
        drop(tx);
        let start = Instant::now();
        let body = call();
        Ok(Some(Response {
            body,
            elapsed_ms: start.elapsed().as_millis() as u64,
            pages: source.pages,
        }))
    }

    fn process(&self, data: &[u8]) -> Result<()> {
        let mut db = Store::open(&self.runtime.db)?;
        let mut response = None;
        let local = legalflow_pdf::read_with(
            data,
            Some(&mut |source| {
                response = self.ask(&mut db, source).ok().flatten();
            }),
        );
        let candidate = response.as_ref().and_then(|r| {
            let answer = r.body.as_ref()?.content.as_deref()?;
            reading::interpret(&r.pages, answer, local.as_ref().ok()?)
        });
        let _lock = exclusive(&self.runtime.db, true)?;
        let safe = self.disk(&mut db)?;
        let tx = db.case_session()?;
        let mut job = Job::load(&tx, &self.key)?.ok_or("Нет задания")?;
        job.called = response.is_some();
        if let Some(r) = response {
            job.elapsed_ms = Some(r.elapsed_ms);
            job.sent = r.body.as_ref().and_then(|a| a.input);
            job.received = r.body.as_ref().and_then(|a| a.output);
        }
        if job.result != Output::Waiting {
            job.save(&tx, &self.key)?;
            return tx.finish();
        }
        let Some(mut current) = self.batch.current(&tx, &self.link)?.filter(|_| safe) else {
            self.runtime.queued.store(true, Ordering::Relaxed);
            job.result = Output::Obsolete;
            job.save(&tx, &self.key)?;
            return tx.finish();
        };
        let mut req = self.request(&job)?;
        req.as_of = current.as_of(req.as_of);
        let accepted = candidate.filter(|text| {
            self.valid(&tx, &current, &job, text).unwrap_or(false)
                && self.runtime.access(&tx).is_some_and(|a| {
                    a.permit(
                        Task::Document,
                        &current.profile.key(),
                        std::slice::from_ref(&self.digest),
                    )
                    .is_ok_and(|p| Some(p.code) == job.code)
                })
        });
        let parsed = if let Some(verified) = accepted {
            job.result = Output::Document;
            Ok(verified)
        } else {
            job.result = if local.is_ok() {
                Output::Program
            } else {
                Output::LocalPending
            };
            local
        };
        // Письмо, второй источник, правка или отмена могли поступить в ходе
        // запроса. Применяем текст заново к текущей истории в общей очереди.
        let readings = Readings::single(self.digest.clone(), parsed);
        let count = current.archive.entries.len();
        current.archive.attach(readings, count);
        current.reconcile_pdfs(&tx, &req)?;
        current.put(&tx)?;
        current.finish_files(&tx, &req)?;
        job.save(&tx, &self.key)?;
        tx.finish()
    }
}

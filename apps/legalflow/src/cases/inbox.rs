//! Проверенные письма сопоставляем только с сохранёнными производствами.
//! Одна проверка ящика даёт одну накопительную страницу для каждого дела.
use super::history::{Event, Instance, Session};
use super::{Action, Case, Page, Receipt, Request, Result, Source, Store};
use legalflow_hearings::Decision;
use legalflow_mail::{Change, Mailbox, Notice, UNAVAILABLE};
use legalflow_storage::CaseSession;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::path::Path;

const REVIEW: &str = "Сверьте производство, реквизиты акта и ссылку на оригинал.";

fn event(notice: &Notice, instance: Option<Instance>) -> Event {
    let hearing = notice.hearing.as_ref().map(|h| Session {
        id: h.session.clone(),
        order: h.order,
        decision: match &h.change {
            Change::Cancelled => Decision::Cancelled {},
            Change::Unclear => Decision::Unclear {},
            Change::Scheduled(local, zone, room) => Decision::Scheduled {
                local: *local,
                zone: zone.clone(),
                room: room.clone(),
            },
        },
        note: None,
        fingerprint: None,
    });
    Event {
        id: notice.event.clone(),
        date: notice.date,
        title: notice.title.clone(),
        published: None,
        document_kind: String::new(),
        pdfs: Vec::new(),
        instance,
        hearing,
    }
}

impl Case {
    fn matches_notice(&self, notice: &Notice) -> bool {
        let p = &self.profile;
        let parties = |mut list: Vec<(String, String)>| {
            for (role, _) in &mut list {
                *role = role.to_lowercase();
            }
            list.sort();
            list
        };
        p.number == notice.number
            && p.court == notice.court
            && p.stage == notice.stage
            && parties(
                p.parties
                    .iter()
                    .map(|p| (p.role.clone(), p.name.clone()))
                    .collect(),
            ) == parties(notice.parties.clone())
    }

    fn mail_page(&self) -> Page {
        let (current, sections) = self.archive.mail_layout();
        Page {
            current,
            inbox: true,
            events: self
                .mail
                .history()
                .iter()
                .map(|s| s.event.clone())
                .collect(),
            sections,
            complete: true,
            error: None,
        }
    }

    fn add_notice(&mut self, page: &mut Page, notice: &Notice) -> Option<()> {
        if notice.proceeding != self.profile.key() {
            return None;
        }
        let instance = match notice.event.split_once(':') {
            Some((id, _)) => {
                if page.current.as_deref() != Some(id) {
                    return None;
                }
                if let Some(h) = &notice.hearing {
                    let suffix = h.session.strip_prefix(id)?.strip_prefix('_')?;
                    if suffix.is_empty() {
                        return None;
                    }
                }
                let section = page.sections.iter().find(|s| s.id == id)?;
                if section.stage != notice.stage || section.court != notice.court {
                    return None;
                }
                Some(section.clone())
            }
            None if !self.archive.has_sections() => None,
            None => return None,
        };
        let new = event(notice, instance);
        let mut known = false;
        let saved = self.kad.history().iter().map(|s| &s.event);
        for old in saved.chain(&page.events).filter(|e| e.id == new.id) {
            if old.date != new.date {
                return None;
            }
            if let (Some(a), Some(b)) = (&old.hearing, &new.hearing)
                && (a.id != b.id || a.order != b.order)
            {
                return None;
            }
        }
        for old in page.events.iter().filter(|e| e.id == new.id) {
            known |= old.hearing == new.hearing || new.hearing.is_none();
        }
        self.archive
            .record_mail(&self.profile, page, &new, notice)?;
        if !known {
            page.events.push(new);
        }
        Some(())
    }

    pub(super) fn mail_events(&self) -> Vec<Value> {
        let mut listed = BTreeSet::new();
        self.mail
            .history()
            .iter()
            .filter(|s| listed.insert(&s.event.id))
            .map(|seen| {
                let event = &seen.event;
                let kad = self.kad.history().iter().find(|s| s.event.id == event.id);
                let mut sources = vec![json!({"source":"Почта", "at":seen.received_at})];
                if let Some(row) = kad {
                    sources.push(json!({"source":"КАД", "at":row.received_at}));
                }
                let variants: Vec<_> = self
                    .mail
                    .history()
                    .iter()
                    .filter(|s| s.event.id == event.id)
                    .filter_map(|s| s.event.hearing.as_ref())
                    .collect();
                json!({"event":event, "sources":sources, "variants":variants})
            })
            .collect()
    }
}

fn active(tx: &CaseSession<'_>) -> Result<Vec<Case>> {
    let mut cases = Vec::new();
    for key in tx.keys()? {
        if let Some(case) = Case::read(tx, &key)?
            && case.mode.is_some()
        {
            cases.push(case);
        }
    }
    Ok(cases)
}

impl Request {
    pub(super) fn inbox(mut self, path: &Path, dir: &Path) -> std::result::Result<String, String> {
        if !self.chat.owner_channel() {
            return Ok(
                json!({"warning":"Нет доступа к почте.", "calls":[], "received":[]}).to_string(),
            );
        }
        let report = self
            .read_mail(path, dir)
            .map_err(|_| "Проверьте учебный ящик, базу и время проверки.")?;
        serde_json::to_string_pretty(&report).map_err(|_| "Не удалось вывести отчёт.".into())
    }

    fn read_mail(&mut self, db: &Path, dir: &Path) -> Result<Value> {
        let root = dir.canonicalize()?;
        let unsafe_path = json!({
            "warning":"Храните учебный ящик отдельно от базы и папок дел.",
            "calls":[], "received":[]
        });
        // Ящик не может быть местом записи даже для служебных файлов.
        let db_dir = std::path::absolute(db)?;
        let parent = db_dir.parent().ok_or("Укажите файл базы.")?;
        if parent.canonicalize()?.starts_with(&root)
            || db.canonicalize().is_ok_and(|path| path.starts_with(&root))
        {
            return Ok(unsafe_path);
        }
        let mut store = Store::open(db)?;
        let tx = store.case_session()?;
        if active(&tx)?.iter().any(|c| c.archive.overlaps(&root)) {
            return Ok(unsafe_path);
        }
        tx.finish()?;
        let mut mailbox = if self.action == Action::Inbox {
            Mailbox::examine(dir, self.as_of)?
        } else {
            Mailbox::retry(dir, self.as_of)?
        };
        let mut received = Vec::new();
        let mut calls = Vec::new();
        let mut review = Vec::new();
        if self.action == Action::Inbox {
            calls.push("Почта");
            self.intake(&mut store, &mut mailbox, &mut received, &mut review)?;
        }
        // Приём зафиксирован. Повтор файла не меняет историю или уведомления.
        let tx = store.case_session()?;
        let cases = active(&tx)?;
        tx.finish()?;
        let mut views = Vec::new();
        for case in cases {
            self.query = case.profile.link();
            let result = self.download(
                db,
                &mut store,
                &mut calls,
                &mut received,
                Some(&mut mailbox),
            );
            let view = result.unwrap_or_else(|_| {
                let mut view = case.view(self.as_of, false);
                view["archive_error"] = json!("Не удалось завершить получение оригиналов.");
                view
            });
            views.push(view);
        }
        received.extend(self.alerts(&mut store)?);
        Ok(json!({
            "cases":views, "calls":calls, "mail_log":mailbox.log, "review":review,
            "received":received,
        }))
    }

    fn route(
        &self,
        cases: &mut [Case],
        pages: &mut [Page],
        notice: &Notice,
        review: &mut Vec<Value>,
    ) -> Result<()> {
        let mut choices = Vec::new();
        for (case, page) in cases.iter_mut().zip(pages) {
            if !case.matches_notice(notice) {
                continue;
            }
            choices.push(self.choose(&case.profile));
            if case.profile.key() == notice.proceeding {
                if case.mail.success().is_some_and(|at| at >= self.as_of) {
                    return Err("Для новых писем укажите более поздний момент проверки.".into());
                }
                if case.add_notice(page, notice).is_some() {
                    return Ok(());
                }
            }
        }
        review.push(json!({
            "uid":notice.uid, "warning":REVIEW, "choices":choices, "number":notice.number,
            "court":notice.court, "event":notice.event, "date":notice.date,
            "title":notice.title, "received_at":notice.received_at
        }));
        Ok(())
    }

    fn intake(
        &self,
        store: &mut Store,
        mailbox: &mut Mailbox,
        received: &mut Vec<Receipt>,
        review: &mut Vec<Value>,
    ) -> Result<()> {
        let tx = store.case_session()?;
        let known: BTreeSet<_> = tx.mail_receipts()?.into_iter().map(|r| r.0).collect();
        tx.finish()?;
        let letters: Vec<_> = mailbox
            .candidates()
            .into_iter()
            .filter(|uid| !known.contains(uid))
            .map(|uid| (uid, mailbox.notices(uid)))
            .collect();
        // Пока читали письма, другой процесс мог принять то же уведомление.
        let tx = store.case_session()?;
        let mut processed = BTreeSet::new();
        for (uid, payload) in tx.mail_receipts()? {
            processed.insert(uid);
            if let Some(json) = payload {
                review.extend(serde_json::from_str::<Vec<Value>>(&json)?);
            }
        }
        let mut cases = active(&tx)?;
        let mut pages: Vec<_> = cases.iter().map(Case::mail_page).collect();
        let mut incomplete = false;
        for (uid, letter) in letters {
            if processed.contains(&uid) {
                continue;
            }
            let first = review.len();
            match letter {
                Err(reason) => {
                    review.push(json!({"uid":uid, "warning":reason}));
                    if reason == UNAVAILABLE {
                        incomplete = true;
                        continue;
                    }
                }
                Ok(notices) => {
                    for notice in notices {
                        self.route(&mut cases, &mut pages, &notice, review)?;
                    }
                }
            }
            let warnings = (review.len() > first)
                .then(|| serde_json::to_string(&review[first..]))
                .transpose()?;
            tx.record_mail(uid, warnings.as_deref())?;
        }
        for (case, page) in cases.iter_mut().zip(pages) {
            let start = received.len();
            let last = case.mail.success();
            if page.events.len() != case.mail.len() {
                let profile = case.profile.clone();
                case.apply_page(&tx, self, &profile, Source::Mail, &page, received)?;
                if incomplete {
                    case.mail.partial_mail(last);
                }
            } else if case.mail.attempted() != Some(self.as_of) {
                let page = if incomplete {
                    Page::failure(UNAVAILABLE)
                } else {
                    page
                };
                case.mail.advance(&page, Source::Mail, self.as_of)?;
            }
            case.put(&tx, self, &received[start..])?;
        }
        tx.finish()
    }
}

//! Проверенные письма сопоставляем только с сохранёнными производствами.
//! Одна проверка ящика даёт одну накопительную страницу для каждого дела.
mod resolve;

use super::{Action, Case, Page, Receipt, Request, Result, Source, Store};
use legalflow_mail::{Filing, Mailbox, Notice, UNAVAILABLE};
use legalflow_storage::CaseSession;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::path::Path;

impl Case {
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
                if let Some(row) = kad.filter(|s| s.review.is_none()) {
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
        let mut results = Vec::new();
        if self.action == Action::Inbox {
            calls.push("Почта");
            self.intake(
                &mut store,
                &mut mailbox,
                &mut received,
                &mut review,
                &mut results,
            )?;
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
            "received":received, "mail_results":results,
        }))
    }

    fn route(
        &self,
        cases: &mut [Case],
        pages: &mut [Page],
        notice: &Notice,
        review: &mut Vec<Value>,
    ) -> Option<Value> {
        let mut choices = Vec::new();
        let mut matches = Vec::new();
        let mut warning = resolve::REVIEW;
        for (index, case) in cases.iter().enumerate() {
            if case.matches_notice(notice) {
                choices.push(self.choose(&case.profile));
                match case.belongs(notice) {
                    Ok(()) => matches.push(index),
                    Err(reason) => warning = reason,
                }
            }
        }
        if let [i] = matches.as_slice() {
            match cases[*i].add_notice(&mut pages[*i], notice) {
                Ok(result) => {
                    return Some(json!({
                        "number":notice.number, "event":notice.event, "result":result
                    }));
                }
                Err(reason) => warning = reason,
            }
        } else if !matches.is_empty() {
            warning = resolve::REVIEW;
        }
        review.push(json!({
            "uid":notice.uid, "warning":warning, "choices":choices, "number":notice.number,
            "court":notice.court, "event":notice.event, "date":notice.date,
            "title":notice.title, "received_at":notice.received_at
        }));
        None
    }

    fn filing(
        &self,
        cases: &mut [Case],
        filing: Filing,
        review: &mut Vec<Value>,
    ) -> Option<Value> {
        let mut matches: Vec<_> = cases
            .iter_mut()
            .filter(|c| {
                let p = &c.profile;
                p.number == filing.number
                    && p.court == filing.court
                    && p.parties.iter().any(|party| party.name == filing.applicant)
            })
            .collect();
        if let [case] = matches.as_mut_slice() {
            let old = case
                .filings
                .iter()
                .find(|f| f.submission == filing.submission);
            if old.is_none_or(|f| {
                f.applicant == filing.applicant
                    && f.document == filing.document
                    && f.date == filing.date
            }) {
                let result = json!({
                    "number":filing.number, "submission":filing.submission, "result":filing.status
                });
                if old.is_none() {
                    case.filings.push(filing);
                }
                return Some(result);
            }
        }
        let choices: Vec<_> = matches.iter().map(|c| self.choose(&c.profile)).collect();
        review.push(json!({
            "uid":filing.uid, "number":filing.number, "choices":choices,
            "warning":"Сверьте производство, заявителя и номер отправления."
        }));
        None
    }

    fn intake(
        &self,
        store: &mut Store,
        mailbox: &mut Mailbox,
        received: &mut Vec<Receipt>,
        review: &mut Vec<Value>,
        results: &mut Vec<Value>,
    ) -> Result<()> {
        let tx = store.case_session()?;
        let known: BTreeSet<_> = tx.mail_receipts()?.into_iter().map(|r| r.0).collect();
        tx.finish()?;
        let letters: Vec<_> = mailbox
            .candidates()
            .into_iter()
            .filter(|uid| !known.contains(uid))
            .map(|uid| (uid, mailbox.letter(uid)))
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
        // При частичном чтении принятие отдельного акта может быть новее
        // последнего полного успеха по делу. Старый ответ не закрывает UID.
        if letters.iter().any(|(id, _)| !processed.contains(id))
            && cases.iter().any(|c| c.mail.attempted() >= Some(self.as_of))
        {
            review.push(json!({"warning":"Повторите приём писем с более поздним временем."}));
            return tx.finish();
        }
        let mut pages: Vec<_> = cases.iter().map(Case::mail_page).collect();
        let mut incomplete = false;
        for (uid, letter) in letters {
            if processed.contains(&uid) {
                continue;
            }
            let first = review.len();
            let mut accepted = Vec::new();
            match letter {
                Err(reason) => {
                    review.push(json!({"uid":uid, "warning":reason}));
                    if reason == UNAVAILABLE {
                        incomplete = true;
                        results.push(json!({"uid":uid,"status":"Чтение прервано"}));
                        continue;
                    }
                }
                Ok(letter) => {
                    for warning in letter.warnings {
                        review.push(json!({
                            "uid":uid, "number":warning.number,
                            "row":warning.row, "warning":warning.reason
                        }));
                    }
                    for notice in letter.notices {
                        accepted.extend(self.route(&mut cases, &mut pages, &notice, review));
                    }
                    if let Some(filing) = letter.filing {
                        accepted.extend(self.filing(&mut cases, filing, review));
                    }
                }
            }
            let status = if first == review.len() {
                "Полностью"
            } else if accepted.is_empty() {
                "На сверке"
            } else {
                "Частично"
            };
            results.push(json!({"uid":uid,"status":status,"accepted":accepted}));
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

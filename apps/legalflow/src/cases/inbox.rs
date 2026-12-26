//! Проверенные письма сопоставляем только с сохранёнными производствами.
//! Одна проверка ящика даёт одну накопительную страницу для каждого дела.
mod batch;
pub(super) mod questions;
mod resolve;
#[cfg(test)]
mod tests;

use super::{Action, Case, Page, Request, Result, Source, Store};
use batch::{Item, Outcome};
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

pub(super) fn separate(db: &Path, root: &Path) -> Result<bool> {
    // Ящик не может быть местом записи даже для служебных файлов.
    let db_dir = std::path::absolute(db)?;
    let parent = db_dir.parent().ok_or("Укажите файл базы.")?;
    Ok(!parent.canonicalize()?.starts_with(root)
        && !db.canonicalize().is_ok_and(|path| path.starts_with(root)))
}

pub(super) fn overlaps_archive(tx: &CaseSession<'_>, root: &Path) -> Result<bool> {
    Ok(active(tx)?.iter().any(|c| c.archive.overlaps(root)))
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

    pub(super) fn read_mail(&mut self, db: &Path, dir: &Path) -> Result<Value> {
        let root = dir.canonicalize()?;
        let unsafe_path = json!({
            "warning":"Храните учебный ящик отдельно от базы и папок дел.",
            "calls":[], "received":[]
        });
        if !separate(db, &root)? {
            return Ok(unsafe_path);
        }
        let mut store = Store::open(db)?;
        if !self.intake_only && !self.can_view(&mut store) {
            return Ok(super::denied());
        }
        let tx = store.case_session()?;
        if !self.chat.can_collect(&tx)? {
            return Ok(super::denied());
        }
        if overlaps_archive(&tx, &root)? {
            return Ok(unsafe_path);
        }
        // Другой процесс может впервые принять почту, пока повтор ждёт
        // освобождения архива. До привязки не начинаем ни поиск, ни загрузку.
        if self.action == Action::MailFiles && tx.mailbox_stamp()?.is_none() {
            return Ok(json!({
                "warning":"Сначала выполните первый приём почты.",
                "calls":[], "received":[]
            }));
        }
        let settings = std::env::var_os("LEGALFLOW_IMAP_CONFIG");
        let imap = settings.as_deref().map(Path::new);
        if let Some(path) = imap {
            let config = path.canonicalize()?;
            if !path.is_absolute()
                || config.starts_with(&root)
                || config == db.canonicalize()?
                || overlaps_archive(&tx, &config)?
            {
                return Ok(unsafe_path);
            }
        }
        tx.finish()?;
        let mut mailbox = if let Some(path) = imap {
            Mailbox::imap(dir, path, self.as_of)?
        } else if self.action == Action::Inbox {
            Mailbox::examine(dir, self.as_of)?
        } else {
            Mailbox::retry(dir, self.as_of)?
        };
        let tx = store.case_session()?;
        if !self.chat.can_collect(&tx)? {
            return Ok(super::denied());
        }
        let binding = if self.action == Action::Inbox {
            tx.bind_mailbox(mailbox.stamp())
        } else {
            tx.check_mailbox(mailbox.stamp())
        };
        if binding.is_err() {
            return Ok(json!({
                "warning":"Не удалось подтвердить ящик и нумерацию писем. Нужна сверка.",
                "calls":[], "received":[]
            }));
        }
        tx.finish()?;
        let mut received = Vec::new();
        let mut calls = Vec::new();
        let mut review = Vec::new();
        let mut results = Vec::new();
        let mut complete = false;
        if self.action == Action::Inbox {
            calls.push("Почта");
            complete = self.intake(&mut store, &mut mailbox, &mut review, &mut results)?;
        }
        // Приём зафиксирован. Теперь можно прочитать оригиналы вне транзакции.
        let tx = store.case_session()?;
        let cases = active(&tx)?;
        tx.finish()?;
        let mut views = Vec::new();
        for case in cases {
            self.query = case.profile.link();
            let view = self.download(
                db,
                &mut store,
                &mut calls,
                &mut received,
                Some(&mut mailbox),
            );
            // Другое дело могло уже подтвердить выдачу. Сохраняем ответ
            // по нему, а для сбойной карточки показываем последнюю запись.
            let view = view.unwrap_or_else(|_| {
                let mut view = self
                    .saved_view(&mut store)
                    .unwrap_or_else(|_| json!({"link":self.query}));
                view["archive_error"] = json!("Не удалось завершить получение оригиналов.");
                view
            });
            case.clarify(&mut review, &view);
            views.push(view);
        }
        if !self.intake_only {
            match self.alerts(&mut store) {
                Ok(alerts) => received.extend(alerts),
                Err(_) => review.push(json!({"warning":"Проверьте журнал предупреждений КАД."})),
            }
        }
        if !self.can_view(&mut store) {
            return Ok(super::denied());
        }
        Ok(json!({
            "service_delivery":super::delivery::service_history(&mut store)?,
            "cases":views, "calls":calls, "mail_log":mailbox.log, "review":review,
            "received":received, "mail_results":results, "mail_complete":complete,
        }))
    }

    fn saved_view(&self, store: &mut Store) -> Result<Value> {
        let tx = store.case_session()?;
        let case = Case::read(&tx, &self.query)?.ok_or("Дело недоступно.")?;
        case.view(&tx, self.as_of, false)
    }

    fn locate(&self, cases: &[Case], notice: &Notice, review: &mut Vec<Value>) -> Option<usize> {
        let mut choices = Vec::new();
        let mut matches = Vec::new();
        let mut warning = resolve::Problem::Card;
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
            return Some(*i);
        } else if !matches.is_empty() {
            warning = resolve::Problem::Card;
        }
        review.push(batch::warning(notice, warning.message(), choices));
        None
    }

    fn filing(&self, cases: &mut [Case], filing: Filing, review: &mut Vec<Value>) -> Option<Value> {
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
        review: &mut Vec<Value>,
        results: &mut Vec<Value>,
    ) -> Result<bool> {
        let tx = store.case_session()?;
        tx.bind_mailbox(mailbox.stamp())?;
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
        if !self.chat.can_collect(&tx)? {
            return Err("Доступ к почте отозван.".into());
        }
        tx.check_mailbox(mailbox.stamp())?;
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
            tx.finish()?;
            return Ok(false);
        }
        let mut queues: Vec<Vec<Item>> = cases.iter().map(|_| Vec::new()).collect();
        let mut outcomes = Vec::new();
        let mut incomplete = false;
        for (uid, letter) in letters {
            if processed.contains(&uid) {
                continue;
            }
            let mut outcome = Outcome::new(uid);
            match letter {
                Err(reason) => {
                    outcome.warnings.push(json!({"uid":uid, "warning":reason}));
                    if reason == UNAVAILABLE {
                        incomplete = true;
                        outcome.interrupted = true;
                    }
                }
                Ok(letter) => {
                    for warning in letter.warnings {
                        outcome.warnings.push(json!({
                            "uid":uid, "number":warning.number,
                            "row":warning.row, "warning":warning.reason
                        }));
                    }
                    let notices = letter.notices.into_iter().map(|n| (n, None));
                    let disputed = letter.disputed.into_iter().map(|(n, why)| (n, Some(why)));
                    for (notice, disputed) in notices.chain(disputed) {
                        if let Some(index) = self.locate(&cases, &notice, &mut outcome.warnings) {
                            queues[index].push(Item {
                                letter: outcomes.len(),
                                notice,
                                disputed,
                            });
                        }
                    }
                    if let Some(filing) = letter.filing {
                        let status = self.filing(&mut cases, filing, &mut outcome.warnings);
                        outcome.accepted.extend(status);
                    }
                }
            }
            outcomes.push(outcome);
        }
        for (case, items) in cases.iter_mut().zip(queues) {
            let last = case.mail.success();
            let mut page = case.mail_page();
            let before = case.mail_questions.len();
            let batch = case.prepare(&tx, self, &mut page, items, &mut outcomes)?;
            if page.events.len() != case.mail.len() || before != case.mail_questions.len() {
                let profile = case.profile.clone();
                case.apply_page(&tx, self, &profile, Source::Mail, &page)?;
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
            batch.report(&tx, case, &mut outcomes)?;
            case.put(&tx)?;
        }
        for outcome in outcomes {
            outcome.save(&tx, results, review)?;
        }
        tx.finish()?;
        Ok(!incomplete)
    }
}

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
        let mut sections = Vec::new();
        for id in self.archive.sections() {
            let section = self
                .kad
                .history()
                .iter()
                .filter_map(|s| s.event.instance.as_ref())
                .find(|group| group.id == *id);
            let Some(section) = section else {
                break;
            };
            sections.push(section.clone());
        }
        Page {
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
                let section = page.sections.iter().find(|s| s.id == id)?;
                if section.stage != notice.stage || section.court != notice.court {
                    return None;
                }
                Some(section.clone())
            }
            None if self.archive.sections().is_empty() => None,
            None => return None,
        };
        let new = event(notice, instance);
        if let Some(old) = self.kad.history().iter().find(|s| s.event.id == new.id) {
            let binding = |e: &Event| e.hearing.as_ref().map(|h| (h.id.clone(), h.order));
            if old.event.date != new.date || binding(&old.event) != binding(&new) {
                return None;
            }
        }
        let known = page.events.iter().find(|e| e.id == new.id);
        if let Some(old) = known
            && (old.date != new.date || old.hearing != new.hearing)
        {
            return None;
        }
        self.archive
            .record_mail(&self.profile, page, &new, notice)?;
        if known.is_none() {
            page.events.push(new);
        }
        Some(())
    }

    pub(super) fn mail_events(&self) -> Vec<Value> {
        self.mail
            .history()
            .iter()
            .map(|seen| {
                let event = &seen.event;
                let kad = self.kad.history().iter().find(|s| s.event.id == event.id);
                let mut sources = vec![json!({"source":"Почта", "at":seen.received_at})];
                if let Some(row) = kad {
                    sources.push(json!({"source":"КАД", "at":row.received_at}));
                }
                json!({"event":event, "sources":sources})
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
        let mut store = Store::open(db)?;
        let mut mailbox = Mailbox::examine(dir, self.as_of)?;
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
            let view = self.download(
                db,
                &mut store,
                &mut calls,
                &mut received,
                Some(&mut mailbox),
            )?;
            views.push(view);
        }
        received.extend(self.alerts(&mut store)?);
        Ok(json!({
            "cases":views, "calls":calls, "mail_log":mailbox.log, "review":review,
            "received":received,
        }))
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
            .map(|uid| (uid, mailbox.notice(uid)))
            .collect();
        // Пока читали письма, другой процесс мог принять то же уведомление.
        let tx = store.case_session()?;
        let mut processed = BTreeSet::new();
        for (uid, payload) in tx.mail_receipts()? {
            processed.insert(uid);
            if let Some(json) = payload {
                review.push(serde_json::from_str(&json)?);
            }
        }
        let mut cases = active(&tx)?;
        let mut pages: Vec<_> = cases.iter().map(Case::mail_page).collect();
        let mut incomplete = false;
        for (uid, letter) in letters {
            if processed.contains(&uid) {
                continue;
            }
            let warning = match letter {
                Err(reason) => {
                    incomplete |= reason == UNAVAILABLE;
                    json!({"uid":uid, "warning":reason})
                }
                Ok(notice) => {
                    let mut choices = Vec::new();
                    let mut selected = None;
                    for (index, case) in cases.iter().enumerate() {
                        if case.matches_notice(&notice) {
                            choices.push(self.choose(&case.profile));
                            if case.profile.key() == notice.proceeding {
                                selected = Some(index);
                            }
                        }
                    }
                    if let Some(i) = selected {
                        if cases[i].mail.success().is_some_and(|at| at >= self.as_of) {
                            return Err(
                                "Для новых писем укажите более поздний момент проверки.".into()
                            );
                        }
                        if cases[i].add_notice(&mut pages[i], &notice).is_some() {
                            tx.record_mail(uid, None)?;
                            continue;
                        }
                    }
                    json!({"uid":uid, "warning":REVIEW, "notice":notice, "choices":choices})
                }
            };
            if warning["warning"] != UNAVAILABLE {
                tx.record_mail(uid, Some(&warning.to_string()))?;
            }
            review.push(warning);
        }
        for (case, page) in cases.iter_mut().zip(pages) {
            let start = received.len();
            if page.events.len() != case.mail.len() {
                let profile = case.profile.clone();
                case.apply_page(&tx, self, &profile, Source::Mail, &page, received)?;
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

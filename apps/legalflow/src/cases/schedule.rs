//! Один шаг учебных часов. До и после чтения сверяем состояние дела.
use super::{Card, Case, Failure, Mode, Page, Request, Result};
use chrono::{DateTime, SecondsFormat, Utc};
use legalflow_hearings::Source;
use legalflow_storage::{CaseSession, Store};
use serde::Deserialize;
use serde_json::{Value, json};

pub(super) fn rounds(now: DateTime<Utc>) -> Result<(DateTime<Utc>, DateTime<Utc>)> {
    // Москва в период пилота - UTC+03:00. Все три обхода в те же сутки UTC.
    let day = now.date_naive();
    let [morning, noon, evening] =
        [(3, 30), (9, 0), (15, 0)].map(|(h, m)| day.and_hms_opt(h, m, 0).unwrap().and_utc());
    let day = chrono::Days::new(1);
    let error = "Не удалось определить день обхода";
    if now < morning {
        Ok((evening.checked_sub_days(day).ok_or(error)?, morning))
    } else if now < noon {
        Ok((morning, noon))
    } else if now < evening {
        Ok((noon, evening))
    } else {
        Ok((evening, morning.checked_add_days(day).ok_or(error)?))
    }
}

pub(super) fn latest_round(now: DateTime<Utc>) -> Result<DateTime<Utc>> {
    Ok(rounds(now)?.0)
}

pub(super) fn stamp(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(SecondsFormat::AutoSi, true)
}

impl Request {
    pub(super) fn paused_view(&self, tx: CaseSession<'_>, saved: Option<Case>) -> Result<Value> {
        let since = tx.paused_since()?;
        let warning = self.pause_notice(&tx)?;
        let mut view = json!({"warning": warning, "paused_since": since});
        if let Some(mut case) = self.selected(&tx, saved)? {
            case.mode = Some(Mode::Monitor);
            case.kad.start(self.as_of);
            case.add_plan(&tx, self.as_of, &mut view)?;
            case.put(&tx)?;
            view["warning"] = json!(self.pause_notice(&tx)?);
            tx.finish()?;
            view["mode"] = json!(case.mode);
            view["link"] = json!(case.profile.link());
            view["client"] = json!(case.client);
            view["generation"] = json!(case.archive.generation);
        } else {
            if let Some(case) = Case::read(&tx, &self.query)? {
                case.add_plan(&tx, self.as_of, &mut view)?;
            }
            tx.finish()?;
        }
        Ok(view)
    }

    pub(super) fn sweep(
        &self,
        db: &std::path::Path,
        store: &mut Store,
        calls: &mut Vec<String>,
        restored: &mut Vec<Value>,
        mut stopping: impl FnMut() -> bool,
    ) -> Result<()> {
        let round = latest_round(self.as_of)?;
        self.check_access(db, store, calls, restored)?;
        let tx = store.case_session()?;
        let keys = tx.keys()?;
        tx.finish()?;
        for link in &keys {
            if stopping() {
                break;
            }
            let mut tx = store.case_session()?;
            if tx.paused_since()?.is_some() {
                break;
            }
            let Some(mut case) = Case::read(&tx, link)? else {
                continue;
            };
            if !case.behind(round)
                || case.kad.attempted() == Some(self.as_of)
                || case.early_first_page(self.as_of)
            {
                continue;
            }
            calls.push(link.clone());
            let raw = if self.pages.is_some() {
                tx.finish()?;
                let reply = self.lookup(store, link)?;
                tx = store.case_session()?;
                if tx.paused_since()?.is_some() {
                    break;
                }
                reply
            } else {
                self.supplied(link, Source::Kad)
            };
            if let Err(Failure::Confirmation(block)) = raw {
                if self.pause(&tx, link, None, &block)? {
                    tx.finish()?;
                    break;
                }
                continue;
            }
            if self.pages.is_some() {
                let Some(current) = Case::read(&tx, link)? else {
                    continue;
                };
                if !current.behind(round)
                    || current.kad.attempted() == Some(self.as_of)
                    || current.early_first_page(self.as_of)
                {
                    continue;
                }
                case = current;
            }
            let matches = match raw {
                Ok(rows) => rows,
                Err(Failure::Unavailable(reason)) => {
                    self.failed(tx, Some(case), reason)?;
                    continue;
                }
                Err(Failure::Confirmation(_)) => unreachable!(),
            };
            match case.read_card(&tx, self, &matches) {
                Ok(()) => case.save(tx)?,
                Err(error) if legalflow_storage::is_database_error(&*error) => return Err(error),
                Err(_) => {
                    // Отбрасываем и частичные изменения заседаний, и подготовленные сообщения.
                    drop(tx);
                    let tx = store.case_session()?;
                    if let Some(mut saved) = Case::read(&tx, link)?
                        && saved.behind(round)
                        && saved.kad.attempted() < Some(self.as_of)
                    {
                        let failure = Page::failure("карточка не принята, требуется сверка");
                        saved.kad.advance(&failure, Source::Kad, self.as_of)?;
                        saved.save(tx)?;
                    }
                }
            }
        }

        Ok(())
    }

    pub(super) fn status(&self, store: &mut Store, include_mail: bool) -> Result<Value> {
        let (round, next) = rounds(self.as_of)?;
        let tx = store.case_session()?;
        let paused = tx.paused_since()?;
        let mut cases = Vec::new();
        let mut remaining = 0;
        let warning = self.pause_notice(&tx)?;
        for link in tx.keys()? {
            if let Some(case) = Case::read(&tx, &link)?
                && (case.mode == Some(Mode::Monitor) || include_mail && case.mode.is_some())
            {
                remaining += usize::from(case.kad_gap(round));
                let mut view = case.view(&tx, self.as_of, case.behind(round))?;
                if view["gap"].is_object() && paused.is_some() {
                    view["pause"] = json!(warning);
                }
                cases.push(view);
            }
        }
        let recovery = super::recovery::Recovery::load(&tx)?.map(|r| r.status(remaining));
        let alerts: Vec<_> = tx
            .pauses()?
            .into_iter()
            .map(|p| json!({"started": p.started, "text": p.text, "resumed": p.resumed}))
            .collect();
        tx.finish()?;
        Ok(json!({
            "round":round, "next_round":next, "cases":cases,
            "pause":paused.as_ref().map(|_| warning),
            "paused_since":paused, "alerts":alerts, "recovery":recovery,
        }))
    }

    pub(super) fn schedule(
        &self,
        db: &std::path::Path,
        store: &mut Store,
        guard: Option<std::fs::File>,
    ) -> Result<Value> {
        let mut calls = Vec::new();
        let mut restored = Vec::new();
        self.sweep(db, store, &mut calls, &mut restored, || false)?;
        let mut report = self.status(store, false)?;
        drop(guard);
        let cases = report["cases"].as_array_mut().unwrap();
        let mut received = Vec::new();
        for view in &mut restored {
            if !cases.iter().any(|case| case["link"] == view["link"]) {
                self.dispatch(store, view, &mut received)?;
            }
        }
        for view in cases {
            self.dispatch(store, view, &mut received)?;
        }
        received.extend(self.alerts(store)?);
        report["calls"] = json!(calls);
        report["received"] = json!(received);
        Ok(report)
    }
}

impl Case {
    pub(super) fn kad_gap(&self, round: DateTime<Utc>) -> bool {
        self.mode == Some(Mode::Monitor) && self.missing(self.behind(round))
    }

    pub(super) fn behind(&self, round: DateTime<Utc>) -> bool {
        self.mode == Some(Mode::Monitor) && self.kad.success() < Some(round)
    }

    pub(super) fn read_card(
        &mut self,
        tx: &CaseSession<'_>,
        req: &Request,
        matches: &[Value],
    ) -> Result<()> {
        let [raw] = matches else {
            return Err("Нет однозначного ответа по карточке".into());
        };
        let card = Card::deserialize(raw)?;
        card.profile.validate()?;
        if !self.profile.same_case(&card.profile) {
            return Err("Реквизиты карточки требуют сверки".into());
        }
        self.process_page(tx, req, &card, Source::Kad)
    }
}

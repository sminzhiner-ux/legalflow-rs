//! Один шаг учебных часов. До и после чтения сверяем состояние дела.
use super::{Action, Card, Case, Failure, Mode, Page, Receipt, Request, Result};
use chrono::{DateTime, SecondsFormat, Utc};
use legalflow_hearings::Source;
use legalflow_storage::{CaseSession, Store};
use serde::Deserialize;
use serde_json::{Value, json};

pub(super) const PAUSED: &str =
    "КАД запросил подтверждение. Проверки КАД приостановлены. Восстановите доступ. Почта работает.";

fn latest_round(now: DateTime<Utc>) -> Result<DateTime<Utc>> {
    // Москва в период пилота - UTC+03:00. Все три обхода в те же сутки UTC.
    let day = now.date_naive();
    for (hour, minute) in [(15, 0), (9, 0), (3, 30)] {
        let start = day.and_hms_opt(hour, minute, 0).unwrap().and_utc();
        if now >= start {
            return Ok(start);
        }
    }
    let yesterday = day.pred_opt().ok_or("Не удалось определить день обхода")?;
    Ok(yesterday.and_hms_opt(15, 0, 0).unwrap().and_utc())
}

fn stamp(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(SecondsFormat::AutoSi, true)
}

impl Request {
    pub(super) fn pause(&self, tx: &CaseSession<'_>, received: &mut Vec<Receipt>) -> Result<bool> {
        let last = tx.pauses()?.pop();
        if let Some(end) = last.and_then(|p| p.resumed)
            && self.as_of < end.parse::<DateTime<Utc>>()?
        {
            return Ok(false);
        }
        tx.pause(&stamp(self.as_of), PAUSED)?;
        received.push(self.receipt(PAUSED.into(), Vec::new()));
        Ok(true)
    }

    pub(super) fn paused_view(&self, tx: CaseSession<'_>, saved: Option<Case>) -> Result<Value> {
        let since = tx.paused_since()?;
        let mut view = json!({"warning": PAUSED, "paused_since": since});
        // Выбор возможен только для ранее сохранённого производства с клиентом.
        let by_link = super::valid_link(&self.query);
        let selected = match self.action {
            Action::Monitor => saved,
            Action::Open if by_link && self.mode == Some(Mode::Monitor) => {
                Case::read(&tx, &self.query)?.filter(|case| case.mode.is_none())
            }
            _ => None,
        };
        if let Some(mut case) = selected {
            case.mode = Some(Mode::Monitor);
            case.kad.start(self.as_of);
            case.save(tx, self, &[])?;
            view["mode"] = json!(case.mode);
        } else {
            tx.finish()?;
        }
        Ok(view)
    }

    pub(super) fn schedule(&self, store: &mut Store) -> Result<Value> {
        let round = latest_round(self.as_of)?;
        let tx = store.case_session()?;
        if let Some(start) = self.restore
            && self.as_of > start
            && tx.paused_since()? == Some(stamp(start))
        {
            tx.resume(&stamp(start), &stamp(self.as_of))?;
        }
        let keys = tx.keys()?;
        tx.finish()?;
        let mut calls = Vec::new();
        let mut received = Vec::new();
        for link in &keys {
            let mut tx = store.case_session()?;
            if tx.paused_since()?.is_some() {
                break;
            }
            let Some(mut case) = Case::read(&tx, link)? else {
                continue;
            };
            if !case.behind(round) || case.kad.attempted() == Some(self.as_of) {
                continue;
            }
            calls.push(link);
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
            if let Err(Failure::Confirmation) = raw {
                if self.pause(&tx, &mut received)? {
                    tx.finish()?;
                    break;
                }
                continue;
            }
            if self.pages.is_some() {
                let Some(current) = Case::read(&tx, link)? else {
                    continue;
                };
                if !current.behind(round) || current.kad.attempted() == Some(self.as_of) {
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
                Err(Failure::Confirmation) => unreachable!(),
            };
            let mut messages = Vec::new();
            match case.read_card(&tx, self, &matches, &mut messages) {
                Ok(()) => {
                    case.save(tx, self, &messages)?;
                    received.extend(messages);
                }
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
                        saved.save(tx, self, &[])?;
                    }
                }
            }
        }

        let tx = store.case_session()?;
        let paused = tx.paused_since()?;
        let mut cases = Vec::new();
        for link in &keys {
            if let Some(case) = Case::read(&tx, link)?
                && case.mode == Some(Mode::Monitor)
            {
                let mut view = case.view();
                if case.behind(round) || case.kad.warning().is_some() {
                    let end = case.kad.attempted().unwrap_or(self.as_of).max(self.as_of);
                    view["gap"] = json!({"from": case.kad.gap_start(), "to": end});
                    if paused.is_some() {
                        view["pause"] = json!(PAUSED);
                    }
                }
                cases.push(view);
            }
        }
        let alerts: Vec<_> = tx
            .pauses()?
            .into_iter()
            .map(|p| json!({"started": p.started, "text": p.text, "resumed": p.resumed}))
            .collect();
        Ok(json!({
            "round": round, "calls": calls, "received": received, "cases": cases,
            "paused_since": paused, "alerts": alerts,
        }))
    }
}

impl Case {
    fn behind(&self, round: DateTime<Utc>) -> bool {
        self.mode == Some(Mode::Monitor) && self.kad.success() < Some(round)
    }

    fn read_card(
        &mut self,
        tx: &CaseSession<'_>,
        req: &Request,
        matches: &[Value],
        messages: &mut Vec<Receipt>,
    ) -> Result<()> {
        let [raw] = matches else {
            return Err("Нет однозначного ответа по карточке".into());
        };
        let card = Card::deserialize(raw)?;
        card.profile.validate()?;
        if !self.profile.same_case(&card.profile) {
            return Err("Реквизиты карточки требуют сверки".into());
        }
        self.process_page(tx, req, &card, Source::Kad, messages)
    }
}

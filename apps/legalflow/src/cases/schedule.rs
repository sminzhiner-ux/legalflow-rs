//! Один шаг учебных часов. Решение о чтении принимаем под блокировкой дела.
use super::{Card, Case, Mode, Page, Receipt, Request, Result};
use chrono::{DateTime, SecondsFormat, Utc};
use legalflow_hearings::Source;
use legalflow_storage::{CaseSession, Store};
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
    pub(super) fn pause(&self, tx: CaseSession<'_>, received: &mut Vec<Receipt>) -> Result<()> {
        tx.pause(&stamp(self.as_of), PAUSED)?;
        tx.finish()?;
        received.push(self.receipt(PAUSED.into(), Vec::new()));
        Ok(())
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
            let tx = store.case_session()?;
            if tx.paused_since()?.is_some() {
                break;
            }
            let Some(mut case) = Case::read(&tx, link)? else {
                continue;
            };
            if !case.behind(round) || case.kad.attempted() >= Some(self.as_of) {
                continue;
            }
            calls.push(link);
            let matches = self.lookup(link)?;
            if matches.iter().any(Card::challenge) {
                self.pause(tx, &mut received)?;
                break;
            }
            let mut messages = Vec::new();
            match case.read_card(&tx, self, &matches, &mut messages) {
                Ok(()) => {
                    case.save(tx, self, &messages)?;
                    received.extend(messages);
                }
                Err(reason) => {
                    // Отбрасываем и частичные изменения заседаний, и подготовленные сообщения.
                    drop(tx);
                    let tx = store.case_session()?;
                    if let Some(mut saved) = Case::read(&tx, link)?
                        && saved.behind(round)
                        && saved.kad.attempted() < Some(self.as_of)
                    {
                        let failure = Page {
                            complete: false,
                            events: Vec::new(),
                            error: Some(reason.into()),
                        };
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
                if case.behind(round) {
                    view["gap"] = json!({"from": case.kad.gap_start(), "to": self.as_of});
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
        matches: &[Card],
        messages: &mut Vec<Receipt>,
    ) -> std::result::Result<(), &'static str> {
        let [card] = matches else {
            return Err("нет однозначного ответа по карточке");
        };
        if card.profile.validate().is_err() || !self.profile.same_case(&card.profile) {
            return Err("реквизиты карточки требуют сверки");
        }
        self.process_page(tx, req, card, Source::Kad, messages)
            .map_err(|_| "не удалось принять историю карточки, требуется сверка")
    }
}

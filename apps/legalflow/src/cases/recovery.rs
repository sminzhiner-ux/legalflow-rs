//! Пауза принадлежит КАД целиком. В журнале хранится адресат проверки,
//! в сообщении владельцу - только причина, этап, время и число пропусков.
use super::schedule::{latest_round, stamp};
use super::{Case, Mode, Page, Receipt, Request, Result, valid_link, valid_number};
use chrono::{DateTime, FixedOffset, TimeDelta, Utc};
use legalflow_hearings::Source;
use legalflow_kad::{Failure, Restriction};
use legalflow_storage::{CaseSession, Store};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::Path;

#[derive(Deserialize, Serialize)]
pub(super) struct Recovery {
    pub query: String,
    pub pdf: Option<usize>,
    stage: String,
    reason: String,
    retry_at: Option<DateTime<Utc>>,
    temporary: bool,
}

fn moscow(at: DateTime<Utc>) -> String {
    at.with_timezone(&FixedOffset::east_opt(10800).unwrap())
        .format("%d.%m.%Y %H:%M:%S МСК")
        .to_string()
}

impl Recovery {
    fn update(&mut self, at: DateTime<Utc>, block: &Restriction) {
        self.stage = block.stage.into();
        self.reason = block.reason.into();
        self.retry_at = block.retry_seconds.map(|seconds| {
            TimeDelta::try_seconds(seconds)
                .and_then(|delta| at.checked_add_signed(delta))
                .unwrap_or(DateTime::<Utc>::MAX_UTC)
        });
        // Временный сбой на повторе не снимает прежнее требование владельцу.
        self.temporary &= block.temporary && self.retry_at.is_some();
    }

    pub(super) fn repeat(
        &mut self,
        tx: &CaseSession<'_>,
        start: &str,
        at: DateTime<Utc>,
        block: &Restriction,
    ) -> Result<()> {
        self.update(at, block);
        tx.set_recovery(start, &serde_json::to_string(self)?)
    }

    fn message(&self, start: DateTime<Utc>, count: usize) -> String {
        let mut text = format!(
            "{}. Этап - {}. {}. КАД на паузе. Осталось проверить дел - {count}. Почта работает.",
            moscow(start),
            self.stage,
            self.reason
        );
        if let Some(time) = self.retry_at {
            text.push_str(&format!(" Ожидание до {}.", moscow(time)));
        }
        text.push_str(if self.temporary {
            " Затем разрешён очередной обход."
        } else {
            " Восстановите доступ и проверьте его."
        });
        text
    }

    pub(super) fn load(tx: &CaseSession<'_>) -> Result<Option<Self>> {
        Ok(tx
            .recovery()?
            .map(|s| serde_json::from_str(&s))
            .transpose()?)
    }

    pub(super) fn status(&self, count: usize) -> Value {
        json!({"stage": self.stage, "reason": self.reason, "retry_at": self.retry_at,
            "remaining": count, "temporary": self.temporary})
    }
}

pub(super) fn warning(tx: &CaseSession<'_>) -> Result<String> {
    Ok(tx
        .pauses()?
        .pop()
        .filter(|p| p.resumed.is_none())
        .map(|p| p.text)
        .unwrap_or_default())
}

impl Request {
    pub(super) fn pause(
        &self,
        tx: &CaseSession<'_>,
        received: &mut Vec<Receipt>,
        query: &str,
        pdf: Option<usize>,
        block: &Restriction,
    ) -> Result<bool> {
        let last = tx.pauses()?.pop();
        if let Some(end) = last.and_then(|p| p.resumed)
            && self.as_of < end.parse::<DateTime<Utc>>()?
        {
            return Ok(false);
        }
        let mut recovery = Recovery {
            query: query.into(),
            pdf,
            stage: String::new(),
            reason: String::new(),
            retry_at: None,
            temporary: true,
        };
        recovery.update(self.as_of, block);
        let round = latest_round(self.as_of)?;
        let mut count = 0;
        for key in tx.keys()? {
            if Case::read(tx, &key)?.is_some_and(|c| c.behind(round)) {
                count += 1;
            }
        }
        let message = recovery.message(self.as_of, count);
        let start = stamp(self.as_of);
        tx.pause(&start, &message)?;
        tx.set_recovery(&start, &serde_json::to_string(&recovery)?)?;
        received.push(self.receipt(message, Vec::new()));
        Ok(true)
    }

    pub(super) fn check_access(
        &self,
        db: &Path,
        store: &mut Store,
        calls: &mut Vec<String>,
        received: &mut Vec<Receipt>,
    ) -> Result<()> {
        let tx = store.case_session()?;
        let Some(start) = tx.paused_since()? else {
            return Ok(());
        };
        let since = start.parse::<DateTime<Utc>>()?;
        let Some(mut target) = Recovery::load(&tx)? else {
            // До версии 13 вид прерванного запроса неизвестен.
            return Ok(());
        };
        if self.as_of <= since || target.retry_at.is_some_and(|time| self.as_of < time) {
            return Ok(());
        }
        if target.temporary {
            tx.resume(&start, &stamp(self.as_of))?;
            return tx.finish();
        }
        if self.restore != Some(since) {
            return Ok(());
        }
        tx.finish()?;
        if let Some(index) = target.pdf {
            if self.check_pdf(db, store, &start, &mut target, index)? {
                calls.push("PDF".into());
            }
            return Ok(());
        }
        if !valid_link(&target.query)
            && !valid_number(&target.query)
            && legalflow_kad::public_id(&target.query).is_none()
        {
            return Ok(());
        }
        calls.push(target.query.clone());
        let raw = if self.pages.is_some() {
            self.lookup(store, &target.query)?
        } else {
            self.supplied(&target.query, Source::Kad)
        };
        let tx = store.case_session()?;
        if tx.paused_since()?.as_deref() != Some(&start) {
            return Ok(());
        }
        let rows = match raw {
            Ok(rows) => rows,
            Err(Failure::Confirmation(block)) => {
                target.repeat(&tx, &start, self.as_of, &block)?;
                return tx.finish();
            }
            Err(Failure::Unavailable(_)) => return Ok(()),
        };
        let [row] = rows.as_slice() else {
            return Ok(());
        };
        if !Page::deserialize(&row["kad"]).is_ok_and(|p| p.complete && p.error.is_none()) {
            return Ok(());
        }
        let mut messages = Vec::new();
        if let Some(mut case) = Case::read(&tx, &target.query)?
            && case.mode == Some(Mode::Monitor)
        {
            if case.early_first_page(self.as_of) {
                return Ok(());
            }
            if let Err(error) = case.read_card(&tx, self, &rows, &mut messages) {
                if legalflow_storage::is_database_error(&*error) {
                    return Err(error);
                }
                return Ok(());
            }
            if case.kad.success() != Some(self.as_of) {
                return Ok(());
            }
            case.put(&tx, self, &messages)?;
        }
        tx.resume(&start, &stamp(self.as_of))?;
        tx.finish()?;
        received.extend(messages);
        Ok(())
    }
}

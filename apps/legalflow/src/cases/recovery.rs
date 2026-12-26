//! Пауза принадлежит КАД целиком. В журнале хранится адресат проверки,
//! в сообщении владельцу - только причина, этап, время и число пропусков.
use super::schedule::{latest_round, stamp};
use super::{Card, Case, Mode, Page, Request, Result, valid_link, valid_number};
use chrono::{DateTime, FixedOffset, TimeDelta, Utc};
use legalflow_hearings::Source;
use legalflow_kad::{Failure, Restriction};
use legalflow_storage::{CaseSession, Store};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::Path;

#[derive(Deserialize, Serialize)]
pub(super) struct Recovery {
    #[serde(default)]
    isolated: Option<std::path::PathBuf>,
    pub query: String,
    pub pdf: Option<usize>,
    pub verified: Option<String>,
    stage: String,
    reason: String,
    retry_at: Option<DateTime<Utc>>,
    temporary: bool,
}

pub(super) fn moscow(at: DateTime<Utc>) -> String {
    at.with_timezone(&FixedOffset::east_opt(10800).unwrap())
        .format("%d.%m.%Y %H:%M:%S МСК")
        .to_string()
}

impl Recovery {
    fn update(&mut self, at: DateTime<Utc>, block: &Restriction) {
        self.verified = None;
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
            "{}. Этап - {}. {}. КАД на паузе. Осталось проверить дел - {count}. Почта проверяется отдельно.",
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

    pub(super) fn expired(tx: &CaseSession<'_>, started: &str) -> Result<bool> {
        let Some(data) = tx.closed_recovery(started)? else {
            return Ok(false);
        };
        let saved: Self = serde_json::from_str(&data)?;
        Ok(saved.automatic_retry().is_some())
    }

    pub(super) fn status(&self, count: usize) -> Value {
        json!({"stage": self.stage, "reason": self.reason, "retry_at": self.retry_at,
            "remaining": count, "temporary": self.temporary})
    }

    pub(super) fn automatic_retry(&self) -> Option<DateTime<Utc>> {
        self.retry_at.filter(|_| self.temporary)
    }
}

pub(super) fn warning(tx: &CaseSession<'_>, now: DateTime<Utc>) -> Result<String> {
    scoped_warning(tx, now, |_| true)
}

fn scoped_warning(
    tx: &CaseSession<'_>,
    now: DateTime<Utc>,
    allowed: impl Fn(&str) -> bool,
) -> Result<String> {
    let Some(start) = tx.paused_since()? else {
        return Ok(String::new());
    };
    let Some(info) = Recovery::load(tx)? else {
        return Ok("Пауза прежней версии. Укажите исходное дело для проверки доступа.".into());
    };
    let start = start.parse::<DateTime<Utc>>()?;
    Ok(info.message(start, remaining(tx, now, allowed)?))
}

fn remaining(
    tx: &CaseSession<'_>,
    at: DateTime<Utc>,
    allowed: impl Fn(&str) -> bool,
) -> Result<usize> {
    let round = latest_round(at)?;
    let mut count = 0;
    for key in tx.keys()? {
        if allowed(&key) && Case::read(tx, &key)?.is_some_and(|c| c.kad_gap(round)) {
            count += 1;
        }
    }
    Ok(count)
}

impl Request {
    pub(super) fn pause_notice(&self, tx: &CaseSession<'_>) -> Result<String> {
        let channel = self
            .chat
            .runtime
            .as_ref()
            .and_then(|rt| rt.channel.as_ref());
        scoped_warning(tx, self.as_of, |key| {
            channel.is_none_or(|ch| ch.report_allowed(key, self.as_of.timestamp()))
        })
    }

    pub(super) fn pause(
        &self,
        tx: &CaseSession<'_>,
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
            isolated: self.isolated_pages().map(Path::to_owned),
            query: query.into(),
            pdf,
            verified: None,
            stage: String::new(),
            reason: String::new(),
            retry_at: None,
            temporary: true,
        };
        recovery.update(self.as_of, block);
        let mut count = remaining(tx, self.as_of, |_| true)?;
        if self.new_monitor(tx, query, block)? {
            count += 1;
        }
        let message = recovery.message(self.as_of, count);
        let start = stamp(self.as_of);
        tx.pause(&start, &message)?;
        tx.set_recovery(&start, &serde_json::to_string(&recovery)?)?;
        tx.defer_alert()?;
        Ok(true)
    }

    // При первом включении контроля выбор и предупреждение записываются
    // в одной транзакции. Нового дела ещё нет среди ключей снимка.
    fn new_monitor(&self, tx: &CaseSession<'_>, query: &str, block: &Restriction) -> Result<bool> {
        let known = Case::read(tx, query)?;
        if known.is_some() {
            return Ok(self
                .selected(tx, known)?
                .is_some_and(|c| c.mode != Some(Mode::Monitor)));
        }
        Ok(self.mode == Some(Mode::Monitor)
            && self.client.as_ref().is_some_and(|id| {
                block
                    .profile
                    .as_deref()
                    .and_then(|raw| Card::deserialize(raw).ok())
                    .is_some_and(|c| c.profile.parties.iter().any(|p| p.id == *id))
            }))
    }

    pub(super) fn check_access(
        &self,
        db: &Path,
        store: &mut Store,
        calls: &mut Vec<String>,
        restored: &mut Vec<Value>,
    ) -> Result<()> {
        let tx = store.case_session()?;
        let Some(start) = tx.paused_since()? else {
            return Ok(());
        };
        let since = start.parse::<DateTime<Utc>>()?;
        let mut target = match Recovery::load(&tx)? {
            Some(data) => data,
            // В старом журнале нет цели. Её должен указать владелец.
            None if self.restore == Some(since) => Recovery {
                isolated: None,
                query: self.query.clone(),
                pdf: self.restore_pdf,
                verified: None,
                stage: "карточка".into(),
                reason: "причина неизвестна".into(),
                retry_at: None,
                temporary: false,
            },
            None => return Ok(()),
        };
        if target.isolated.is_some() && target.isolated.as_deref() != self.isolated_pages() {
            return Ok(());
        }
        if self.as_of <= since || target.retry_at.is_some_and(|time| self.as_of < time) {
            return Ok(());
        }
        if target.temporary {
            for text in tx.take_alerts()? {
                let result = format!("{text} Срок ожидания уже истёк.");
                let alert = super::delivery::Alert::Elapsed(result);
                tx.queue_notice("", Some(&serde_json::to_string(&alert)?))?;
            }
            tx.resume(&start, &stamp(self.as_of))?;
            return tx.finish();
        }
        if self.restore != Some(since) {
            return Ok(());
        }
        // Не закрепляем введённую для старой базы цель, пока источник
        // её не подтвердил. В описи могут быть и вложения без ссылки КАД.
        tx.finish()?;
        if let Some(index) = target.pdf {
            if valid_link(&target.query)
                && self.check_pdf(db, store, &start, &mut target, index, restored)?
            {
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
        if !valid_link(&target.query)
            && target.stage == "карточка"
            && rows.len() > 1
            && rows
                .iter()
                .all(|row| Card::deserialize(row).is_ok_and(|c| c.profile.validate().is_ok()))
        {
            tx.resume(&start, &stamp(self.as_of))?;
            return tx.finish();
        }
        let [row] = rows.as_slice() else {
            return Ok(());
        };
        if !Page::deserialize(&row["kad"]).is_ok_and(|p| p.complete && p.error.is_none()) {
            return Ok(());
        }
        if let Some(mut case) = Case::read(&tx, &target.query)?
            && case.mode == Some(Mode::Monitor)
        {
            if case.early_first_page(self.as_of) {
                return Ok(());
            }
            if let Err(error) = case.read_card(&tx, self, &rows) {
                if legalflow_storage::is_database_error(&*error) {
                    return Err(error);
                }
                return Ok(());
            }
            if case.kad.success() != Some(self.as_of) {
                return Ok(());
            }
            case.put(&tx)?;
        }
        tx.resume(&start, &stamp(self.as_of))?;
        tx.finish()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cases::Action;

    #[test]
    fn incomplete_after_success_counts_as_a_gap_without_repeating_the_round() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let mut store = Store::open(&tmp.path().join("db"))?;
        let sample = include_str!("../../../../examples/case.json");
        let req: Request = serde_json::from_str(sample)?;
        let view = req.process(&mut store, &mut vec![], &mut vec![], |_| unreachable!())?;
        let tx = store.case_session()?;
        let mut case = Case::read(&tx, view["link"].as_str().unwrap())?.unwrap();
        let now = req.as_of + TimeDelta::minutes(5);
        let failed = Page::failure("Неполный ответ");
        case.kad.advance(&failed, Source::Kad, now)?;
        case.put(&tx)?;
        assert!(!case.behind(latest_round(now)?));
        assert_eq!(remaining(&tx, now, |_| true)?, 1);
        assert_eq!(remaining(&tx, now, |_| false)?, 0);
        Ok(())
    }

    #[test]
    fn legacy_pause_on_the_first_lookup_can_resume_without_a_saved_card() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let db = tmp.path().join("demo");
        let mut store = Store::open(&db)?;
        let tx = store.case_session()?;
        let start = "2030-01-15T03:30:00Z";
        tx.pause(start, "Пауза")?;
        tx.finish()?;
        let sample = include_str!("../../../../examples/case.json");
        let mut req: Request = serde_json::from_str(sample)?;
        req.action = Action::Schedule;
        req.restore = Some(start.parse()?);
        let done = req.schedule(&db, &mut store, None)?;
        assert_eq!(done["calls"], json!(["Д-011/2030"]));
        assert!(done["paused_since"].is_null());
        assert_eq!(done["cases"], json!([]));
        Ok(())
    }

    #[test]
    fn legacy_pause_needs_its_original_target_and_temporary_alert_survives_expiry() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let db = tmp.path().join("demo");
        let mut store = Store::open(&db)?;
        let sample = include_str!("../../../../examples/case.json");
        let mut req: Request = serde_json::from_str(sample)?;
        let view = req.process(&mut store, &mut vec![], &mut vec![], |_| unreachable!())?;
        req.action = Action::Schedule;
        let start = "2030-01-15T09:00:00Z";
        let tx = store.case_session()?;
        tx.pause(start, "Пауза")?;
        tx.finish()?;
        req.restore = Some(start.parse()?);
        req.as_of = "2030-01-15T09:01:00Z".parse()?;
        req.query.clear();
        let waiting = req.schedule(&db, &mut store, None)?;
        assert_eq!(waiting["paused_since"], start);
        req.query = view["link"].as_str().unwrap().into();
        let done = req.schedule(&db, &mut store, None)?;
        assert!(done["paused_since"].is_null());
        assert_eq!(done["calls"], json!([req.query]));

        req.as_of = "2030-01-15T10:00:00Z".parse()?;
        req.restore = None;
        let tx = store.case_session()?;
        let block = Restriction {
            stage: "PDF",
            reason: "КАД временно недоступен",
            temporary: true,
            retry_seconds: Some(600),
            profile: None,
        };
        req.pause(&tx, &req.query, Some(0), &block)?;
        tx.defer_alert()?;
        tx.finish()?;
        req.as_of = "2030-01-15T10:11:00Z".parse()?;
        let done = req.schedule(&db, &mut store, None)?;
        assert!(done["paused_since"].is_null());
        assert_eq!(done["received"].as_array().unwrap().len(), 1);
        assert!(req.alerts(&mut store)?.is_empty());
        Ok(())
    }
}

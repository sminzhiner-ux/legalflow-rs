//! Карточка, история источников и задания на отправку под одной блокировкой.
use super::{Attempt, Result, Store, apply_check, delivery, restore};
use legalflow_hearings::{Identity, Source};
use legalflow_matching::{Check, Entry, History, Review};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};

pub struct CaseSession<'a>(pub(super) Transaction<'a>);

pub(super) fn history_at(db: &Connection, id: &Identity, job: i64) -> Result<History> {
    let mut history = History::new(id.clone())?;
    super::replay_reports(db, &id.key(), &mut history, job)?;
    Ok(history)
}

pub(super) fn payload(db: &Connection, key: &str) -> Result<Option<String>> {
    Ok(db
        .query_row("SELECT payload FROM cases WHERE key=?1", [key], |row| {
            row.get(0)
        })
        .optional()?)
}

impl Store {
    /// Историю и карточку для выгрузки читаем в одном снимке без записи.
    pub fn load_with_case(
        &mut self,
        id: &Identity,
        key: &str,
    ) -> Result<(History, Option<String>)> {
        let tx = self.0.transaction()?;
        let (history, _) = restore(&tx, id, &id.key())?;
        let version: i64 = tx.pragma_query_value(None, "user_version", |r| r.get(0))?;
        let card = if version >= 7 {
            payload(&tx, key)?
        } else {
            None
        };
        tx.commit()?;
        Ok((history, card))
    }

    /// Для проверки состояния на диске не выдаём приложению права на запись.
    pub fn case_snapshot<T>(
        path: &std::path::Path,
        read: impl FnOnce(&CaseSession<'_>) -> Result<T>,
    ) -> Result<T> {
        let mut store = Store::read_only(path)?;
        let tx = CaseSession(store.0.transaction()?);
        let result = read(&tx)?;
        tx.finish()?;
        Ok(result)
    }

    pub fn case_session(&mut self) -> Result<CaseSession<'_>> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        Ok(CaseSession(tx))
    }
}

impl CaseSession<'_> {
    pub fn load(&self, key: &str) -> Result<Option<String>> {
        payload(&self.0, key)
    }

    pub fn identities(&self, prefix: &str) -> Result<Vec<Identity>> {
        let mut statement = self.0.prepare(
            "SELECT identity FROM hearings
             WHERE substr(key, 1, length(?1))=?1 ORDER BY key",
        )?;
        let mut rows = statement.query([prefix])?;
        let mut ids = Vec::new();
        while let Some(row) = rows.next()? {
            ids.push(serde_json::from_str(&row.get::<_, String>(0)?)?);
        }
        Ok(ids)
    }

    pub fn source_entries(&self, id: &Identity, source: Source) -> Result<Vec<Entry>> {
        let mut statement = self.0.prepare(
            "SELECT r.payload FROM source_positions p JOIN reports r ON r.id=p.report_id
             WHERE p.hearing=?1 AND p.source=?2 ORDER BY p.position",
        )?;
        let mut rows = statement.query(params![id.key(), serde_json::to_string(&source)?])?;
        let mut entries = Vec::new();
        while let Some(row) = rows.next()? {
            entries.push(serde_json::from_str(&row.get::<_, String>(0)?)?);
        }
        Ok(entries)
    }

    pub fn check(&self, id: &Identity, check: &Check) -> Result<History> {
        Ok(apply_check(&self.0, id, check)?.0)
    }

    /// Одна запись о тексте на акт и отпечаток. Не занимает позиции
    /// в независимых потоках КАД, почты и ручных решений.
    pub fn record_text(
        &self,
        matched: &legalflow_matching::pdf::Matched<'_>,
        notify: bool,
    ) -> Result<()> {
        let id = matched.id();
        let record = matched.record();
        let (mut history, total) = restore(&self.0, id, &id.key())?;
        if history
            .records()
            .any(|(r, _)| r.source == Source::ActText && r.record_id == record.record_id)
        {
            return Ok(());
        }
        let next = total.checked_add(1).ok_or("Исчерпаны позиции")?;
        let entry = Entry::Sourced(record.clone());
        let payload = serde_json::to_string(&entry)?;
        super::save(&self.0, id, &mut history, next, &entry, &payload, notify)?;
        Ok(())
    }

    /// Сохраняем причину сверки в том же журнале, что и акты. Позиции
    /// записей источника и ручных правок при этом не сдвигаются.
    /// Возвращаем признак появления новой записи в журнале.
    pub fn review(&self, id: &Identity, review: Review) -> Result<bool> {
        self.record_review(id, review, true)
    }

    pub fn record_review(&self, id: &Identity, review: Review, notify: bool) -> Result<bool> {
        let (mut history, total) = restore(&self.0, id, &id.key())?;
        if !history.needs_review(&review) {
            return Ok(false);
        }
        let warn = history.hearing().order_warning().is_none();
        let entry = Entry::Review(review);
        let payload = serde_json::to_string(&entry)?;
        if self.0.query_row(
            "SELECT EXISTS(SELECT 1 FROM reports WHERE hearing=?1 AND payload=?2)",
            params![id.key(), payload],
            |row| row.get::<_, bool>(0),
        )? {
            return Ok(false);
        }
        let next = total.checked_add(1).ok_or("Исчерпаны позиции")?;
        super::save(&self.0, id, &mut history, next, &entry, &payload, notify)?;
        if notify && warn && self.pending(id)?.is_empty() {
            self.enqueue_latest(id)?;
        }
        Ok(true)
    }

    /// Одна версия включает определения из всех источников и выбор юриста.
    pub fn hearing_version(&self, id: &Identity) -> Result<i64> {
        Ok(self.0.query_row(
            "SELECT COALESCE(MAX(id),0) FROM reports WHERE hearing=?1",
            [id.key()],
            |r| r.get(0),
        )?)
    }

    /// Правка из личного чата не занимает позицию внешнего потока replay.
    /// Успех команды и отметку Telegram фиксирует эта же транзакция.
    pub fn record_edit(
        &self,
        id: &Identity,
        edit: legalflow_hearings::Edit,
        notify: bool,
    ) -> Result<()> {
        let (mut history, total) = restore(&self.0, id, &id.key())?;
        if history.hearing().revisions().iter().any(|r| r.edit == edit) {
            return Ok(());
        }
        let next = total.checked_add(1).ok_or("Исчерпаны позиции")?;
        let entry = Entry::Edit(edit);
        let payload = serde_json::to_string(&entry)?;
        super::save(&self.0, id, &mut history, next, &entry, &payload, notify)?;
        Ok(())
    }

    pub fn enqueue_latest(&self, id: &Identity) -> Result<()> {
        self.0.execute(
            "INSERT INTO pending(report_id)
             SELECT id FROM reports WHERE hearing=?1 ORDER BY id DESC LIMIT 1",
            [id.key()],
        )?;
        Ok(())
    }

    pub fn pending(&self, id: &Identity) -> Result<Vec<i64>> {
        delivery::pending(&self.0, &id.key())
    }

    pub fn entry(&self, id: &Identity, job: i64) -> Result<Entry> {
        let payload: String = self.0.query_row(
            "SELECT payload FROM reports WHERE hearing=?1 AND id=?2",
            params![id.key(), job],
            |row| row.get(0),
        )?;
        Ok(serde_json::from_str(&payload)?)
    }

    pub fn history_at(&self, id: &Identity, job: i64) -> Result<History> {
        history_at(&self.0, id, job)
    }

    pub fn hearing(&self, id: &Identity) -> Result<(History, Vec<Attempt>)> {
        let key = id.key();
        let (history, _) = restore(&self.0, id, &key)?;
        Ok((history, delivery::attempts(&self.0, &key)?))
    }

    pub fn retire(&self, id: &Identity) -> Result<()> {
        delivery::remove_pending(&self.0, &id.key())
    }

    /// Номера UID действуют только внутри одного ящика и одной нумерации.
    pub fn bind_mailbox(&self, stamp: &str) -> Result<()> {
        self.0.execute(
            "INSERT INTO mailbox(id, stamp) VALUES(1, ?1) ON CONFLICT(id) DO NOTHING",
            [stamp],
        )?;
        self.check_mailbox(stamp)
    }

    pub fn mailbox_stamp(&self) -> Result<Option<String>> {
        Ok(self
            .0
            .query_row("SELECT stamp FROM mailbox WHERE id=1", [], |r| r.get(0))
            .optional()?)
    }

    /// Повтор загрузки без поиска писем не выбирает ящик за владельца.
    pub fn check_mailbox(&self, stamp: &str) -> Result<()> {
        if self.mailbox_stamp()?.as_deref() != Some(stamp) {
            return Err("Изменились ящик или нумерация писем. Нужна сверка.".into());
        }
        Ok(())
    }

    pub fn mail_receipts(&self) -> Result<Vec<(u32, Option<String>)>> {
        let mut stmt = self
            .0
            .prepare("SELECT uid, review FROM mail_receipts ORDER BY uid")?;
        let rows = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn record_mail(&self, uid: u32, review: Option<&str>) -> Result<()> {
        self.0.execute(
            "INSERT INTO mail_receipts(uid, review) VALUES (?1, ?2)",
            params![uid, review],
        )?;
        Ok(())
    }

    pub fn put(&self, key: &str, payload: &str) -> Result<()> {
        self.0.execute(
            "INSERT INTO cases(key, payload) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET payload=excluded.payload",
            params![key, payload],
        )?;
        Ok(())
    }

    pub fn save(self, key: &str, payload: &str) -> Result<()> {
        self.put(key, payload)?;
        self.finish()
    }

    pub fn finish(self) -> Result<()> {
        self.0.commit()?;
        Ok(())
    }
}

pub struct Pause {
    pub started: String,
    pub text: String,
    pub resumed: Option<String>,
}

impl CaseSession<'_> {
    pub fn keys(&self) -> Result<Vec<String>> {
        let mut stmt = self.0.prepare("SELECT key FROM cases ORDER BY key")?;
        let rows = stmt.query_map([], |row| row.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn paused_since(&self) -> Result<Option<String>> {
        Ok(self
            .0
            .query_row(
                "SELECT started FROM kad_pauses WHERE resumed IS NULL",
                [],
                |row| row.get(0),
            )
            .optional()?)
    }

    pub fn pauses(&self) -> Result<Vec<Pause>> {
        let mut stmt = self
            .0
            .prepare("SELECT started, text, resumed FROM kad_pauses ORDER BY rowid")?;
        let rows = stmt.query_map([], |row| {
            Ok(Pause {
                started: row.get(0)?,
                text: row.get(1)?,
                resumed: row.get(2)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn pause(&self, started: &str, text: &str) -> Result<()> {
        self.0.execute(
            "INSERT INTO kad_pauses(started, text) VALUES (?1, ?2)",
            params![started, text],
        )?;
        Ok(())
    }

    pub fn recovery(&self) -> Result<Option<String>> {
        self.0
            .query_row(
                "SELECT recovery FROM kad_pauses WHERE resumed IS NULL",
                [],
                |row| row.get(0),
            )
            .optional()
            .map(Option::flatten)
            .map_err(Into::into)
    }

    pub fn closed_recovery(&self, started: &str) -> Result<Option<String>> {
        self.0
            .query_row(
                "SELECT recovery FROM kad_pauses WHERE started=?1 AND resumed IS NOT NULL",
                [started],
                |row| row.get(0),
            )
            .optional()
            .map(Option::flatten)
            .map_err(Into::into)
    }

    pub fn set_recovery(&self, started: &str, data: &str) -> Result<()> {
        let changed = self.0.execute(
            "UPDATE kad_pauses SET recovery=?2 WHERE started=?1 AND resumed IS NULL",
            params![started, data],
        )?;
        if changed != 1 {
            return Err("Перерыв КАД уже изменился".into());
        }
        Ok(())
    }

    pub fn resume(&self, started: &str, resumed: &str) -> Result<()> {
        self.0.execute(
            "UPDATE kad_pauses SET resumed=?2, pending=0 WHERE started=?1 AND resumed IS NULL",
            params![started, resumed],
        )?;
        Ok(())
    }

    pub fn defer_alert(&self) -> Result<()> {
        self.0
            .execute("UPDATE kad_pauses SET pending=1 WHERE resumed IS NULL", [])?;
        Ok(())
    }

    pub fn take_alerts(&self) -> Result<Vec<String>> {
        let mut statement = self
            .0
            .prepare("UPDATE kad_pauses SET pending=0 WHERE pending=1 RETURNING text")?;
        let rows = statement.query_map([], |row| row.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

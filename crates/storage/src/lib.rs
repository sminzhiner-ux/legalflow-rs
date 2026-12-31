//! Хранение подготовленных сведений о заседании в SQLite.
mod ai;
pub mod archive;
mod cases;
mod delivery;
mod dispatch;
mod orders;
pub use orders::{OrderCall, OrderDelivery};

pub use dispatch::{Dispatch, Notice};

pub use cases::{CaseSession, Pause};

pub use delivery::{Attempt, Delivery, Outcome};

use legalflow_hearings::{Change, Identity, Source};
use legalflow_matching::{Check, Entry, History, Progress};
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use std::path::Path;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

pub struct Store(Connection);

pub fn is_database_error(error: &(dyn std::error::Error + 'static)) -> bool {
    error.is::<rusqlite::Error>()
}

pub struct RecordedChange {
    pub change: Change,
    pub resolved_by_act: bool,
}

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        Self::connect(path, true, 0x4c464853)
    }

    pub fn read_only(path: &Path) -> Result<Self> {
        Self::connect(path, false, 0x4c464853)
    }

    /// Отдельный тип файла для открытых карточек. Чужая база не переименовывается.
    pub fn open_live(path: &Path) -> Result<Self> {
        Self::connect(path, true, 0x4c464b44)
    }

    fn connect(path: &Path, writable: bool, expected: i64) -> Result<Self> {
        if path.as_os_str().is_empty() || path == Path::new(":memory:") {
            return Err("Нужен путь к файлу базы".into());
        }
        let (flags, mode) = if writable {
            (
                OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE,
                TransactionBehavior::Immediate,
            )
        } else {
            (
                OpenFlags::SQLITE_OPEN_READ_ONLY,
                TransactionBehavior::Deferred,
            )
        };
        let mut db = Connection::open_with_flags(path, flags)?;
        db.pragma_update(None, "foreign_keys", true)?;
        let tx = db.transaction_with_behavior(mode)?;
        let app: i64 = tx.pragma_query_value(None, "application_id", |r| r.get(0))?;
        let version: i64 = tx.pragma_query_value(None, "user_version", |r| r.get(0))?;
        match (app, version) {
            (id, 1..=24) if id == expected => {}
            (0, 0) if writable => {
                let empty: bool =
                    tx.query_row("SELECT NOT EXISTS(SELECT 1 FROM sqlite_schema)", [], |r| {
                        r.get(0)
                    })?;
                if !empty {
                    return Err("Файл уже содержит другую базу".into());
                }
                tx.execute_batch(include_str!("schema.sql"))?;
                tx.pragma_update(None, "application_id", expected)?;
            }
            _ => return Err("Неизвестная база или версия схемы".into()),
        }
        if writable && version < 2 {
            // В версии 1 точный повтор продвигал чтение без отдельной записи.
            // При таких повторах восстановить последовательность по id нельзя.
            let ambiguous: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM hearings h WHERE h.position !=
                    (SELECT count(*) FROM reports r WHERE r.hearing = h.key))",
                [],
                |r| r.get(0),
            )?;
            if ambiguous {
                return Err("Нельзя восстановить позиции по старой базе с повторами".into());
            }
            tx.execute_batch(include_str!("positions.sql"))?;
        }
        if writable && version < 5 {
            tx.execute_batch(include_str!("checks.sql"))?;
        }
        if writable && version < 6 {
            tx.execute_batch(include_str!("delivery.sql"))?;
        }
        if writable && version < 7 {
            tx.execute_batch(include_str!("cases.sql"))?;
        }
        if writable && version < 8 {
            tx.execute_batch(include_str!("pause.sql"))?;
        }
        if writable && version < 9 {
            tx.execute_batch(include_str!("originals.sql"))?;
        }
        if writable && version < 10 {
            tx.execute_batch(include_str!("mail.sql"))?;
        }
        if writable && version < 13 {
            // В карточках есть статусы подачи (11) и основания PDF (12).
            // Раньше команда восстановления закрывала паузу без проверки.
            tx.execute_batch("ALTER TABLE kad_pauses ADD COLUMN recovery TEXT")?;
            tx.pragma_update(None, "user_version", 13)?;
        }
        if writable && version < 14 {
            tx.execute_batch(include_str!("dispatch.sql"))?;
        }
        if writable && version < 15 {
            tx.execute_batch(
                "CREATE TABLE telegram (id INTEGER PRIMARY KEY CHECK(id=1), state TEXT NOT NULL) STRICT;
                 CREATE TABLE skipped_files (attempt INTEGER PRIMARY KEY REFERENCES members(attempt)) STRICT;
                 PRAGMA user_version=15;",
            )?;
        }
        if writable && version < 16 {
            tx.execute_batch(
                "CREATE TABLE mailbox (id INTEGER PRIMARY KEY CHECK(id=1), stamp TEXT NOT NULL) STRICT;
                 INSERT INTO mailbox SELECT 1, 'demo' WHERE EXISTS(SELECT 1 FROM mail_receipts);
                 PRAGMA user_version=16;",
            )?;
        }
        if writable && version < 17 {
            // В карточках сохраняются распоряжения из текста определения.
            tx.pragma_update(None, "user_version", 17)?;
        }
        if writable && version < 18 {
            tx.execute_batch(include_str!("orders.sql"))?;
        }
        if writable && version < 19 {
            // Положение скрытого срока и назначения кнопок в личном чате.
            tx.pragma_update(None, "user_version", 19)?;
        }
        if writable && version < 20 {
            tx.execute_batch(
                "CREATE TABLE ai_jobs (key TEXT PRIMARY KEY, data TEXT NOT NULL) STRICT;
                 PRAGMA user_version=20;",
            )?;
        }
        if writable && version < 21 {
            // В журнале появляется отдельный результат разбора документа.
            tx.pragma_update(None, "user_version", 21)?;
        }
        if writable && version < 22 {
            // В сообщениях владельца сохраняется ссылка на версию правки.
            tx.pragma_update(None, "user_version", 22)?;
        }
        if writable && version < 23 {
            // Добавлена сохраняемая команда просмотра проверок.
            tx.pragma_update(None, "user_version", 23)?;
        }
        if writable && version < 24 {
            // Однократное предупреждение владельца о сбое местной копии.
            tx.pragma_update(None, "user_version", 24)?;
        }
        tx.commit()?;
        Ok(Self(db))
    }

    pub fn load(&mut self, id: &Identity) -> Result<History> {
        let tx = self.0.transaction()?;
        let (history, _) = restore(&tx, id, &id.key())?;
        tx.commit()?;
        Ok(history)
    }

    /// position - номер записи в подготовленном потоке одного заседания с единицы.
    /// Он не задаёт юридический порядок актов. Каждый вызов фиксирует одну запись.
    pub fn record(
        &mut self,
        id: &Identity,
        position: u32,
        report: &Entry,
    ) -> Result<(History, Option<Change>)> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let key = id.key();
        let (mut history, total) = restore(&tx, id, &key)?;
        let previous: u32 = tx.query_row(
            "SELECT coalesce(max(position),0) FROM positions WHERE hearing=?1",
            [&key],
            |row| row.get(0),
        )?;
        let payload = serde_json::to_string(report)?;
        if position == 0 || position > previous.saturating_add(1) {
            return Err("Пропуск в последовательности входных записей".into());
        }
        if position <= previous {
            let seen: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM positions p JOIN reports r ON r.id=p.report_id
                 WHERE p.hearing=?1 AND p.position=?2 AND r.hearing=p.hearing AND r.payload=?3)",
                params![key, position, payload],
                |r| r.get(0),
            )?;
            if !seen {
                return Err("Изменились ранее обработанные сведения".into());
            }
            return Ok((history, None));
        }

        let next = total.checked_add(1).ok_or("Исчерпаны позиции")?;
        let (report_id, change) = save(&tx, id, &mut history, next, report, &payload, true)?;
        tx.execute(
            "INSERT INTO positions(hearing, position, report_id) VALUES (?1, ?2, ?3)",
            params![key, position, report_id],
        )?;
        tx.commit()?;
        Ok((history, change))
    }

    pub fn progress(&self, id: &Identity, source: Source) -> Result<Option<Progress>> {
        progress(&self.0, id, &serde_json::to_string(&source)?)
    }

    /// Весь ответ источника, включая отметку успешного чтения, фиксируется вместе.
    pub fn check(
        &mut self,
        id: &Identity,
        check: &Check,
    ) -> Result<(History, Vec<RecordedChange>)> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let result = apply_check(&tx, id, check)?;
        tx.commit()?;
        Ok(result)
    }
}

fn apply_check(
    tx: &Connection,
    id: &Identity,
    check: &Check,
) -> Result<(History, Vec<RecordedChange>)> {
    let key = id.key();
    let (mut history, mut total) = restore(tx, id, &key)?;
    let source = serde_json::to_string(&check.source)?;
    let old = progress(tx, id, &source)?;
    let Some(updated) = check.advance(old.as_ref())? else {
        return Ok((history, Vec::new()));
    };
    tx.execute(
        "INSERT INTO checks(hearing, identity, source, progress) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(hearing, source) DO UPDATE SET progress=excluded.progress",
        params![
            key,
            serde_json::to_string(id)?,
            source,
            serde_json::to_string(&updated)?
        ],
    )?;
    let mut changes = Vec::new();
    if let Some(entries) = &check.reports {
        let previous = verify_prefix(tx, &key, &source, entries)?;
        if old.and_then(|p| p.success) == Some(check.at) && entries.len() != previous {
            return Err("Изменился размер прежней проверки".into());
        }
        for (i, entry) in entries.iter().enumerate().skip(previous) {
            total = total.checked_add(1).ok_or("Исчерпаны позиции")?;
            let payload = serde_json::to_string(entry)?;
            let (report_id, change) = save(tx, id, &mut history, total, entry, &payload, true)?;
            tx.execute(
                "INSERT INTO source_positions(hearing, source, position, report_id)
                 VALUES (?1, ?2, ?3, ?4)",
                params![key, source, u32::try_from(i + 1)?, report_id],
            )?;
            if let Some(change) = change {
                changes.push(RecordedChange {
                    change,
                    resolved_by_act: history.hearing().resolved_by_act(),
                });
            }
        }
    }
    Ok((history, changes))
}

fn progress(db: &Connection, id: &Identity, source: &str) -> Result<Option<Progress>> {
    let row: Option<String> = db
        .query_row(
            "SELECT progress FROM checks WHERE hearing=?1 AND source=?2",
            params![id.key(), source],
            |r| r.get(0),
        )
        .optional()?;
    Ok(row.map(|json| serde_json::from_str(&json)).transpose()?)
}

fn verify_prefix(db: &Connection, key: &str, source: &str, entries: &[Entry]) -> Result<usize> {
    let mut statement = db.prepare(
        "SELECT p.position, r.payload FROM source_positions p
         JOIN reports r ON r.id=p.report_id AND r.hearing=p.hearing
         WHERE p.hearing=?1 AND p.source=?2 ORDER BY p.position",
    )?;
    let mut rows = statement.query(params![key, source])?;
    let mut count = 0;
    while let Some(row) = rows.next()? {
        let entry = entries.get(count).ok_or("Неполная история источника")?;
        if row.get::<_, u32>(0)? != u32::try_from(count + 1)?
            || row.get::<_, String>(1)? != serde_json::to_string(entry)?
        {
            return Err("Изменились ранее обработанные сведения".into());
        }
        count += 1;
    }
    Ok(count)
}

fn save(
    tx: &Connection,
    id: &Identity,
    history: &mut History,
    position: u32,
    report: &Entry,
    payload: &str,
    notify: bool,
) -> Result<(i64, Option<Change>)> {
    let key = id.key();
    let change = history.apply(report.clone())?;
    tx.execute(
        "INSERT INTO hearings(key, identity, state, position) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(key) DO UPDATE SET state=excluded.state, position=excluded.position",
        params![
            key,
            serde_json::to_string(id)?,
            serde_json::to_string(&history.hearing().status())?,
            position
        ],
    )?;
    tx.execute(
        "INSERT INTO reports(hearing, payload) VALUES (?1, ?2)
         ON CONFLICT(hearing, payload) DO NOTHING",
        params![key, payload],
    )?;
    let report_id: i64 = tx.query_row(
        "SELECT id FROM reports WHERE hearing=?1 AND payload=?2",
        params![key, payload],
        |r| r.get(0),
    )?;
    if notify && change.is_some() {
        tx.execute("INSERT INTO pending(report_id) VALUES (?1)", [report_id])?;
    }
    Ok((report_id, change))
}

fn restore(db: &Connection, id: &Identity, key: &str) -> Result<(History, u32)> {
    let mut history = History::new(id.clone())?;
    let version: i64 = db.pragma_query_value(None, "user_version", |r| r.get(0))?;
    if version >= 5 {
        let mismatch: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM checks WHERE hearing=?1 AND identity<>?2)",
            params![key, serde_json::to_string(id)?],
            |r| r.get(0),
        )?;
        if mismatch {
            return Err("Не совпали реквизиты заседания".into());
        }
    }
    let row: Option<(String, String, u32)> = db
        .query_row(
            "SELECT identity, state, position FROM hearings WHERE key=?1",
            [key],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let Some((identity, state, position)) = row else {
        return Ok((history, 0));
    };
    if identity != serde_json::to_string(id)? {
        return Err("Не совпали реквизиты заседания".into());
    }
    replay_reports(db, key, &mut history, i64::MAX)?;
    if state != serde_json::to_string(&history.hearing().status())? {
        return Err("История расходится с сохранённым состоянием".into());
    }
    Ok((history, position))
}

fn replay_reports(db: &Connection, key: &str, history: &mut History, through: i64) -> Result<()> {
    let mut statement =
        db.prepare("SELECT payload FROM reports WHERE hearing=?1 AND id<=?2 ORDER BY id")?;
    let mut rows = statement.query(params![key, through])?;
    while let Some(row) = rows.next()? {
        let payload: String = row.get(0)?;
        history.apply(serde_json::from_str(&payload)?)?;
    }
    Ok(())
}

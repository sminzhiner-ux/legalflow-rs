//! Хранение подготовленных сведений о заседании в SQLite.

use legalflow_hearings::{Change, Identity};
use legalflow_matching::{Entry, History};
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use std::path::Path;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

pub struct Store(Connection);

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        Self::connect(path, true)
    }

    pub fn read_only(path: &Path) -> Result<Self> {
        Self::connect(path, false)
    }

    fn connect(path: &Path, writable: bool) -> Result<Self> {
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
            (0x4c464853, 1..=4) => {}
            (0, 0) if writable => {
                let empty: bool =
                    tx.query_row("SELECT NOT EXISTS(SELECT 1 FROM sqlite_schema)", [], |r| {
                        r.get(0)
                    })?;
                if !empty {
                    return Err("Файл уже содержит другую базу".into());
                }
                tx.execute_batch(include_str!("schema.sql"))?;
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
        if writable && version < 4 {
            // Старые payload остаются побайтно прежними. Версия защищает
            // от открытия новых записей программой без ручной сверки.
            tx.pragma_update(None, "user_version", 4)?;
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
        let (mut history, previous) = restore(&tx, id, &key)?;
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
        tx.execute(
            "INSERT INTO positions(hearing, position, report_id) VALUES (?1, ?2, ?3)",
            params![key, position, report_id],
        )?;
        if change.is_some() {
            tx.execute("INSERT INTO pending(report_id) VALUES (?1)", [report_id])?;
        }
        tx.commit()?;
        Ok((history, change))
    }
}

fn restore(db: &Connection, id: &Identity, key: &str) -> Result<(History, u32)> {
    let mut history = History::new(id.clone())?;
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
    let mut statement = db.prepare("SELECT payload FROM reports WHERE hearing=?1 ORDER BY id")?;
    let mut rows = statement.query([key])?;
    while let Some(row) = rows.next()? {
        let payload: String = row.get(0)?;
        history.apply(serde_json::from_str(&payload)?)?;
    }
    if state != serde_json::to_string(&history.hearing().status())? {
        return Err("История расходится с сохранённым состоянием".into());
    }
    Ok((history, position))
}

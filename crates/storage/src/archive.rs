//! Локальный индекс учебных папок. Никогда не открываем его как базу службы.
use super::Result;
use rusqlite::{Connection, OpenFlags, TransactionBehavior, params};
use std::io::Read;
use std::path::Path;
use tempfile::NamedTempFile;

const ARCHIVE: i64 = 0x4c464152;
const SCHEMA: i64 = 1;

pub struct Snapshot {
    pub revision: i64,
    pub state: String,
}

// Не даём SQLite открыть постороннюю базу даже для чтения.
// Для WAL оно само может потребовать служебные файлы рядом с источником.
fn header(path: &Path) -> Result<()> {
    let mut bytes = [0; 72];
    std::fs::File::open(path)?.read_exact(&mut bytes)?;
    if &bytes[..16] != b"SQLite format 3\0"
        || bytes[18..20] != [1, 1]
        || bytes[60..64] != (SCHEMA as u32).to_be_bytes()
        || bytes[68..72] != (ARCHIVE as u32).to_be_bytes()
    {
        return Err("Нужен индекс этой версии архива.".into());
    }
    Ok(())
}

fn connect(path: &Path, writable: bool) -> Result<Connection> {
    let flags = if writable {
        OpenFlags::SQLITE_OPEN_READ_WRITE
    } else {
        OpenFlags::SQLITE_OPEN_READ_ONLY
    };
    let db = Connection::open_with_flags(path, flags)?;
    db.pragma_update(None, "trusted_schema", false)?;
    Ok(db)
}

fn validate(db: &Connection) -> Result<()> {
    let id: i64 = db.pragma_query_value(None, "application_id", |r| r.get(0))?;
    let schema: i64 = db.pragma_query_value(None, "user_version", |r| r.get(0))?;
    if id != ARCHIVE || schema != SCHEMA {
        return Err("Нужен индекс этой версии архива.".into());
    }
    let unexpected: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type!='table' OR name!='inventory')",
        [],
        |r| r.get(0),
    )?;
    if unexpected {
        return Err("Проверьте состав индекса.".into());
    }
    Ok(())
}

pub fn load(path: &Path) -> Result<Snapshot> {
    header(path)?;
    let db = connect(path, false)?;
    validate(&db)?;
    Ok(db.query_row(
        "SELECT revision,state FROM inventory WHERE id=1",
        [],
        |row| {
            Ok(Snapshot {
                revision: row.get(0)?,
                state: row.get(1)?,
            })
        },
    )?)
}

/// Публикация результата рассчитана на прочитанный снимок. Пока она идёт,
/// транзакция чтения не позволяет другому процессу подтвердить замену снимка.
pub fn with_current<T>(path: &Path, expected: &Snapshot, publish: impl FnOnce() -> T) -> Result<T> {
    header(path)?;
    let mut db = connect(path, false)?;
    let tx = db.transaction()?;
    validate(&tx)?;
    let current: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM inventory WHERE id=1 AND revision=?1 AND state=?2)",
        params![expected.revision, expected.state],
        |row| row.get(0),
    )?;
    if !current {
        return Err("Опись изменилась. Повторите сверку.".into());
    }
    Ok(publish())
}

/// Публикуем целиком и без замены даже пустого чужого файла.
pub fn create(path: &Path, state: &str) -> Result<()> {
    let temp = NamedTempFile::new_in(path.parent().ok_or("Нужна папка индекса.")?)?;
    {
        let mut db = connect(temp.path(), true)?;
        let tx = db.transaction()?;
        tx.pragma_update(None, "application_id", ARCHIVE)?;
        tx.pragma_update(None, "user_version", SCHEMA)?;
        tx.execute_batch(
            "CREATE TABLE inventory(
                id INTEGER PRIMARY KEY CHECK(id=1),
                revision INTEGER NOT NULL CHECK(revision>0),
                state TEXT NOT NULL CHECK(json_valid(state))
             ) STRICT",
        )?;
        tx.execute("INSERT INTO inventory VALUES(1,1,?1)", [state])?;
        tx.commit()?;
    }
    temp.as_file().sync_all()?;
    temp.persist_noclobber(path).map_err(|e| e.error)?;
    Ok(())
}

/// Между чтением и записью проходит обход диска без блокировки SQLite.
/// Не позволяем старому обходу отменить более свежий, в том числе после возврата копии.
pub fn replace(path: &Path, previous: &Snapshot, state: &str) -> Result<()> {
    change(
        path,
        previous,
        state,
        TransactionBehavior::Immediate,
        || true,
    )
}

/// Только для выдачи производной страницы. Дожидаемся конца чужой
/// публикации под with_current, затем сверяем состояние места выдачи.
pub fn replace_when(
    path: &Path,
    previous: &Snapshot,
    state: &str,
    check: impl FnOnce() -> bool,
) -> Result<()> {
    change(path, previous, state, TransactionBehavior::Exclusive, check)
}

fn change(
    path: &Path,
    previous: &Snapshot,
    state: &str,
    mode: TransactionBehavior,
    check: impl FnOnce() -> bool,
) -> Result<()> {
    header(path)?;
    let mut db = connect(path, true)?;
    let tx = db.transaction_with_behavior(mode)?;
    validate(&tx)?;
    if !check() {
        return Err("Изменилось место выдачи. Повторите сверку.".into());
    }
    let count = tx.execute(
        "UPDATE inventory SET state=?1,revision=revision+1
         WHERE id=1 AND revision=?2 AND state=?3",
        params![state, previous.revision, previous.state],
    )?;
    if count != 1 {
        return Err("Опись изменилась. Повторите сверку.".into());
    }
    tx.commit()?;
    Ok(())
}

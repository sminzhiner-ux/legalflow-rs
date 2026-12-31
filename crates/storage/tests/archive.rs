use legalflow_storage::{Store, archive};
use std::fs;

#[test]
fn unfinished_or_stale_survey_does_not_replace_a_confirmed_one() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("index");
    assert!(archive::create(&path, "{").is_err());
    assert!(!path.exists());
    archive::create(&path, "[1]").unwrap();
    assert!(archive::create(&path, "[0]").is_err());
    assert!(Store::open(&path).is_err());
    let old = archive::load(&path).unwrap();
    assert_eq!(old.state, "[1]");
    let mut other = archive::load(&path).unwrap();
    other.state = "[0]".to_owned();
    assert!(archive::replace(&path, &other, "[9]").is_err());
    assert!(archive::replace(&path, &old, "broken").is_err());
    assert_eq!(archive::load(&path).unwrap().revision, 1);
    archive::replace(&path, &old, "[2]").unwrap();
    assert!(archive::replace(&path, &old, "[3]").is_err());
    let current = archive::load(&path).unwrap();
    assert_eq!(current.state, "[2]");
    assert_eq!(current.revision, 2);
    let copy = tmp.path().join("copy");
    fs::copy(&path, &copy).unwrap();
    assert_eq!(archive::load(&copy).unwrap().state, current.state);
}

#[test]
fn a_result_is_only_published_while_the_same_snapshot_is_current() {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("index");
    archive::create(&file, "[1]").unwrap();
    let old = archive::load(&file).unwrap();
    archive::replace(&file, &old, "[2]").unwrap();
    let stale = || panic!("Старая привязка не должна попасть в опись");
    assert!(archive::with_current(&file, &old, stale).is_err());
    let mut wrong = archive::load(&file).unwrap();
    wrong.state = old.state;
    assert!(archive::with_current(&file, &wrong, stale).is_err());
    let writer = rusqlite::Connection::open(&file).unwrap();
    writer.busy_timeout(std::time::Duration::ZERO).unwrap();
    let update = || writer.execute("UPDATE inventory SET revision=3", []);
    let latest = archive::load(&file).unwrap();
    archive::with_current(&file, &latest, || {
        let err = update().unwrap_err();
        assert_eq!(
            err.sqlite_error_code(),
            Some(rusqlite::ErrorCode::DatabaseBusy)
        );
    })
    .unwrap();
    assert_eq!(update().unwrap(), 1);
}

#[test]
fn archive_never_replaces_service_or_foreign_files() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("service");
    drop(Store::open(&path).unwrap());
    let empty = tmp.path().join("empty");
    fs::write(&empty, []).unwrap();
    let wal = tmp.path().join("foreign");
    let foreign = rusqlite::Connection::open(&wal).unwrap();
    let mode: String = foreign
        .query_row("PRAGMA journal_mode=WAL", [], |row| row.get(0))
        .unwrap();
    assert_eq!(mode, "wal");
    foreign.execute_batch("CREATE TABLE data(id)").unwrap();
    drop(foreign);
    for target in [path, empty, wal] {
        let before = fs::read(&target).unwrap();
        let members = fs::read_dir(tmp.path()).unwrap().count();
        assert!(archive::create(&target, "{}").is_err());
        assert!(archive::load(&target).is_err());
        assert_eq!(fs::read(&target).unwrap(), before);
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), members);
    }
}

#[test]
fn page_recheck_excludes_a_second_publisher_before_modifying_the_index() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("index");
    archive::create(&file, "[1]").unwrap();
    let old = archive::load(&file).unwrap();
    let other = rusqlite::Connection::open(&file).unwrap();
    other.busy_timeout(std::time::Duration::ZERO).unwrap();
    let read = || other.query_row("SELECT revision FROM inventory", [], |r| r.get::<_, i64>(0));
    assert_eq!(read().unwrap(), 1);
    let mut checked = false;
    let result = archive::replace_when(&file, &old, "[2]", || {
        checked = true;
        assert_eq!(
            read().unwrap_err().sqlite_error_code(),
            Some(rusqlite::ErrorCode::DatabaseBusy)
        );
        false
    });
    assert!(checked && result.is_err());
    assert_eq!(read().unwrap(), 1);
    assert_eq!(archive::load(&file).unwrap().state, old.state);
}

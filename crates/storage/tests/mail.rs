mod prior;
use legalflow_storage::Store;
use rusqlite::Connection;
use std::path::Path;

const OLD_CASE: &str = include_str!("../../../examples/mail-v10.json");

fn version(path: &Path) -> i64 {
    Connection::open(path)
        .unwrap()
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap()
}

#[test]
fn mailbox_binding_reverts_with_the_transaction_and_survives_restart() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("binding.db");
    let mut db = Store::open(&path).unwrap();
    db.case_session().unwrap().bind_mailbox("one").unwrap();
    let mut retry = Store::open(&path).unwrap();
    assert!(retry.case_session().unwrap().check_mailbox("one").is_err());
    let tx = db.case_session().unwrap();
    tx.bind_mailbox("two").unwrap();
    tx.finish().unwrap();
    assert!(retry.case_session().unwrap().check_mailbox("one").is_err());
    drop(db);
    let mut db = Store::open(&path).unwrap();
    let tx = db.case_session().unwrap();
    assert!(tx.bind_mailbox("one").is_err());
    tx.bind_mailbox("two").unwrap();
}

#[test]
fn telegram_upgrade_preserves_positions_and_rolls_back_on_conflict() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("v14.db");
    let mut db = Store::open(&path).unwrap();
    let tx = db.case_session().unwrap();
    tx.record_mail(17, None).unwrap();
    tx.finish().unwrap();
    drop(db);
    let sql = Connection::open(&path).unwrap();
    sql.execute_batch(
        "DROP TABLE ai_jobs; DROP TABLE order_calls; DROP TABLE order_notices;
         ALTER TABLE notices DROP COLUMN event;
         DROP TABLE mailbox; DROP TABLE telegram; PRAGMA user_version=14",
    )
    .unwrap();
    assert!(Store::open(&path).is_err());
    assert_eq!(version(&path), 14);
    assert!(sql.prepare("SELECT * FROM telegram").is_err());
    sql.execute_batch("DROP TABLE skipped_files").unwrap();
    drop(sql);
    let mut db = Store::open(&path).unwrap();
    assert_eq!(version(&path), 21);
    let tx = db.case_session().unwrap();
    assert!(tx.bind_mailbox("other").is_err());
    tx.bind_mailbox("demo").unwrap();
    assert_eq!(tx.mail_receipts().unwrap(), [(17, None)]);
    assert!(tx.telegram().unwrap().is_none());
}

#[test]
fn version_ten_copy_and_both_cases_survive_interrupted_digest() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("mail.db");
    let copy = tmp.path().join("before.db");
    {
        let mut db = Store::open(&path).unwrap();
        let tx = db.case_session().unwrap();
        tx.put("first", OLD_CASE).unwrap();
        tx.put("second", "[2]").unwrap();
        tx.record_mail(2, Some("[]")).unwrap();
        tx.finish().unwrap();
    }
    // Те же таблицы, до появления статусов подачи в карточках.
    prior::remove_delivery_tables(&path);
    Connection::open(&path)
        .unwrap()
        .execute_batch("ALTER TABLE kad_pauses DROP COLUMN recovery; PRAGMA user_version=10")
        .unwrap();
    std::fs::copy(&path, &copy).unwrap();
    drop(Store::read_only(&path).unwrap());
    assert_eq!(version(&path), 10);
    {
        let mut db = Store::open(&path).unwrap();
        assert_eq!(version(&path), 21);
        let tx = db.case_session().unwrap();
        tx.record_mail(11, None).unwrap();
        tx.record_mail(12, None).unwrap();
        tx.put("first", "[1,3]").unwrap();
        tx.put("second", "[2,4]").unwrap();
        // Прерывание до фиксации изменённых карточек и номеров писем.
    }
    let mut db = Store::open(&path).unwrap();
    let tx = db.case_session().unwrap();
    assert_eq!(tx.load("first").unwrap().as_deref(), Some(OLD_CASE));
    assert_eq!(tx.load("second").unwrap().as_deref(), Some("[2]"));
    assert_eq!(tx.mail_receipts().unwrap(), vec![(2, Some("[]".into()))]);
    tx.record_mail(11, None).unwrap();
    tx.record_mail(12, None).unwrap();
    tx.put("first", "[1,3]").unwrap();
    tx.put("second", "[2,4]").unwrap();
    tx.finish().unwrap();
    drop(db);
    let mut db = Store::open(&path).unwrap();
    let tx = db.case_session().unwrap();
    assert_eq!(tx.load("first").unwrap().as_deref(), Some("[1,3]"));
    assert_eq!(tx.load("second").unwrap().as_deref(), Some("[2,4]"));
    assert_eq!(tx.mail_receipts().unwrap().len(), 3);
    assert_eq!(version(&copy), 10);
    let saved: String = Connection::open(&copy)
        .unwrap()
        .query_row("SELECT payload FROM cases WHERE key='first'", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(saved, OLD_CASE);
}

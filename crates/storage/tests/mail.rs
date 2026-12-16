use legalflow_storage::Store;
use rusqlite::Connection;
use std::path::Path;

fn version(path: &Path) -> i64 {
    Connection::open(path)
        .unwrap()
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap()
}

#[test]
fn version_ten_copy_and_both_cases_survive_interrupted_digest() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("mail.db");
    let copy = tmp.path().join("before.db");
    {
        let mut db = Store::open(&path).unwrap();
        let tx = db.case_session().unwrap();
        tx.put("first", "[1]").unwrap();
        tx.put("second", "[2]").unwrap();
        tx.record_mail(4, Some("[]")).unwrap();
        tx.finish().unwrap();
    }
    // Те же таблицы, до появления статусов подачи в карточках.
    Connection::open(&path)
        .unwrap()
        .pragma_update(None, "user_version", 10)
        .unwrap();
    std::fs::copy(&path, &copy).unwrap();
    drop(Store::read_only(&path).unwrap());
    assert_eq!(version(&path), 10);
    {
        let mut db = Store::open(&path).unwrap();
        assert_eq!(version(&path), 11);
        let tx = db.case_session().unwrap();
        tx.record_mail(11, None).unwrap();
        tx.record_mail(12, None).unwrap();
        tx.put("first", "[1,3]").unwrap();
        tx.put("second", "[2,4]").unwrap();
        // Прерывание до фиксации изменённых карточек и номеров писем.
    }
    let mut db = Store::open(&path).unwrap();
    let tx = db.case_session().unwrap();
    assert_eq!(tx.load("first").unwrap().as_deref(), Some("[1]"));
    assert_eq!(tx.load("second").unwrap().as_deref(), Some("[2]"));
    assert_eq!(tx.mail_receipts().unwrap(), vec![(4, Some("[]".into()))]);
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
}

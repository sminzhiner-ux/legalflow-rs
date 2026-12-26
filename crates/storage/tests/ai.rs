use legalflow_storage::Store;
use rusqlite::Connection;

#[test]
fn ai_jobs_upgrade_and_rollback() -> Result<(), Box<dyn std::error::Error>> {
    let temp = tempfile::tempdir()?;
    let path = temp.path().join("service");
    let mut db = Store::open(&path)?;
    let tx = db.case_session()?;
    let original = r#"{"title":"Учебное дело","original":true}"#;
    tx.put("case", original)?;
    tx.queue_notice("case", Some("Отмена"))?;
    tx.finish()?;
    drop(db);
    let old = Connection::open(&path)?;
    old.execute_batch("PRAGMA user_version=19")?;
    assert!(Store::open(&path).is_err());
    let version: i64 = old.pragma_query_value(None, "user_version", |row| row.get(0))?;
    assert_eq!(version, 19);
    old.execute_batch("DROP TABLE ai_jobs")?;
    drop(old);

    let mut db = Store::open(&path)?;
    let tx = db.case_session()?;
    assert_eq!(tx.load("case")?.as_deref(), Some(original));
    assert_eq!(tx.notices("case")?.len(), 1);
    tx.save_ai_job("version", "pending")?;
    drop(tx);
    assert!(db.ai_jobs()?.is_empty());
    let tx = db.case_session()?;
    tx.save_ai_job("version", "pending")?;
    tx.save_ai_job("version", "done")?;
    tx.finish()?;
    drop(db);
    let old = Connection::open(&path)?;
    old.pragma_update(None, "user_version", 20)?;
    drop(old);
    let mut upgraded = Store::open(&path)?;
    let tx = upgraded.case_session()?;
    assert_eq!(tx.ai_job("version")?.as_deref(), Some("done"));
    assert_eq!(tx.load("case")?.as_deref(), Some(original));
    tx.finish()?;
    drop(upgraded);
    let db = Connection::open(&path)?;
    let version: i64 = db.pragma_query_value(None, "user_version", |row| row.get(0))?;
    assert_eq!(version, 22);
    drop(db);
    let db = Store::read_only(&path)?;
    assert_eq!(db.ai_jobs()?, vec!["done"]);
    Ok(())
}

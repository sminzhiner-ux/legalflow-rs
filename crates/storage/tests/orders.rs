use legalflow_storage::{Outcome, Store};
use rusqlite::Connection;

#[test]
fn order_upgrade_rolls_back() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("old.db");
    let mut store = Store::open(&path)?;
    let tx = store.case_session()?;
    tx.queue_notice("card", Some("Старая новость"))?;
    tx.put("card", "сохранённое поручение")?;
    tx.finish()?;
    drop(store);
    let sql = Connection::open(&path)?;
    sql.execute_batch(
        "DROP TABLE order_calls; DROP TABLE order_notices;
         ALTER TABLE notices DROP COLUMN event;
         CREATE TABLE order_calls (conflict TEXT);
         PRAGMA user_version=17;",
    )?;
    assert!(Store::open(&path).is_err());
    assert!(sql.prepare("SELECT event FROM notices").is_err());
    assert!(sql.prepare("SELECT * FROM order_notices").is_err());
    sql.execute_batch("DROP TABLE order_calls")?;
    drop(sql);
    for _ in 0..2 {
        let mut db = Store::open(&path)?;
        let tx = db.case_session()?;
        assert_eq!(tx.load("card")?.as_deref(), Some("сохранённое поручение"));
        assert!(tx.notices("card")?[0].event.is_none());
        tx.queue_order("card", "ticket", false)?;
        let delivery = tx.order_delivery("card", "ticket")?.unwrap();
        if delivery.dispatch.is_none() {
            let id = tx.begin_text("card", None, "owner", "at", "срок")?;
            tx.include_order(id, "card", "ticket")?;
        }
        assert_eq!(tx.dispatches("card")?.len(), 1);
        tx.finish()?;
    }
    Ok(())
}

#[test]
fn interrupted_order_delivery() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("orders.db");
    let mut store = Store::open(&path)?;
    let tx = store.case_session()?;
    tx.queue_order("card", "one", false)?;
    drop(tx);
    let tx = store.case_session()?;
    assert!(tx.order_delivery("card", "one")?.is_none());
    let dispatch = tx.begin_text("card", None, "owner", "at", "two")?;
    for ticket in ["one", "two", "three"] {
        tx.queue_order("card", ticket, false)?;
        tx.include_order(dispatch, "card", ticket)?;
    }
    assert!(tx.begin_order_file("card", "one", "owner", "at")?.is_none());
    tx.finish()?;
    store
        .case_session()?
        .text_reply(dispatch, Outcome::Accepted)?;
    let tx = store.case_session()?;
    assert!(tx.begin_order_file("card", "one", "other", "at")?.is_none());
    tx.begin_order_file("card", "one", "owner", "at")?.unwrap();
    tx.finish()?;
    drop(store);
    let mut store = Store::open(&path)?;
    let tx = store.case_session()?;
    assert!(tx.uncertain()?);
    assert!(tx.begin_order_file("card", "one", "owner", "at")?.is_none());
    let other = tx.begin_order_file("card", "two", "owner", "at")?.unwrap();
    tx.finish()?;
    store
        .case_session()?
        .order_file_reply(other, Outcome::Accepted)?;
    let tx = store.case_session()?;
    assert_eq!(tx.dispatches("card")?[0].attachments, 1);
    tx.skip_files("card")?;
    tx.queue_order("card", "three", false)?;
    assert!(
        tx.begin_order_file("card", "three", "owner", "at")?
            .is_none()
    );
    tx.finish()
}

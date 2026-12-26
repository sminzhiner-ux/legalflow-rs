use legalflow_storage::{Outcome, Store};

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
    assert!(tx.begin_order_file("card", "three", "owner", "at")?.is_none());
    tx.finish()
}

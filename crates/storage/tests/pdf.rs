//! На подготовленных записях из раздела 6 проверяем общую транзакцию,
//! а чтение настоящих байтов - в приложении.
use legalflow_hearings::Identity;
use legalflow_matching::{Entry, pdf::Matched};
use legalflow_storage::Store;
use rusqlite::Connection;
use serde_json::Value;
use std::path::Path;

fn version(path: &Path) -> u32 {
    Connection::open(path)
        .unwrap()
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap()
}

fn time(path: &Path, id: &Identity) -> String {
    let mut db = Store::read_only(path).unwrap();
    let h = db.load(id).unwrap();
    let now = "2030-01-15T06:00:00Z".parse().unwrap();
    let file = h.hearing().calendar(now).unwrap();
    file.lines()
        .find_map(|s| s.strip_prefix("DTSTART:"))
        .unwrap()
        .to_owned()
}

#[test]
fn failed_queue_insert_rolls_back_the_card_fact_and_time_then_retries_once() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("case.db");
    let sample: Value =
        serde_json::from_str(include_str!("../../../examples/automatic.json")).unwrap();
    let id: Identity = serde_json::from_value(sample["hearing"].clone()).unwrap();
    let entries: Vec<Entry> = serde_json::from_value(sample["reports"].clone()).unwrap();
    let Entry::Sourced(text) = &entries[2] else {
        panic!("В примере ожидается текст определения");
    };
    let matched = Matched {
        id: &id,
        record: text.clone(),
        warning: None,
    };
    {
        let mut db = Store::open(&path).unwrap();
        db.record(&id, 1, &entries[0]).unwrap();
        db.record(&id, 2, &entries[1]).unwrap();
        let tx = db.case_session().unwrap();
        tx.retire(&id).unwrap();
        tx.save(&id.key(), "КАД").unwrap();
    }
    {
        let sql = Connection::open(&path).unwrap();
        sql.pragma_update(None, "user_version", 11).unwrap();
        sql.execute_batch(
            "CREATE TRIGGER interruption BEFORE INSERT ON pending BEGIN
                 SELECT RAISE(ABORT,'stop');
             END;",
        )
        .unwrap();
    }
    assert_eq!(time(&path, &id), "20300128T070000Z");
    assert_eq!(version(&path), 11);
    {
        let mut db = Store::open(&path).unwrap();
        let tx = db.case_session().unwrap();
        tx.put(&id.key(), "PDF").unwrap();
        let failure = tx.record_text(&matched).unwrap_err();
        assert!(failure.to_string().contains("stop"));
    }
    assert_eq!(version(&path), 12);
    assert_eq!(time(&path, &id), "20300128T070000Z");
    Connection::open(&path)
        .unwrap()
        .execute_batch("DROP TRIGGER interruption")
        .unwrap();
    for attempt in 0..2 {
        let mut db = Store::open(&path).unwrap();
        let tx = db.case_session().unwrap();
        if attempt == 0 {
            assert_eq!(tx.load(&id.key()).unwrap().as_deref(), Some("КАД"));
            assert!(tx.pending(&id).unwrap().is_empty());
            assert_eq!(tx.hearing(&id).unwrap().0.records().count(), 2);
        }
        tx.record_text(&matched).unwrap();
        assert_eq!(tx.pending(&id).unwrap().len(), 1);
        assert_eq!(tx.hearing(&id).unwrap().0.records().count(), 3);
        tx.save(&id.key(), "PDF").unwrap();
    }
    assert_eq!(time(&path, &id), "20300128T080000Z");
    let mut db = Store::open(&path).unwrap();
    let tx = db.case_session().unwrap();
    assert_eq!(tx.load(&id.key()).unwrap().as_deref(), Some("PDF"));
    assert_eq!(tx.pending(&id).unwrap().len(), 1);
}

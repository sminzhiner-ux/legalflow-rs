//! На подготовленных записях из раздела 6 проверяем общую транзакцию,
//! а чтение настоящих байтов - в приложении.
mod prior;
use legalflow_hearings::Identity;
use legalflow_matching::Entry;
use legalflow_matching::pdf::{Document, Row, Text};
use legalflow_storage::Store;
use rusqlite::Connection;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::path::Path;

const CARD: &str = r#"{"source":"КАД"}"#;
const CHECKED: &str = r#"{"source":"PDF"}"#;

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
    {
        let mut db = Store::open(&path).unwrap();
        db.record(&id, 1, &entries[0]).unwrap();
        db.record(&id, 2, &entries[1]).unwrap();
        let tx = db.case_session().unwrap();
        tx.retire(&id).unwrap();
        tx.save(&id.key(), CARD).unwrap();
    }
    {
        prior::remove_delivery_tables(&path);
        let sql = Connection::open(&path).unwrap();
        sql.pragma_update(None, "user_version", 11).unwrap();
        sql.execute_batch(
            "ALTER TABLE kad_pauses DROP COLUMN recovery;
             CREATE TRIGGER interruption BEFORE INSERT ON pending BEGIN
                 SELECT RAISE(ABORT,'stop');
             END;",
        )
        .unwrap();
    }
    assert_eq!(time(&path, &id), "20300128T070000Z");
    assert_eq!(version(&path), 11);
    let histories = [Store::read_only(&path).unwrap().load(&id).unwrap()];
    let input = Document {
        case_key: "romashka5.first.demo",
        section: None,
        stage: "Первая инстанция",
        event: "a2",
        digest: &text.record_id,
        events: &BTreeSet::from(["a2".to_owned()]),
        received_at: text.received_at,
    };
    let rows = [Row {
        date: text.act_date,
        section: None,
        session: Some(("automatic", 2)),
        disputed: false,
    }];
    let extracted: Text = serde_json::from_value(json!({
        "numbers":[id.number], "findings":[{
            "kind":"move", "page":2, "quote":text.act,
            "day":"2030-01-28", "at":"11:00:00", "previous":"2030-01-25"
        }]
    }))
    .unwrap();
    let matched = input.reconcile(&extracted, &rows, &histories).unwrap();
    assert_eq!(matched.record().decision, text.decision);
    {
        let mut db = Store::open(&path).unwrap();
        let tx = db.case_session().unwrap();
        tx.put(&id.key(), CHECKED).unwrap();
        let failure = tx.record_text(&matched, true).unwrap_err();
        assert!(failure.to_string().contains("stop"));
    }
    assert_eq!(version(&path), 21);
    assert_eq!(time(&path, &id), "20300128T070000Z");
    Connection::open(&path)
        .unwrap()
        .execute_batch("DROP TRIGGER interruption")
        .unwrap();
    for attempt in 0..2 {
        let mut db = Store::open(&path).unwrap();
        let tx = db.case_session().unwrap();
        if attempt == 0 {
            assert_eq!(tx.load(&id.key()).unwrap().as_deref(), Some(CARD));
            assert!(tx.pending(&id).unwrap().is_empty());
            assert_eq!(tx.hearing(&id).unwrap().0.records().count(), 2);
        }
        tx.record_text(&matched, true).unwrap();
        assert_eq!(tx.pending(&id).unwrap().len(), 1);
        assert_eq!(tx.hearing(&id).unwrap().0.records().count(), 3);
        tx.save(&id.key(), CHECKED).unwrap();
    }
    assert_eq!(time(&path, &id), "20300128T080000Z");
    let mut db = Store::open(&path).unwrap();
    let tx = db.case_session().unwrap();
    assert_eq!(tx.load(&id.key()).unwrap().as_deref(), Some(CHECKED));
    assert_eq!(tx.pending(&id).unwrap().len(), 1);
}

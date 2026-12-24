use legalflow_storage::Store;
use rusqlite::Connection;

#[test]
fn new_owner_never_inherits_previous_owners_case_access() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = Store::open(&dir.path().join("demo.db")).unwrap();
    let tx = db.case_session().unwrap();
    tx.telegram_bind(101, 101).unwrap();
    tx.telegram_set_case_access("demo", true).unwrap();
    tx.telegram_bind(102, 102).unwrap();
    assert!(!tx.telegram_authorized(102, 102, true, "demo").unwrap());
    tx.telegram_set_case_access("demo", true).unwrap();
    tx.telegram_revoke_binding().unwrap();
    tx.finish().unwrap();
    drop(db);

    let mut db = Store::open(&dir.path().join("demo.db")).unwrap();
    let tx = db.case_session().unwrap();
    tx.telegram_bind(103, 103).unwrap();
    assert!(!tx.telegram_authorized(103, 103, true, "demo").unwrap());
    tx.telegram_set_case_access("demo", true).unwrap();
    assert!(tx.telegram_authorized(103, 103, true, "demo").unwrap());
    tx.finish().unwrap();
}

#[test]
fn pending_updates_cannot_be_replayed_after_rebinding() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = Store::open(&dir.path().join("demo.db")).unwrap();
    let tx = db.case_session().unwrap();
    tx.telegram_bind(101, 101).unwrap();
    tx.telegram_accept_updates(&[(7, "{}".into())]).unwrap();
    tx.telegram_revoke_binding().unwrap();
    tx.telegram_bind(102, 102).unwrap();
    assert!(tx.telegram_pending_updates().unwrap().is_empty());
    assert_eq!(tx.telegram_offset().unwrap(), 8);
    tx.telegram_accept_updates(&[(7, "{}".into())]).unwrap();
    assert!(tx.telegram_pending_updates().unwrap().is_empty());
    tx.finish().unwrap();
}

#[test]
fn late_poll_result_does_not_cross_binding_generation() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = Store::open(&dir.path().join("demo.db")).unwrap();
    let tx = db.case_session().unwrap();
    tx.telegram_bind(101, 101).unwrap();
    let generation = tx.telegram_binding().unwrap().unwrap().generation;
    tx.telegram_bind(102, 102).unwrap();
    assert!(
        !tx.telegram_accept_updates_for_binding(generation, &[(7, "{}".into())])
            .unwrap()
    );
    assert_eq!(tx.telegram_offset().unwrap(), 0);
    assert!(tx.telegram_pending_updates().unwrap().is_empty());
    tx.finish().unwrap();
}

#[test]
fn binding_case_rights_and_buttons_are_independent_and_revocable() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("demo.db");
    let mut db = Store::open(&path).unwrap();
    let tx = db.case_session().unwrap();
    tx.telegram_set_case_access("demo.first.court", true)
        .unwrap();
    assert!(
        !tx.telegram_authorized(101, 101, true, "demo.first.court")
            .unwrap()
    );
    assert!(tx.telegram_bind(101, -100).is_err());
    tx.telegram_bind(101, 101).unwrap();
    assert!(tx.telegram_authorized(101, 101, true, "demo.first.court").unwrap());
    assert!(
        !tx.telegram_authorized(102, 101, true, "demo.first.court")
            .unwrap()
    );
    assert!(
        !tx.telegram_authorized(101, 101, false, "demo.first.court")
            .unwrap()
    );
    assert!(
        !tx.telegram_authorized(101, 101, true, "demo.second.court")
            .unwrap()
    );
    tx.telegram_button("v1:first", "demo.first.court", "monitor")
        .unwrap();
    assert!(
        tx.telegram_take_button("v1:first", 102, 101, true)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        tx.telegram_take_button("v1:first", 101, 101, true).unwrap(),
        Some(("demo.first.court".into(), "monitor".into()))
    );
    assert!(
        tx.telegram_take_button("v1:first", 101, 101, true)
            .unwrap()
            .is_none()
    );
    tx.telegram_button("v1:revoked", "demo.first.court", "calendar")
        .unwrap();
    tx.telegram_set_case_access("demo.first.court", false)
        .unwrap();
    tx.telegram_set_case_access("demo.first.court", true)
        .unwrap();
    assert!(
        tx.telegram_take_button("v1:revoked", 101, 101, true)
            .unwrap()
            .is_none()
    );
    tx.telegram_button("v1:old", "demo.first.court", "calendar")
        .unwrap();
    tx.telegram_revoke_binding().unwrap();
    assert!(
        !tx.telegram_authorized(101, 101, true, "demo.first.court")
            .unwrap()
    );
    tx.telegram_bind(101, 101).unwrap();
    assert!(
        tx.telegram_take_button("v1:old", 101, 101, true)
            .unwrap()
            .is_none()
    );
    tx.finish().unwrap();
}

#[test]
fn interrupted_button_action_rolls_back_button_and_case_change() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("demo.db");
    let mut db = Store::open(&path).unwrap();
    let tx = db.case_session().unwrap();
    tx.telegram_bind(101, 101).unwrap();
    tx.telegram_set_case_access("demo", true).unwrap();
    tx.telegram_button("button", "demo", "monitor").unwrap();
    tx.finish().unwrap();
    {
        let tx = db.case_session().unwrap();
        assert!(
            tx.telegram_take_button("button", 101, 101, true)
                .unwrap()
                .is_some()
        );
        tx.put("demo", "{}").unwrap();
    }
    let tx = db.case_session().unwrap();
    assert!(tx.load("demo").unwrap().is_none());
    assert!(
        tx.telegram_take_button("button", 101, 101, true)
            .unwrap()
            .is_some()
    );
    tx.put("demo", "{}").unwrap();
    tx.finish().unwrap();
    let tx = db.case_session().unwrap();
    assert!(
        tx.telegram_take_button("button", 101, 101, true)
            .unwrap()
            .is_none()
    );
    assert_eq!(tx.load("demo").unwrap().as_deref(), Some("{}"));
    tx.finish().unwrap();
}

#[test]
fn revocation_between_text_and_file_invalidates_the_original_dispatch() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = Store::open(&dir.path().join("demo.db")).unwrap();
    let tx = db.case_session().unwrap();
    tx.telegram_bind(101, 101).unwrap();
    tx.telegram_set_case_access("demo", true).unwrap();
    let id = tx
        .begin_text("demo", None, "owner", "2030-01-15T00:00:00Z", "текст")
        .unwrap();
    tx.telegram_guard_dispatch(id, "demo").unwrap();
    assert!(tx.telegram_can_send_dispatch(id).unwrap());
    tx.telegram_set_case_access("demo", false).unwrap();
    assert!(!tx.telegram_can_send_dispatch(id).unwrap());
    tx.telegram_set_case_access("demo", true).unwrap();
    assert!(!tx.telegram_can_send_dispatch(id).unwrap());
    let next = tx
        .begin_text("demo", None, "owner", "2030-01-15T00:01:00Z", "текст")
        .unwrap();
    tx.telegram_guard_dispatch(next, "demo").unwrap();
    assert!(tx.telegram_can_send_dispatch(next).unwrap());
    tx.telegram_revoke_binding().unwrap();
    tx.telegram_bind(101, 101).unwrap();
    assert!(!tx.telegram_can_send_dispatch(next).unwrap());
    tx.finish().unwrap();
}

#[test]
fn updates_and_their_effects_survive_restart_and_rollback_together() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("demo.db");
    {
        let mut db = Store::open(&path).unwrap();
        let tx = db.case_session().unwrap();
        tx.telegram_accept_updates(&[(10, "{}".into()), (11, "{}".into())])
            .unwrap();
        tx.finish().unwrap();
    }
    {
        let mut db = Store::open(&path).unwrap();
        let tx = db.case_session().unwrap();
        assert_eq!(tx.telegram_offset().unwrap(), 12);
        assert_eq!(tx.telegram_pending_updates().unwrap().len(), 2);
        tx.telegram_complete_update(10).unwrap();
        tx.put("effect", "{}").unwrap();
        // Отмена транзакции вместе с действием.
    }
    {
        let mut db = Store::open(&path).unwrap();
        let tx = db.case_session().unwrap();
        assert_eq!(tx.telegram_pending_updates().unwrap().len(), 2);
        assert!(tx.load("effect").unwrap().is_none());
        tx.telegram_complete_update(10).unwrap();
        tx.put("effect", "{}").unwrap();
        tx.finish().unwrap();
    }
    let mut db = Store::open(&path).unwrap();
    let tx = db.case_session().unwrap();
    tx.telegram_accept_updates(&[(10, "{}".into()), (11, "{}".into())])
        .unwrap();
    assert_eq!(tx.telegram_offset().unwrap(), 12);
    let pending = tx.telegram_pending_updates().unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].id, 11);
    assert!(tx.telegram_complete_update(10).is_err());
    assert_eq!(tx.load("effect").unwrap().as_deref(), Some("{}"));
    tx.finish().unwrap();
}

#[test]
fn migration_from_fourteen_is_atomic_and_does_not_grant_access() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("demo.db");
    {
        let mut db = Store::open(&path).unwrap();
        let tx = db.case_session().unwrap();
        tx.put("existing", "{}").unwrap();
        tx.finish().unwrap();
    }
    let sql = Connection::open(&path).unwrap();
    sql.execute_batch(
        "DROP TABLE telegram_updates; DROP TABLE telegram_offset; DROP TABLE telegram_buttons;
         DROP TABLE telegram_dispatch_authorization;
         DROP TABLE telegram_case_access; DROP TABLE telegram_binding;
         PRAGMA user_version=14; CREATE TABLE telegram_buttons(other TEXT);",
    )
    .unwrap();
    drop(sql);
    assert!(Store::open(&path).is_err());
    let sql = Connection::open(&path).unwrap();
    let version: i64 = sql
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap();
    assert_eq!(version, 14);
    assert!(sql.prepare("SELECT * FROM telegram_binding").is_err());
    sql.execute_batch("DROP TABLE telegram_buttons").unwrap();
    drop(sql);
    let mut db = Store::open(&path).unwrap();
    let tx = db.case_session().unwrap();
    assert_eq!(tx.load("existing").unwrap().as_deref(), Some("{}"));
    assert!(tx.telegram_binding().unwrap().is_none());
    assert!(!tx.telegram_authorized(101, 101, true, "existing").unwrap());
    tx.finish().unwrap();
}

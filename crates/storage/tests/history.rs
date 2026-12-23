mod prior;
use legalflow_hearings::{Decision, Identity, Report, Source, Status};
use legalflow_matching::{Entry, Link};
use legalflow_storage::Store;
use rusqlite::Connection;
use std::path::Path;

fn identity(proceeding: &str) -> Identity {
    Identity {
        case_id: "demo".into(),
        proceeding_id: proceeding.into(),
        court_id: "court".into(),
        hearing_id: "session".into(),
        number: "Учебное дело Д-001".into(),
        court: "Учебный суд".into(),
    }
}

fn scheduled(source: Source, order: u32, day: u32) -> Entry {
    Entry::Legacy(Report {
        order,
        act: format!("Определение {order}"),
        source,
        decision: Decision::Scheduled {
            local: format!("2030-12-{day}T10:00:00").parse().unwrap(),
            zone: "Europe/Moscow".into(),
            room: None,
        },
    })
}

fn cancel() -> Entry {
    Entry::Legacy(Report {
        order: 3,
        source: Source::Kad,
        act: "Отмена".into(),
        decision: Decision::Cancelled {},
    })
}

// Число заседаний, подтверждений и заданий, затем позиция учебного потока.
fn saved(path: &Path) -> (i64, i64, i64, i64) {
    Connection::open(path)
        .unwrap()
        .query_row(
            "SELECT count(*), (SELECT count(*) FROM reports),
         (SELECT count(*) FROM pending), coalesce(max(position),0) FROM hearings",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .unwrap()
}

#[test]
fn both_source_orders_and_retries_keep_one_event() {
    for sources in [[Source::Kad, Source::Mail], [Source::Mail, Source::Kad]] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("demo.db");
        let id = identity("a");
        for (pos, source) in [
            (1, sources[0]),
            (2, sources[1]),
            (2, sources[1]),
            (3, sources[0]),
        ] {
            let report = scheduled(source, 1, 25);
            let (_, change) = Store::open(&path)
                .unwrap()
                .record(&id, pos, &report)
                .unwrap();
            assert_eq!(change.is_some(), pos == 1);
        }
        let history = Store::read_only(&path).unwrap().load(&id).unwrap();
        assert_eq!(history.hearing().current_facts().count(), 2);
        assert_eq!(saved(&path), (1, 2, 1, 3));
    }
}

#[test]
fn room_confirmation_enriches_the_plan_without_a_second_notification() {
    let kad = scheduled(Source::Kad, 1, 25);
    let mut mail = scheduled(Source::Mail, 1, 25);
    if let Entry::Legacy(report) = &mut mail
        && let Decision::Scheduled { room, .. } = &mut report.decision
    {
        *room = Some("зал 4".into());
    }
    for reports in [[&kad, &mail], [&mail, &kad]] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("demo.db");
        let id = identity("a");
        let mut db = Store::open(&path).unwrap();
        db.record(&id, 1, reports[0]).unwrap();
        db.record(&id, 2, reports[1]).unwrap();
        drop(db);
        let h = Store::read_only(&path).unwrap().load(&id).unwrap();
        let now = "2030-12-01T00:00:00Z".parse().unwrap();
        let hearing = h.hearing();
        assert!(hearing.upcoming(now).unwrap().label().contains("зал 4"));
        assert!(hearing.calendar(now).unwrap().contains("зал 4"));
        assert_eq!(saved(&path), (1, 2, 1, 2));
    }
}

#[test]
fn move_cancel_late_mail_and_independent_proceeding() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("demo.db");
    let a = identity("a");
    let b = identity("b");
    let now = "2030-12-01T00:00:00Z".parse().unwrap();
    let load = |id| Store::read_only(&path).unwrap().load(id).unwrap();
    let record = |id, pos, report| {
        Store::open(&path)
            .unwrap()
            .record(id, pos, &report)
            .unwrap()
    };
    for id in [&a, &b] {
        record(id, 1, scheduled(Source::Kad, 1, 25));
    }
    let first = load(&a).hearing().calendar(now).unwrap();
    let other = load(&b).hearing().calendar(now).unwrap();
    record(&a, 2, scheduled(Source::Kad, 2, 28));
    let moved = load(&a);
    let hearing = moved.hearing();
    assert!(
        hearing
            .upcoming(now)
            .unwrap()
            .label()
            .contains("28.12.2030")
    );
    let new = hearing.calendar(now).unwrap();
    for file in [&first, &new] {
        assert!(file.contains("UID:demo.a.court.session@legalflow.invalid"));
    }
    assert!(first.contains("SEQUENCE:1") && first.contains("DTSTART:20301225"));
    assert!(new.contains("SEQUENCE:2") && new.contains("DTSTART:20301228"));
    assert!(!new.contains("20301225"));
    record(&a, 3, cancel());
    assert!(record(&a, 4, scheduled(Source::Mail, 1, 25)).1.is_none());
    let cancelled = load(&a);
    let hearing = cancelled.hearing();
    assert_eq!(hearing.status(), Status::Cancelled);
    assert!(hearing.upcoming(now).is_none() && hearing.calendar(now).is_none());
    assert_eq!(load(&b).hearing().calendar(now).unwrap(), other);
    assert_eq!(saved(&path), (2, 5, 4, 4));
}

#[test]
fn conflicting_time_survives_restart_and_blocks_calendar() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("demo.db");
    let id = identity("a");
    let mut second = scheduled(Source::Mail, 1, 25);
    if let Entry::Legacy(report) = &mut second
        && let Decision::Scheduled { local, .. } = &mut report.decision
    {
        *local = "2030-12-25T11:00:00".parse().unwrap();
    }
    {
        let mut db = Store::open(&path).unwrap();
        db.record(&id, 1, &scheduled(Source::Kad, 1, 25)).unwrap();
        db.record(&id, 2, &second).unwrap();
    }
    let h = Store::read_only(&path).unwrap().load(&id).unwrap();
    let h = h.hearing();
    assert_eq!(h.status(), Status::Review);
    assert_eq!(h.current_facts().count(), 2);
    assert!(
        h.calendar("2030-12-01T00:00:00Z".parse().unwrap())
            .is_none()
    );
}

#[test]
fn interrupted_write_rolls_back_and_committed_retry_is_safe() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("demo.db");
    let id = identity("a");
    let initial = scheduled(Source::Kad, 1, 25);
    Store::open(&path)
        .unwrap()
        .record(&id, 1, &initial)
        .unwrap();
    let copy = dir.path().join("backup.db");
    std::fs::copy(&path, &copy).unwrap();
    Connection::open(&path)
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER interrupt BEFORE INSERT ON pending BEGIN
             SELECT RAISE(ABORT, 'test'); END;",
        )
        .unwrap();
    assert!(
        Store::open(&path)
            .unwrap()
            .record(&id, 2, &cancel())
            .is_err()
    );
    assert_eq!(saved(&path), (1, 1, 1, 1));
    let load = |file| Store::read_only(file).unwrap().load(&id).unwrap();
    assert!(matches!(
        load(&path).hearing().status(),
        Status::Scheduled(_)
    ));
    Connection::open(&path)
        .unwrap()
        .execute_batch("DROP TRIGGER interrupt")
        .unwrap();
    for _ in 0..2 {
        Store::open(&path)
            .unwrap()
            .record(&id, 2, &cancel())
            .unwrap();
        assert_eq!(saved(&path), (1, 2, 2, 2));
    }
    assert_eq!(load(&path).hearing().status(), Status::Cancelled);
    let restored = dir.path().join("restored.db");
    std::fs::copy(copy, &restored).unwrap();
    let history = Store::open(&restored).unwrap().load(&id).unwrap();
    assert!(matches!(history.hearing().status(), Status::Scheduled(_)));
    assert_eq!(saved(&restored), (1, 1, 1, 1));
}

#[test]
fn retry_must_match_the_report_at_the_same_position() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("demo.db");
    let id = identity("a");
    let first = scheduled(Source::Kad, 1, 25);
    let mut db = Store::open(&path).unwrap();
    db.record(&id, 1, &first).unwrap();
    db.record(&id, 2, &cancel()).unwrap();
    db.record(&id, 3, &first).unwrap();
    drop(db);
    let mut db = Store::open(&path).unwrap();
    assert!(db.record(&id, 2, &first).is_err());
    assert!(db.record(&id, 3, &cancel()).is_err());
    assert!(db.record(&id, 3, &first).unwrap().1.is_none());
    assert_eq!(saved(&path), (1, 2, 2, 3));
}

#[test]
fn invalid_position_or_inconsistent_snapshot_blocks_processing() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("demo.db");
    let id = identity("a");
    let mut db = Store::open(&path).unwrap();
    db.record(&id, 1, &scheduled(Source::Kad, 1, 25)).unwrap();
    assert!(db.record(&id, 1, &cancel()).is_err());
    assert!(db.record(&id, 3, &cancel()).is_err());
    assert_eq!(saved(&path), (1, 1, 1, 1));
    Connection::open(&path)
        .unwrap()
        .execute("UPDATE hearings SET state='{}'", [])
        .unwrap();
    assert!(db.load(&id).is_err());
    assert!(db.record(&id, 2, &cancel()).is_err());
    assert_eq!(saved(&path), (1, 1, 1, 1));
}

#[test]
fn upgrade_recovers_only_unambiguous_positions_and_preserves_a_copy() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("old.db");
    let copy = dir.path().join("copy.db");
    let id = identity("a");
    let initial = scheduled(Source::Kad, 1, 25);
    {
        let mut db = Store::open(&path).unwrap();
        db.record(&id, 1, &initial).unwrap();
        db.record(&id, 2, &cancel()).unwrap();
    }
    prior::remove_delivery_tables(&path);
    Connection::open(&path)
        .unwrap()
        .execute_batch(
            "DROP TABLE mail_receipts; DROP TABLE kad_pauses; DROP TABLE cases; DROP TABLE attempts; DROP TABLE positions; DROP TABLE source_positions; DROP TABLE checks;
             PRAGMA user_version=1",
        )
        .unwrap();
    std::fs::copy(&path, &copy).unwrap();
    let mut db = Store::open(&path).unwrap();
    assert!(db.record(&id, 2, &initial).is_err());
    assert!(db.record(&id, 2, &cancel()).unwrap().1.is_none());
    assert_eq!(saved(&path), (1, 2, 2, 2));
    let restored = Store::read_only(&copy).unwrap().load(&id).unwrap();
    assert_eq!(restored.hearing().status(), Status::Cancelled);
    // Раньше повторы увеличивали позицию, но оставляли один экземпляр сведений.
    Connection::open(&copy)
        .unwrap()
        .execute("UPDATE hearings SET position=3", [])
        .unwrap();
    let before = std::fs::read(&copy).unwrap();
    assert!(Store::open(&copy).is_err());
    assert_eq!(before, std::fs::read(&copy).unwrap());
}

#[test]
fn unknown_or_unrelated_database_is_not_modified() {
    let dir = tempfile::tempdir().unwrap();
    for version in [0, 16] {
        let path = dir.path().join(format!("{version}.db"));
        let sql = if version == 0 {
            "CREATE TABLE other (id INTEGER)"
        } else {
            Store::open(&path).unwrap();
            "PRAGMA user_version=16"
        };
        Connection::open(&path).unwrap().execute_batch(sql).unwrap();
        let before = std::fs::read(&path).unwrap();
        assert!(Store::open(&path).is_err());
        assert!(Store::read_only(&path).is_err());
        assert_eq!(before, std::fs::read(&path).unwrap());
    }
}

fn acts() -> Vec<Entry> {
    let mut data: serde_json::Value =
        serde_json::from_str(include_str!("../../../examples/acts.json")).unwrap();
    serde_json::from_value(data["reports"].take()).unwrap()
}

#[test]
fn one_warning_for_act_time_and_no_duplicate_after_reopen() {
    for positions in [[0, 1, 2, 2, 1], [0, 2, 1, 1, 2]] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("automatic.db");
        let id = identity("a");
        let mut data: serde_json::Value =
            serde_json::from_str(include_str!("../../../examples/automatic.json")).unwrap();
        let entries: Vec<Entry> = serde_json::from_value(data["reports"].take()).unwrap();
        for (index, entry) in positions.into_iter().enumerate() {
            let mut db = Store::open(&path).unwrap();
            let (_, change) = db.record(&id, index as u32 + 1, &entries[entry]).unwrap();
            assert_eq!(change.is_some(), index < 3);
        }
        let history = Store::read_only(&path).unwrap().load(&id).unwrap();
        let now = "2030-01-20T00:00:00Z".parse().unwrap();
        let file = history.hearing().calendar(now).unwrap();
        assert!(file.contains("DTSTART:20300128T080000Z"));
        assert_eq!(saved(&path), (1, 3, 3, 5));
        let mut db = Store::open(&path).unwrap();
        db.record(&id, 6, &cancel()).unwrap();
        assert!(db.load(&id).unwrap().hearing().calendar(now).is_none());
    }
}

#[test]
fn review_is_atomic_per_proceeding_and_retries_do_not_enqueue_again() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("review.db");
    let mut data: serde_json::Value =
        serde_json::from_str(include_str!("../../../examples/review.json")).unwrap();
    let reports = data["reports"].as_array_mut().unwrap();
    let edit = reports.pop().unwrap();
    let entries: Vec<Entry> = serde_json::from_value(data["reports"].take()).unwrap();
    let a = identity("a");
    let b = identity("b");
    let mut db = Store::open(&path).unwrap();
    for id in [&a, &b] {
        for (i, entry) in entries.iter().enumerate() {
            db.record(id, i as u32 + 1, entry).unwrap();
        }
    }
    drop(db);
    let conn = Connection::open(&path).unwrap();
    prior::remove_delivery_tables(&path);
    conn.execute_batch(
        "DROP TABLE mail_receipts; DROP TABLE kad_pauses; DROP TABLE cases; DROP TABLE attempts; DROP TABLE source_positions; DROP TABLE checks; PRAGMA user_version=3;
         CREATE TRIGGER interrupt BEFORE INSERT ON pending BEGIN
         SELECT RAISE(ABORT,'stop'); END;",
    )
    .unwrap();
    // Представление письма в версии 3. Проверяем чтение и повтор на той же позиции.
    let mail = concat!(
        r#"{"source":"mail","record_id":"m2","received_at":"2030-01-11T10:00:00Z","#,
        r#""act":"Об отложении судебного заседания","act_date":"2030-01-10","#,
        r#""act_id":"a2","order":2,"decision":{"kind":"scheduled","#,
        r#""local":"2030-01-28T11:00:00","zone":"Europe/Moscow","room":null}}"#
    );
    conn.execute("UPDATE reports SET payload=?1 WHERE id=3", [mail])
        .unwrap();
    let load = |id| Store::read_only(&path).unwrap().load(id).unwrap();
    assert_eq!(load(&a).hearing().status(), Status::Review);
    let mut db = Store::open(&path).unwrap();
    assert!(db.record(&a, 3, &entries[2]).unwrap().1.is_none());
    let choice: Entry = serde_json::from_value(edit).unwrap();
    assert!(db.record(&a, 4, &choice).is_err());
    assert_eq!(saved(&path), (2, 6, 6, 3));
    assert_eq!(load(&a).hearing().status(), Status::Review);
    conn.execute_batch("DROP TRIGGER interrupt").unwrap();
    assert!(db.record(&a, 4, &choice).unwrap().1.is_some());
    drop(db);
    let mut db = Store::open(&path).unwrap();
    for (pos, entry) in [(4, &choice), (5, &entries[2]), (6, &choice)] {
        assert!(db.record(&a, pos, entry).unwrap().1.is_none());
    }
    assert_eq!(saved(&path), (2, 7, 7, 6));
    assert_eq!(load(&b).hearing().status(), Status::Review);
    let now = "2030-01-20T00:00:00Z".parse().unwrap();
    let file = load(&a).hearing().calendar(now).unwrap();
    assert!(file.contains("SEQUENCE:3") && file.contains("DTSTART:20300128T080000Z"));
    let mut pdf = entries[1].clone();
    if let Entry::Sourced(record) = &mut pdf {
        record.source = Source::Pdf;
    }
    assert!(db.record(&a, 7, &pdf).unwrap().1.is_some());
    assert!(db.record(&a, 8, &pdf).unwrap().1.is_none());
    assert!(load(&a).hearing().calendar(now).is_none());
    assert_eq!(saved(&path), (2, 8, 8, 8));
    db.record(&a, 9, &scheduled(Source::Kad, 3, 29)).unwrap();
    let moved = load(&a).hearing().calendar(now).unwrap();
    assert!(moved.contains("SEQUENCE:4") && moved.contains("DTSTART:20301229"));
}

#[test]
fn matching_survives_retries_and_reversed_sources() {
    for positions in [[0, 1, 2, 3, 4, 2, 4], [0, 2, 1, 3, 4, 2, 4]] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("acts.db");
        let id = identity("a");
        let entries = acts();
        for (index, entry) in positions.into_iter().enumerate() {
            let pos = index as u32 + 1;
            let mut db = Store::open(&path).unwrap();
            let (_, change) = db.record(&id, pos, &entries[entry]).unwrap();
            assert_eq!(change.is_some(), pos <= 2);
            assert!(db.record(&id, pos, &entries[entry]).unwrap().1.is_none());
        }
        let history = Store::read_only(&path).unwrap().load(&id).unwrap();
        assert_eq!(saved(&path), (1, 5, 2, 7));
        let matched: Vec<_> = history
            .records()
            .filter(|(_, link)| matches!(link, Link::Confirmed { .. }))
            .collect();
        assert_eq!(matched.len(), 4);
        for key in ["a1", "a2"] {
            let records = matched
                .iter()
                .filter(|(r, _)| r.act_id.as_deref() == Some(key));
            assert_eq!(records.count(), 2);
        }
        let (record, _) = history
            .records()
            .find(|(_, link)| matches!(link, Link::Unconfirmed(_)))
            .unwrap();
        assert_eq!(record.record_id, "m3");
        let h = history.hearing();
        assert_eq!(h.current_facts().count(), 2);
        let file = h.calendar("2030-01-20T00:00:00Z".parse().unwrap()).unwrap();
        assert!(file.contains("DTSTART:20300128T070000Z"));
        assert!(file.contains("SEQUENCE:2"));
    }
}

#[test]
fn uncertain_keys_never_supply_a_new_order_or_merge_acts() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("acts.db");
    let id = identity("a");
    let entries = acts();
    let mut db = Store::open(&path).unwrap();
    db.record(&id, 1, &entries[0]).unwrap();
    let Entry::Sourced(second) = &entries[1] else {
        unreachable!()
    };
    for (pos, key, order) in [
        (2, Some("a1"), Some(2)),
        (3, Some("a2"), Some(1)),
        (4, Some("a2"), None),
        (5, None, Some(1)),
        (6, Some("a2"), Some(2)),
    ] {
        let mut record = second.clone();
        record.record_id = if pos == 6 {
            "k1".into()
        } else {
            format!("r{pos}")
        };
        record.act_id = key.map(str::to_owned);
        record.order = order;
        let (_, change) = db.record(&id, pos, &Entry::Sourced(record)).unwrap();
        assert!(change.is_none());
    }
    drop(db);
    let history = Store::read_only(&path).unwrap().load(&id).unwrap();
    let unconfirmed = history
        .records()
        .filter(|(_, link)| matches!(link, Link::Unconfirmed(_)));
    assert_eq!(unconfirmed.count(), 5);
    assert_eq!(history.hearing().current_facts().count(), 1);
    assert_eq!(saved(&path), (1, 6, 1, 6));
}

#[test]
fn version_two_preserves_payload_positions_and_backup() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("version2.db");
    let copy = dir.path().join("copy.db");
    let id = identity("a");
    let first = scheduled(Source::Kad, 1, 25);
    let mut db = Store::open(&path).unwrap();
    db.record(&id, 1, &first).unwrap();
    db.record(&id, 2, &first).unwrap();
    drop(db);
    let conn = Connection::open(&path).unwrap();
    prior::remove_delivery_tables(&path);
    let downgrade = "DROP TABLE mail_receipts; DROP TABLE kad_pauses; DROP TABLE cases; DROP TABLE attempts; DROP TABLE source_positions; DROP TABLE checks; PRAGMA user_version=2";
    conn.execute_batch(downgrade).unwrap();
    let payload: String = conn
        .query_row("SELECT payload FROM reports", [], |r| r.get(0))
        .unwrap();
    assert_eq!(
        payload,
        r#"{"order":1,"act":"Определение 1","source":"kad","decision":{"kind":"scheduled","local":"2030-12-25T10:00:00","zone":"Europe/Moscow","room":null}}"#
    );
    drop(conn);
    std::fs::copy(&path, &copy).unwrap();
    let mut db = Store::open(&path).unwrap();
    assert!(db.record(&id, 2, &first).unwrap().1.is_none());
    let mut wrong = scheduled(Source::Mail, 2, 28);
    if let Entry::Legacy(report) = &mut wrong {
        report.act = "Определение 1".into();
    }
    assert!(db.record(&id, 3, &wrong).is_err());
    db.record(&id, 3, &acts()[1]).unwrap();
    drop(db);
    let restored = Store::read_only(&copy).unwrap().load(&id).unwrap();
    let updated = Store::read_only(&path).unwrap().load(&id).unwrap();
    assert_eq!(restored.records().count(), 0);
    assert_eq!(updated.records().count(), 1);
    assert_eq!(saved(&copy), (1, 1, 1, 2));
    assert_eq!(saved(&path), (1, 2, 2, 3));
    for (file, expected) in [(&copy, 2), (&path, 15)] {
        let version: i64 = Connection::open(file)
            .unwrap()
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(version, expected);
    }
}

fn check(source: Source, day: u8, reports: Vec<Entry>) -> legalflow_matching::Check {
    legalflow_matching::Check {
        source,
        at: format!("2030-12-{day}T06:00:00Z").parse().unwrap(),
        reports: Some(reports),
        error: None,
    }
}

#[test]
fn interrupted_check_retries_without_losing_mail_or_duplicating_move() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("checks.db");
    let id = identity("a");
    let other = identity("b");
    let open = || Store::open(&path).unwrap();
    let first = scheduled(Source::Kad, 1, 25);
    let moved = scheduled(Source::Mail, 2, 28);
    let mut kad = check(Source::Kad, 10, vec![first.clone()]);
    open().check(&id, &kad).unwrap();
    open().check(&other, &kad).unwrap();
    let mut failed = check(Source::Kad, 11, vec![]);
    failed.reports = None;
    failed.error = Some("Нет соединения".into());
    open().check(&id, &failed).unwrap();
    let mail = check(Source::Mail, 12, vec![moved.clone()]);
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch(
        "CREATE TRIGGER interrupt BEFORE INSERT ON source_positions BEGIN
         SELECT RAISE(ABORT,'stop'); END;",
    )
    .unwrap();
    assert!(open().check(&id, &mail).is_err());
    assert!(open().progress(&id, Source::Mail).unwrap().is_none());
    assert_eq!(saved(&path), (2, 2, 2, 1));
    conn.execute_batch("DROP TRIGGER interrupt").unwrap();
    assert_eq!(open().check(&id, &mail).unwrap().1.len(), 1);
    assert!(open().check(&id, &mail).unwrap().1.is_empty());
    let progress = open().progress(&id, Source::Kad).unwrap().unwrap();
    assert_eq!(progress.success, Some(kad.at));
    assert_eq!(progress.error, failed.error);
    assert!(open().progress(&other, Source::Mail).unwrap().is_none());
    let same = scheduled(Source::Kad, 2, 28);
    kad = check(Source::Kad, 13, vec![first.clone(), same.clone()]);
    assert!(open().check(&id, &kad).unwrap().1.is_empty());
    assert_eq!(saved(&path), (2, 4, 3, 3));
    let wrong = check(Source::Kad, 14, vec![same.clone()]);
    assert!(open().check(&id, &wrong).is_err());
    kad = check(Source::Kad, 15, vec![first, same, cancel()]);
    open().check(&id, &kad).unwrap();
    let late = check(
        Source::Mail,
        16,
        vec![moved, scheduled(Source::Mail, 1, 25)],
    );
    let (history, changes) = open().check(&id, &late).unwrap();
    assert!(changes.is_empty());
    assert_eq!(history.hearing().status(), Status::Cancelled);
    assert!(history.hearing().calendar(late.at).is_none());
    let independent = open().load(&other).unwrap();
    assert!(independent.hearing().calendar(late.at).is_some());
    assert_eq!(saved(&path), (2, 6, 4, 5));
}

#[test]
fn version_four_copy_and_manual_choice_survive_independent_checks() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("old.db");
    let copy = dir.path().join("copy.db");
    let id = identity("a");
    let mut data: serde_json::Value =
        serde_json::from_str(include_str!("../../../examples/review.json")).unwrap();
    let entries: Vec<Entry> = serde_json::from_value(data["reports"].take()).unwrap();
    let mut db = Store::open(&path).unwrap();
    for (i, entry) in entries.iter().enumerate() {
        db.record(&id, i as u32 + 1, entry).unwrap();
    }
    drop(db);
    prior::remove_delivery_tables(&path);
    let downgrade = "DROP TABLE mail_receipts; DROP TABLE kad_pauses; DROP TABLE cases; DROP TABLE attempts; DROP TABLE source_positions; DROP TABLE checks; PRAGMA user_version=4";
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch(downgrade).unwrap();
    drop(conn);
    std::fs::copy(&path, &copy).unwrap();
    let mut db = Store::open(&path).unwrap();
    let mail = check(Source::Mail, 12, vec![entries[2].clone()]);
    assert!(db.check(&id, &mail).unwrap().1.is_empty());
    let updated = db.load(&id).unwrap();
    let previous = Store::read_only(&copy).unwrap().load(&id).unwrap();
    assert_eq!(previous.hearing().status(), updated.hearing().status());
    assert_eq!(updated.hearing().revisions().len(), 1);
    assert_eq!(saved(&path).2, saved(&copy).2);
    assert!(db.record(&id, 4, &entries[3]).unwrap().1.is_none());
}

#[test]
#[ignore = "Отдельное измерение в GitHub Actions"]
fn measure_restore() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("long.db");
    let id = identity("long");
    let reports = (1..=1000)
        .map(|order| scheduled(Source::Kad, order, 20 + order % 9))
        .collect();
    let input = check(Source::Kad, 10, reports);
    Store::open(&path).unwrap().check(&id, &input).unwrap();
    let start = std::time::Instant::now();
    let history = Store::read_only(&path).unwrap().load(&id).unwrap();
    let elapsed = start.elapsed();
    println!("1000 записей, открытие и восстановление {elapsed:?}");
    assert!(history.hearing().calendar(input.at).is_some());
    assert_eq!(saved(&path).1, 1000);
}

#[test]
fn retry_after_a_newer_failure_still_records_cancellation() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("retry.db");
    let id = identity("a");
    let open = || Store::open(&path).unwrap();
    let first = scheduled(Source::Kad, 1, 25);
    let initial = check(Source::Kad, 10, vec![first.clone()]);
    open().check(&id, &initial).unwrap();
    let cancelled = check(Source::Kad, 11, vec![first, cancel()]);
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch(
        "CREATE TRIGGER interrupt BEFORE INSERT ON pending BEGIN
         SELECT RAISE(ABORT,'stop'); END;",
    )
    .unwrap();
    assert!(open().check(&id, &cancelled).is_err());
    conn.execute_batch("DROP TRIGGER interrupt").unwrap();
    let mut failed = check(Source::Kad, 12, vec![]);
    failed.reports = None;
    failed.error = Some("Перерыв".into());
    open().check(&id, &failed).unwrap();
    for _ in 0..2 {
        let (history, _) = open().check(&id, &cancelled).unwrap();
        assert_eq!(history.hearing().status(), Status::Cancelled);
        assert!(history.hearing().calendar(failed.at).is_none());
        let progress = open().progress(&id, Source::Kad).unwrap().unwrap();
        assert_eq!(progress.success, Some(cancelled.at));
        assert_eq!(progress.attempted, failed.at);
        assert_eq!(progress.error, failed.error);
        assert_eq!(saved(&path), (1, 2, 2, 2));
    }
}

#[test]
fn check_returns_the_warning_even_when_act_text_resolves_the_time() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("warning.db");
    let id = identity("a");
    let mut data: serde_json::Value =
        serde_json::from_str(include_str!("../../../examples/automatic.json")).unwrap();
    let entries: Vec<Entry> = serde_json::from_value(data["reports"].take()).unwrap();
    let mut db = Store::open(&path).unwrap();
    db.record(&id, 1, &entries[2]).unwrap();
    let kad = check(Source::Kad, 10, vec![entries[1].clone()]);
    let (_, changes) = db.check(&id, &kad).unwrap();
    assert_eq!(changes.len(), 1);
    assert!(changes[0].resolved_by_act);
    assert_eq!(saved(&path).2, 2);
    assert!(db.check(&id, &kad).unwrap().1.is_empty());
}

#[test]
fn failed_attempt_insert_preserves_the_whole_queue() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("queue.db");
    let id = identity("a");
    let mut db = Store::open(&path).unwrap();
    db.record(&id, 1, &scheduled(Source::Kad, 1, 25)).unwrap();
    db.record(&id, 2, &scheduled(Source::Kad, 2, 28)).unwrap();
    Connection::open(&path)
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER interrupt BEFORE INSERT ON attempts BEGIN
             SELECT RAISE(ABORT,'stop'); END;",
        )
        .unwrap();
    let tx = db.case_session().unwrap();
    let msg = tx
        .begin_text("demo", None, "owner", "2030-12-21T06:00:00Z", "Перенос")
        .unwrap();
    let result = tx.include(msg, &id, "Перенос", None);
    drop(tx);
    assert!(result.is_err());
    drop(db);
    let mut db = Store::open(&path).unwrap();
    let restored = db.delivery(&id).unwrap();
    assert_eq!(restored.pending(), [1, 2]);
    assert!(restored.attempts().is_empty());
}

#[test]
fn version_five_jobs_and_manual_time_survive_upgrade_and_failed_receipt() {
    use legalflow_storage::Outcome;

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("demo.db");
    let copy = dir.path().join("copy.db");
    let id = identity("a");
    let mut data: serde_json::Value =
        serde_json::from_str(include_str!("../../../examples/review.json")).unwrap();
    let entries: Vec<Entry> = serde_json::from_value(data["reports"].take()).unwrap();
    let mut db = Store::open(&path).unwrap();
    for (i, entry) in entries.iter().enumerate() {
        db.record(&id, i as u32 + 1, entry).unwrap();
    }
    drop(db);
    prior::remove_delivery_tables(&path);
    Connection::open(&path)
        .unwrap()
        .execute_batch(
            "DROP TABLE mail_receipts; DROP TABLE kad_pauses; DROP TABLE cases; DROP TABLE attempts; PRAGMA user_version=5",
        )
        .unwrap();
    std::fs::copy(&path, &copy).unwrap();
    let before = std::fs::read(&copy).unwrap();
    let mut db = Store::open(&path).unwrap();
    let batch = db.delivery(&id).unwrap();
    assert_eq!(batch.pending(), [1, 2, 3, 4]);
    assert!(batch.attempts().is_empty());
    assert_eq!(batch.history().hearing().revisions().len(), 1);
    let at = "2030-01-15T06:00:00Z";
    let label = batch.history().hearing().selected().unwrap().label();
    let tx = db.case_session().unwrap();
    let attempt = tx
        .begin_text("demo", None, "owner", at, "Выбор времени")
        .unwrap();
    tx.include(attempt, &id, "Выбор времени", Some(&label))
        .unwrap();
    tx.finish().unwrap();
    drop(db);
    assert_eq!(saved(&path), (1, 4, 0, 4));
    Connection::open(&path)
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER interrupt BEFORE UPDATE ON attempts BEGIN
             SELECT RAISE(ABORT,'stop'); END;",
        )
        .unwrap();
    let mut db = Store::open(&path).unwrap();
    let result = db
        .case_session()
        .unwrap()
        .text_reply(attempt, Outcome::Accepted);
    assert!(result.is_err());
    drop(db);
    let mut db = Store::open(&path).unwrap();
    let restored = db.delivery(&id).unwrap();
    assert!(restored.pending().is_empty());
    assert_eq!(restored.attempts()[0].outcome, Outcome::Unknown);
    assert_eq!(restored.attempts()[0].planned, Some(label));
    assert!(restored.attempts()[0].calendar_label.is_none());
    let original = Store::read_only(&copy).unwrap().load(&id).unwrap();
    let calendar = |h: &legalflow_matching::History| h.hearing().calendar(at.parse().unwrap());
    assert_eq!(calendar(restored.history()), calendar(&original));
    let file = calendar(&original).unwrap();
    assert!(file.contains("DTSTART:20300128T080000Z"));
    assert_eq!(saved(&copy), (1, 4, 4, 4));
    assert_eq!(std::fs::read(&copy).unwrap(), before);
}

#[test]
fn version_six_and_interrupted_summary_keep_the_mail_queue_and_copy() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("demo.db");
    let copy = dir.path().join("copy.db");
    let id = identity("a");
    let mut db = Store::open(&path).unwrap();
    let mail = check(Source::Mail, 10, vec![scheduled(Source::Mail, 1, 25)]);
    db.check(&id, &mail).unwrap();
    drop(db);
    prior::remove_delivery_tables(&path);
    Connection::open(&path)
        .unwrap()
        .execute_batch("DROP TABLE mail_receipts; DROP TABLE kad_pauses; DROP TABLE cases; PRAGMA user_version=6")
        .unwrap();
    std::fs::copy(&path, &copy).unwrap();
    let original = std::fs::read(&copy).unwrap();
    let mut db = Store::open(&path).unwrap();
    Connection::open(&path)
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER interrupt BEFORE INSERT ON cases BEGIN
             SELECT RAISE(ABORT,'stop'); END;",
        )
        .unwrap();
    let tx = db.case_session().unwrap();
    let kad = check(Source::Kad, 11, vec![scheduled(Source::Kad, 2, 28)]);
    tx.check(&id, &kad).unwrap();
    let msg = tx
        .begin_text("demo", None, "owner", "2030-12-11T06:00:00Z", "Итог")
        .unwrap();
    tx.include(msg, &id, "Итог", None).unwrap();
    assert!(tx.save("demo", "{}").is_err());
    drop(db);
    let mut db = Store::open(&path).unwrap();
    assert!(db.progress(&id, Source::Kad).unwrap().is_none());
    let batch = db.delivery(&id).unwrap();
    assert_eq!(batch.pending(), [1]);
    assert!(batch.attempts().is_empty());
    assert_eq!(saved(&path), saved(&copy));
    assert_eq!(std::fs::read(&copy).unwrap(), original);
}

#[test]
fn failed_delivery_rolls_back_the_entire_mixed_case_update_and_can_be_retried() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mixed.db");
    let id = identity("a");
    let mut db = Store::open(&path).unwrap();
    let tx = db.case_session().unwrap();
    tx.save("demo", "[1]").unwrap();
    let raw = Connection::open(&path).unwrap();
    raw.execute_batch(
        "CREATE TRIGGER interrupt BEFORE INSERT ON attempts BEGIN
         SELECT RAISE(ABORT,'stop'); END;",
    )
    .unwrap();
    let kad = check(Source::Kad, 11, vec![scheduled(Source::Kad, 2, 28)]);
    {
        let tx = db.case_session().unwrap();
        tx.check(&id, &kad).unwrap();
        let msg = tx
            .begin_text("demo", None, "owner", "2030-12-11T06:00:00Z", "Итог")
            .unwrap();
        let result = tx.include(msg, &id, "Итог", None);
        assert!(legalflow_storage::is_database_error(&*result.unwrap_err()));
    }
    drop(db);
    raw.execute_batch("DROP TRIGGER interrupt").unwrap();
    let mut db = Store::open(&path).unwrap();
    assert_eq!(saved(&path), (0, 0, 0, 0));
    let tx = db.case_session().unwrap();
    assert_eq!(tx.load("demo").unwrap().as_deref(), Some("[1]"));
    tx.check(&id, &kad).unwrap();
    let msg = tx
        .begin_text("demo", None, "owner", "2030-12-11T06:00:00Z", "Итог")
        .unwrap();
    tx.include(msg, &id, "Итог", None).unwrap();
    tx.save("demo", "[1,2,3]").unwrap();
    drop(db);
    let mut db = Store::open(&path).unwrap();
    let batch = db.delivery(&id).unwrap();
    assert_eq!(batch.attempts().len(), 1);
    assert!(batch.pending().is_empty());
}

#[test]
fn version_seven_case_and_pause_receipt_survive_reopen_and_rollback() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("cases.db");
    let copy = dir.path().join("before.db");
    let mut db = Store::open(&path).unwrap();
    db.case_session().unwrap().save("demo", "[1]").unwrap();
    drop(db);
    prior::remove_delivery_tables(&path);
    Connection::open(&path)
        .unwrap()
        .execute_batch("DROP TABLE mail_receipts; DROP TABLE kad_pauses; PRAGMA user_version=7")
        .unwrap();
    std::fs::copy(&path, &copy).unwrap();
    let original = std::fs::read(&copy).unwrap();
    let mut db = Store::open(&path).unwrap();
    let start = "2030-01-15T09:00:00Z";
    {
        let tx = db.case_session().unwrap();
        assert_eq!(tx.load("demo").unwrap().as_deref(), Some("[1]"));
        tx.pause(start, "Пауза").unwrap();
    }
    let tx = db.case_session().unwrap();
    assert!(tx.pauses().unwrap().is_empty());
    tx.pause(start, "Пауза").unwrap();
    tx.finish().unwrap();
    drop(db);
    let mut db = Store::open(&path).unwrap();
    let tx = db.case_session().unwrap();
    assert_eq!(tx.pauses().unwrap()[0].text, "Пауза");
    tx.resume(start, "2030-01-15T09:01:00Z").unwrap();
    drop(tx);
    let tx = db.case_session().unwrap();
    assert_eq!(tx.paused_since().unwrap().as_deref(), Some(start));
    assert_eq!(tx.keys().unwrap(), ["demo"]);
    assert_eq!(std::fs::read(&copy).unwrap(), original);
    let old = Connection::open(&copy).unwrap();
    let version: i64 = old
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap();
    assert_eq!(version, 7);
}

#[test]
fn version_eight_keeps_pauses_and_defers_only_new_background_alerts() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("demo.db");
    let mut db = Store::open(&path).unwrap();
    db.case_session().unwrap().save("demo", "[1]").unwrap();
    drop(db);
    prior::remove_delivery_tables(&path);
    Connection::open(&path)
        .unwrap()
        .execute_batch(
            "DROP TABLE mail_receipts;
             ALTER TABLE kad_pauses DROP COLUMN recovery;
             ALTER TABLE kad_pauses DROP COLUMN pending;
             INSERT INTO kad_pauses(started, text, resumed) VALUES ('1','Прежняя пауза','2');
             PRAGMA user_version=8",
        )
        .unwrap();
    let mut db = Store::open(&path).unwrap();
    let tx = db.case_session().unwrap();
    assert_eq!(tx.load("demo").unwrap().as_deref(), Some("[1]"));
    assert!(tx.take_alerts().unwrap().is_empty());
    tx.pause("3", "Фоновая загрузка").unwrap();
    tx.defer_alert().unwrap();
    tx.finish().unwrap();
    let aborted = db.case_session().unwrap();
    assert_eq!(aborted.take_alerts().unwrap(), ["Фоновая загрузка"]);
    drop(aborted);
    drop(db);
    let mut db = Store::open(&path).unwrap();
    let tx = db.case_session().unwrap();
    assert_eq!(tx.take_alerts().unwrap(), ["Фоновая загрузка"]);
    tx.finish().unwrap();
    let tx = db.case_session().unwrap();
    assert!(tx.take_alerts().unwrap().is_empty());
    assert_eq!(tx.pauses().unwrap().len(), 2);
    tx.resume("3", "4").unwrap();
    tx.pause("5", "Новый перерыв").unwrap();
    tx.defer_alert().unwrap();
    tx.resume("5", "6").unwrap();
    assert!(tx.take_alerts().unwrap().is_empty());
}

#[test]
fn version_nine_and_interrupted_mail_intake_preserve_the_case() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("demo.db");
    let mut db = Store::open(&path).unwrap();
    db.case_session().unwrap().save("demo", "[1]").unwrap();
    drop(db);
    prior::remove_delivery_tables(&path);
    Connection::open(&path)
        .unwrap()
        .execute_batch("DROP TABLE mail_receipts; ALTER TABLE kad_pauses DROP COLUMN recovery; PRAGMA user_version=9")
        .unwrap();
    let mut db = Store::open(&path).unwrap();
    let tx = db.case_session().unwrap();
    tx.record_mail(1, None).unwrap();
    tx.put("demo", "[2]").unwrap();
    drop(tx);
    drop(db);
    let mut db = Store::open(&path).unwrap();
    let tx = db.case_session().unwrap();
    assert!(tx.mail_receipts().unwrap().is_empty());
    assert_eq!(tx.load("demo").unwrap().as_deref(), Some("[1]"));
    tx.record_mail(1, Some("[]")).unwrap();
    tx.finish().unwrap();
    assert_eq!(
        db.case_session().unwrap().mail_receipts().unwrap(),
        vec![(1, Some("[]".into()))]
    );
}

#[test]
fn version_twelve_pause_survives_interrupted_recovery_with_its_case() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("cases.db");
    let mut db = Store::open(&path).unwrap();
    let tx = db.case_session().unwrap();
    tx.pause("1", "Пауза").unwrap();
    tx.save("demo", "[1]").unwrap();
    drop(db);
    prior::remove_delivery_tables(&path);
    Connection::open(&path)
        .unwrap()
        .execute_batch("ALTER TABLE kad_pauses DROP COLUMN recovery; PRAGMA user_version=12")
        .unwrap();
    let mut db = Store::open(&path).unwrap();
    let tx = db.case_session().unwrap();
    assert!(tx.recovery().unwrap().is_none());
    tx.set_recovery("1", "demo").unwrap();
    tx.finish().unwrap();
    let tx = db.case_session().unwrap();
    tx.put("demo", "[2]").unwrap();
    tx.resume("1", "2").unwrap();
    drop(tx);
    drop(db);
    let mut db = Store::open(&path).unwrap();
    let tx = db.case_session().unwrap();
    assert_eq!(tx.paused_since().unwrap().as_deref(), Some("1"));
    assert_eq!(tx.load("demo").unwrap().as_deref(), Some("[1]"));
    assert_eq!(tx.recovery().unwrap().as_deref(), Some("demo"));
}

#[test]
fn version_thirteen_preserves_receipts_manual_time_and_pending_on_failed_upgrade() {
    use legalflow_storage::Outcome;

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("case.db");
    let backup = dir.path().join("before.db");
    let mut data: serde_json::Value =
        serde_json::from_str(include_str!("../../../examples/review.json")).unwrap();
    let entries: Vec<Entry> = serde_json::from_value(data["reports"].take()).unwrap();
    let id = identity("first");
    let mut db = Store::open(&path).unwrap();
    for (i, entry) in entries.iter().enumerate() {
        db.record(&id, i as u32 + 1, entry).unwrap();
    }
    drop(db);
    prior::remove_delivery_tables(&path);
    let sql = Connection::open(&path).unwrap();
    sql.execute_batch(
        "PRAGMA user_version=13;
         INSERT INTO attempts VALUES
          (1,1,'owner','2030-01-11T06:00:00Z','Первое','25 января','accepted'),
          (2,2,'owner','2030-01-12T06:00:00Z','Перенос','28 января','unknown'),
          (3,3,'owner','2030-01-13T06:00:00Z','Сверка',NULL,'rejected');
         DELETE FROM pending WHERE report_id<4;",
    )
    .unwrap();
    drop(sql);
    std::fs::copy(&path, &backup).unwrap();
    let original = std::fs::read(&backup).unwrap();
    let sql = Connection::open(&path).unwrap();
    sql.execute_batch("CREATE TABLE members(other TEXT)")
        .unwrap();
    drop(sql);
    assert!(Store::open(&path).is_err());
    let sql = Connection::open(&path).unwrap();
    let version: i64 = sql
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(version, 13);
    assert!(sql.prepare("SELECT * FROM dispatches").is_err());
    sql.execute_batch("DROP TABLE members").unwrap();
    drop(sql);
    for mut db in [
        Store::read_only(&backup).unwrap(),
        Store::open(&path).unwrap(),
    ] {
        let batch = db.delivery(&id).unwrap();
        assert_eq!(batch.pending(), [4]);
        let attempts = batch.attempts();
        assert_eq!(attempts.len(), 3);
        assert_eq!(attempts[0].file, Some(Outcome::Accepted));
        assert_eq!(attempts[1].file, Some(Outcome::Unknown));
        assert_eq!(attempts[1].calendar_label.as_deref(), Some("28 января"));
        assert_eq!(attempts[2].outcome, Outcome::Rejected);
        assert_eq!(batch.history().hearing().revisions().len(), 1);
        assert!(batch.history().hearing().selected().is_some());
    }
    assert_eq!(std::fs::read(&backup).unwrap(), original);
}

#[test]
fn version_fourteen_upgrade_preserves_pending_and_refuses_wrong_telegram_table() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("telegram.db");
    let backup = dir.path().join("before.db");
    let id = identity("a");
    {
        let mut db = Store::open(&path).unwrap();
        db.record(&id, 1, &scheduled(Source::Kad, 1, 25)).unwrap();
        drop(db);
    }
    Connection::open(&path)
        .unwrap()
        .execute_batch("DROP TABLE telegram_actions; DROP TABLE telegram_updates; DROP TABLE telegram_bindings; PRAGMA user_version=14")
        .unwrap();
    std::fs::copy(&path, &backup).unwrap();
    let mut db = Store::open(&path).unwrap();
    let batch = db.delivery(&id).unwrap();
    assert_eq!(batch.pending(), [1]);
    let version: i64 = Connection::open(&path)
        .unwrap()
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap();
    assert_eq!(version, 15);
    drop(db);
    {
        let mut db = Store::open(&path).unwrap();
        let tx = db.case_session().unwrap();
        tx.bind_chat(42, 42, "2030-01-15T06:00:00Z").unwrap();
        tx.finish().unwrap();
    }
    // Прерывание обновления: чужой telegram_bindings вместо настоящей таблицы.
    {
        let mut db = Store::open(&path).unwrap();
        let tx = db.case_session().unwrap();
        tx.revoke_chat(42, "2030-01-15T06:01:00Z").unwrap();
        tx.finish().unwrap();
        drop(db);
    }
    Connection::open(&path)
        .unwrap()
        .execute_batch("DROP TABLE telegram_bindings; CREATE TABLE telegram_bindings(other TEXT); PRAGMA user_version=14")
        .unwrap();
    assert!(Store::open(&path).is_err());
    let version: i64 = Connection::open(&path)
        .unwrap()
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap();
    assert_eq!(version, 14);
    Connection::open(&path)
        .unwrap()
        .execute_batch("DROP TABLE telegram_bindings; DROP TABLE telegram_updates; DROP TABLE telegram_actions")
        .unwrap();
    let mut db = Store::open(&path).unwrap();
    assert_eq!(db.delivery(&id).unwrap().pending(), [1]);
    let tx = db.case_session().unwrap();
    assert!(tx.binding(42).unwrap().is_none());
    tx.finish().unwrap();
    assert_ne!(std::fs::read(&backup), std::fs::read(&path));
}

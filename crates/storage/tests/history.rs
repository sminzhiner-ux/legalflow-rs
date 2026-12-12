use legalflow_hearings::{Decision, Identity, Report, Source, Status};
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

fn scheduled(source: Source, order: u32, day: u32) -> Report {
    Report {
        order,
        act: format!("Определение {order}"),
        source,
        decision: Decision::Scheduled {
            local: format!("2030-12-{day}T10:00:00").parse().unwrap(),
            zone: "Europe/Moscow".into(),
            room: None,
        },
    }
}

fn cancel() -> Report {
    Report {
        order: 3,
        source: Source::Kad,
        act: "Отмена".into(),
        decision: Decision::Cancelled {},
    }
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
        let hearing = Store::read_only(&path).unwrap().load(&id).unwrap();
        assert_eq!(hearing.current_facts().count(), 2);
        assert_eq!(saved(&path), (1, 2, 1, 3));
    }
}

#[test]
fn room_confirmation_enriches_the_plan_without_a_second_notification() {
    let kad = scheduled(Source::Kad, 1, 25);
    let mut mail = scheduled(Source::Mail, 1, 25);
    if let Decision::Scheduled { room, .. } = &mut mail.decision {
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
        assert!(h.upcoming(now).unwrap().label().contains("зал 4"));
        assert!(h.calendar(now).unwrap().contains("зал 4"));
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
    let first = load(&a).calendar(now).unwrap();
    let other = load(&b).calendar(now).unwrap();
    record(&a, 2, scheduled(Source::Kad, 2, 28));
    let moved = load(&a);
    assert!(moved.upcoming(now).unwrap().label().contains("28.12.2030"));
    let new = moved.calendar(now).unwrap();
    for file in [&first, &new] {
        assert!(file.contains("UID:demo.a.court.session@legalflow.invalid"));
    }
    assert!(first.contains("SEQUENCE:1") && first.contains("DTSTART:20301225"));
    assert!(new.contains("SEQUENCE:2") && new.contains("DTSTART:20301228"));
    assert!(!new.contains("20301225"));
    record(&a, 3, cancel());
    assert!(record(&a, 4, scheduled(Source::Mail, 1, 25)).1.is_none());
    let cancelled = load(&a);
    assert_eq!(cancelled.status(), Status::Cancelled);
    assert!(cancelled.upcoming(now).is_none() && cancelled.calendar(now).is_none());
    assert_eq!(load(&b).calendar(now).unwrap(), other);
    assert_eq!(saved(&path), (2, 5, 4, 4));
}

#[test]
fn conflicting_time_survives_restart_and_blocks_calendar() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("demo.db");
    let id = identity("a");
    let mut second = scheduled(Source::Mail, 1, 25);
    if let Decision::Scheduled { local, .. } = &mut second.decision {
        *local = "2030-12-25T11:00:00".parse().unwrap();
    }
    {
        let mut db = Store::open(&path).unwrap();
        db.record(&id, 1, &scheduled(Source::Kad, 1, 25)).unwrap();
        db.record(&id, 2, &second).unwrap();
    }
    let h = Store::read_only(&path).unwrap().load(&id).unwrap();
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
    assert!(matches!(
        Store::read_only(&path).unwrap().load(&id).unwrap().status(),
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
    assert_eq!(
        Store::read_only(&path).unwrap().load(&id).unwrap().status(),
        Status::Cancelled
    );
    let restored = dir.path().join("restored.db");
    std::fs::copy(copy, &restored).unwrap();
    assert!(matches!(
        Store::open(&restored).unwrap().load(&id).unwrap().status(),
        Status::Scheduled(_)
    ));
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
    Connection::open(&path)
        .unwrap()
        .execute_batch("DROP TABLE positions; PRAGMA user_version=1")
        .unwrap();
    std::fs::copy(&path, &copy).unwrap();
    let mut db = Store::open(&path).unwrap();
    assert!(db.record(&id, 2, &initial).is_err());
    assert!(db.record(&id, 2, &cancel()).unwrap().1.is_none());
    assert_eq!(saved(&path), (1, 2, 2, 2));
    let restored = Store::read_only(&copy).unwrap().load(&id).unwrap();
    assert_eq!(restored.status(), Status::Cancelled);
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
    for version in [0, 3] {
        let path = dir.path().join(format!("{version}.db"));
        let sql = if version == 0 {
            "CREATE TABLE other (id INTEGER)"
        } else {
            Store::open(&path).unwrap();
            "PRAGMA user_version=3"
        };
        Connection::open(&path).unwrap().execute_batch(sql).unwrap();
        let before = std::fs::read(&path).unwrap();
        assert!(Store::open(&path).is_err());
        assert!(Store::read_only(&path).is_err());
        assert_eq!(before, std::fs::read(&path).unwrap());
    }
}

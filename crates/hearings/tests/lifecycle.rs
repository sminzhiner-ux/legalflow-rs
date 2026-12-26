use chrono::{DateTime, Utc};
use legalflow_hearings::{Decision, Hearing, Identity, Report, Source, Status};

fn now() -> DateTime<Utc> {
    "2030-01-01T00:00:00Z".parse().unwrap()
}

fn hearing(proceeding: &str) -> Hearing {
    Hearing::new(Identity {
        case_id: "case-1".into(),
        proceeding_id: proceeding.into(),
        court_id: "test".into(),
        hearing_id: "slot-1".into(),
        number: "Дело № 123".into(),
        court: "Учебный суд, зал; тест".into(),
    })
    .unwrap()
}

fn appointment(order: u32, source: Source, date: &str, zone: &str) -> Report {
    Report {
        order,
        source,
        act: format!("Акт {order}"),
        decision: Decision::Scheduled {
            local: date.parse().unwrap(),
            zone: zone.into(),
            room: None,
        },
    }
}

fn initial() -> Report {
    appointment(1, Source::Kad, "2030-01-09T01:00:00", "Asia/Yekaterinburg")
}

fn cancellation() -> Report {
    Report {
        order: 3,
        act: "Отмена".into(),
        source: Source::Kad,
        decision: Decision::Cancelled {},
    }
}

fn uid(file: &str) -> &str {
    file.lines().find(|s| s.starts_with("UID:")).unwrap()
}

#[test]
fn lifecycle_move_cancel_late_mail_and_reappointment() {
    let mut h = hearing("a");
    let mut messages = 0;
    for source in [Source::Kad, Source::Mail, Source::Pdf] {
        messages += usize::from(
            h.apply(Report {
                source,
                ..initial()
            })
            .unwrap()
            .is_some(),
        );
    }
    assert_eq!(messages, 1);
    assert_eq!(h.current_facts().count(), 3);
    let first = h.calendar(now()).unwrap();
    assert!(first.contains("DTSTART:20300108T200000Z\r\n"));
    assert!(
        h.upcoming(now())
            .unwrap()
            .label()
            .contains("08.01.2030 23:00 МСК")
    );
    let moved = appointment(2, Source::Kad, "2030-01-16T10:30:00", "Europe/Moscow");
    let change = h.apply(moved.clone()).unwrap().unwrap();
    assert_ne!(change.before, change.after);
    let second = h.calendar(now()).unwrap();
    assert_eq!(uid(&first), uid(&second));
    assert!(first.contains("SEQUENCE:1\r\n"));
    assert!(second.contains("SEQUENCE:2\r\n"));
    assert!(second.contains("DTSTART:20300116T073000Z"));
    assert!(h.apply(cancellation()).unwrap().is_some());
    for report in [
        cancellation(),
        initial(),
        Report {
            source: Source::Mail,
            ..moved
        },
    ] {
        assert!(h.apply(report).unwrap().is_none());
    }
    assert_eq!(h.status(), Status::Cancelled);
    assert!(h.upcoming(now()).is_none() && h.calendar(now()).is_none());
    // Сценарий уже подтвердил новое основание, даже если подпись совпала.
    h.apply(Report {
        order: 4,
        ..initial()
    })
    .unwrap();
    assert!(h.calendar(now()).unwrap().contains("SEQUENCE:4"));
}

#[test]
fn missing_original_requires_independent_time_and_room() {
    let mut h = hearing("b");
    let at = "2030-01-30T11:00:00";
    let zone = "Europe/Moscow";
    h.apply(appointment(3, Source::Mail, at, zone)).unwrap();
    let mut pdf = appointment(3, Source::ActText, at, zone);
    if let Decision::Scheduled { room, .. } = &mut pdf.decision {
        *room = Some("зал 7".into());
    }
    h.apply(pdf).unwrap();
    let scheduled = h.event(now()).unwrap();
    assert!(scheduled.location.unwrap().contains("зал 7"));
    let fallback = h.without_original(now()).unwrap();
    assert_eq!(fallback.location.unwrap(), h.identity().court);
    assert_eq!(scheduled.sequence, fallback.sequence);
    assert_eq!(scheduled.key, fallback.key);
    assert!(!fallback.description.contains("Текст определения"));
    assert!(fallback.description.contains("Судебная почта"));
    h.apply(appointment(3, Source::Kad, "2030-01-30T10:00:00", zone))
        .unwrap();
    assert!(h.resolved_by_act());
    assert!(h.without_original(now()).is_none());
    let edit = legalflow_hearings::Edit {
        author: "Юрист".into(),
        act_id: "Акт 3".into(),
        edited_at: now(),
        action: legalflow_hearings::Action::Manual {
            local: "2030-01-30T12:30:00".parse().unwrap(),
        },
    };
    h.revise(3, edit).unwrap();
    let file = h.without_original(now()).unwrap().encode(now()).unwrap();
    assert!(file.contains("20300130T093000Z"));
    assert!(!file.contains("зал 7"));
    h.dispute_order(3, "Требуется сверка");
    assert!(h.without_original(now()).is_none());
}

#[test]
fn lifecycle_conflict_is_order_independent() {
    let pdf = appointment(1, Source::Pdf, "2030-01-09T14:00:00", "Asia/Yekaterinburg");
    for reports in [[initial(), pdf.clone()], [pdf, initial()]] {
        let mut h = hearing("b");
        for r in reports {
            h.apply(r).unwrap();
        }
        assert_eq!(h.status(), Status::Review);
        assert_eq!(h.current_facts().count(), 2);
        assert!(h.calendar(now()).is_none() && h.upcoming(now()).is_none());
        h.apply(cancellation()).unwrap();
        assert_eq!(h.status(), Status::Cancelled);
    }
}

#[test]
fn lifecycle_late_history_cannot_undo_cancellation() {
    let mut h = hearing("a");
    h.apply(cancellation()).unwrap();
    assert!(h.apply(initial()).unwrap().is_none());
    assert!(h.calendar(now()).is_none());
}

#[test]
fn lifecycle_ambiguous_or_missing_time_is_never_exported() {
    for r in [
        appointment(2, Source::Kad, "2030-01-20T11:00:00", "unknown"),
        appointment(2, Source::Kad, "2030-10-27T02:15:00", "Europe/Berlin"),
        appointment(2, Source::Kad, "2030-03-31T02:15:00", "Europe/Berlin"),
        Report {
            order: 2,
            act: "Нечитаемый акт".into(),
            decision: Decision::Unclear {},
            ..initial()
        },
    ] {
        let mut h = hearing("c");
        h.apply(initial()).unwrap();
        h.apply(r).unwrap();
        assert_eq!(h.status(), Status::Review);
        assert!(h.calendar(now()).is_none());
    }
}

#[test]
fn lifecycle_calendar_folding_and_independent_proceedings() {
    let mut a = hearing("a");
    let mut b = hearing("b");
    a.apply(initial()).unwrap();
    b.apply(initial()).unwrap();
    let file = b.calendar(now()).unwrap();
    assert_ne!(uid(&file), uid(&a.calendar(now()).unwrap()));
    a.apply(cancellation()).unwrap();
    assert_eq!(b.calendar(now()).unwrap(), file);
    assert!(!file.contains("VALARM"));
    assert!(file.ends_with("END:VCALENDAR\r\n"));
    assert!(
        file.split("\r\n")
            .all(|line| line.len() <= 75 && !line.contains(['\r', '\n']))
    );
    let unfolded = file.replace("\r\n ", "");
    assert!(unfolded.contains(r"Учебный суд\, зал\; тест"));
    assert!(unfolded.contains("По данным КАД"));
    assert!(
        b.calendar("2030-01-08T20:00:00Z".parse().unwrap())
            .is_none()
    );
}

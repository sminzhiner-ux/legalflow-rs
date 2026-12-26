use legalflow_calendar::{Event, Start};

#[test]
fn only_one_identical_event() {
    let now = "2030-01-15T08:00:00Z".parse().unwrap();
    let event = Event {
        key: "demo.1".into(),
        sequence: 2,
        start: Start::Day("2030-01-22".parse().unwrap()),
        summary: "Сдать расчёт".into(),
        location: Some("Учебный суд".into()),
        description: "Ссылка на основание\nЛист 2, суд; акт: ".repeat(5),
    };
    let expected = event.prepare(now).unwrap();
    let original = event.encode(now).unwrap();
    let plain = original.replace("\r\n ", "").replace("\r\n", "\n");
    let normalized = expected.verify(&plain).unwrap();
    assert_eq!(normalized, original);
    assert!(normalized.lines().all(|l| l.len() <= 75));
    for (old, new) in [
        ("20300122", "20300123"),
        ("20300123", "20300125"),
        ("demo.1", "demo.2"),
        ("SEQUENCE:2", "SEQUENCE:3"),
        ("Сдать расчёт", "Отменено"),
        ("Учебный суд", "Другой суд"),
        ("Лист 2", "Лист 3"),
        ("CLASS:PRIVATE", "CLASS:PUBLIC"),
        ("CLASS:PRIVATE", "URL:https://example.invalid"),
        (
            "END:VEVENT",
            "ORGANIZER:mailto:user@example.invalid\nEND:VEVENT",
        ),
        (
            "END:VEVENT",
            "ATTENDEE:mailto:user@example.invalid\nEND:VEVENT",
        ),
        ("END:VEVENT", "BEGIN:VALARM\nEND:VALARM\nEND:VEVENT"),
        ("END:VEVENT", "END:VEVENT\nBEGIN:VEVENT\nEND:VEVENT"),
        ("END:VEVENT", "ATTACH:file:///example\nEND:VEVENT"),
        ("VERSION:2.0", "METHOD:REQUEST"),
        ("CLASS:PRIVATE", "SEQUENCE:2"),
        ("BEGIN:VCALENDAR", "```ics\nBEGIN:VCALENDAR"),
    ] {
        let changed = plain.replace(old, new);
        assert_ne!(changed, plain);
        assert!(expected.verify(&changed).is_none());
    }
}

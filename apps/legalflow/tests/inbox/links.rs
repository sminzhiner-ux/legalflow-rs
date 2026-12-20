//! Проверяем сопоставление на подготовленных вариантах сведений из Д-011.
//! Для отмены и условия используем ситуации из проверки № 25.
use super::pdf::{PDF, with_move};
use super::{identity, run, setup};
use legalflow_hearings::{Decision, Source, Status, act_zone};
use legalflow_matching::pdf::{Document, Kind, Row, Text};
use legalflow_matching::{Entry, History, Link};
use legalflow_storage::Store;
use serde_json::json;
use std::collections::BTreeSet;

fn basis(cancel: bool) -> History {
    let mut input = with_move("2030-01-30T10:00:00");
    if cancel {
        let act = &mut input["cards"][0]["kad"]["events"][40];
        act["title"] = json!("Определение об отмене");
        act["hearing"]["decision"] = json!({"kind":"cancelled"});
    }
    saved_history(&input)
}

fn saved_history(input: &serde_json::Value) -> History {
    let tmp = setup();
    run(tmp.path(), input);
    Store::read_only(&tmp.path().join("db"))
        .unwrap()
        .load(&identity())
        .unwrap()
}

fn document(events: &BTreeSet<String>) -> Document<'_> {
    Document {
        case_key: "romashka11.first.demo",
        event: "a41",
        stage: "Первая инстанция",
        digest: "romashka",
        section: None,
        received_at: "2030-01-15T10:00:00Z".parse().unwrap(),
        events,
    }
}

fn row() -> Row<'static> {
    Row {
        date: "2030-01-14".parse().unwrap(),
        section: None,
        session: Some(("session", 3)),
        disputed: false,
    }
}

#[test]
fn cross_references_and_another_proceeding_do_not_transfer_the_time() {
    let histories = [basis(false)];
    let text = legalflow_pdf::read(PDF).unwrap();
    let shared = BTreeSet::from(["a41".into(), "a39".into()]);
    let result = document(&shared).reconcile(&text, &[row()], &histories);
    assert!(result.err().unwrap().contains("разных актов"));
    let events = BTreeSet::from(["a41".into()]);
    let mut doc = document(&events);
    let mut different = row();
    different.session = Some(("second", 3));
    assert!(doc.reconcile(&text, &[different], &histories).is_err());
    different = row();
    different.section = Some(("again", "Учебный суд Москвы", "Первая инстанция"));
    assert!(doc.reconcile(&text, &[different], &histories).is_err());
    let mut ambiguous = text.clone();
    ambiguous.separate = true;
    assert!(doc.reconcile(&ambiguous, &[row()], &histories).is_err());
    doc.case_key = "romashka11.other.demo";
    assert!(doc.reconcile(&text, &[row()], &histories).is_err());
    let now = "2030-01-15T12:00:00Z".parse().unwrap();
    let original = histories[0].hearing().calendar(now).unwrap();
    assert!(original.contains("DTSTART:20300130T070000Z"));
}

#[test]
fn a_conditional_second_session_and_video_room_do_not_replace_the_first_time() {
    let histories = [basis(false)];
    let mut text = legalflow_pdf::read(PDF).unwrap();
    let mut condition = text.findings[0].clone();
    condition.conditional = true;
    condition.reason = Some("Распоряжение зависит от условия".into());
    condition.at = None;
    condition.day = None;
    text.findings.insert(0, condition);
    text.findings[1].video = true;
    text.findings[1].room = Some("3.02".into());
    let events = BTreeSet::from(["a41".into()]);
    let matched = document(&events)
        .reconcile(&text, &[row()], &histories)
        .unwrap();
    assert!(matched.warning.as_ref().unwrap().contains("видеосвязи"));
    let Some(Decision::Scheduled { local, room, .. }) = &matched.record().decision else {
        panic!("Действует безусловное назначение");
    };
    assert_eq!(local.to_string(), "2030-01-30 11:00:00");
    assert!(room.is_none());
    text.findings.pop();
    assert_review(&histories, &text);
}

fn assert_review(histories: &[History], text: &Text) {
    let events = BTreeSet::from(["a41".into()]);
    let read = document(&events)
        .reconcile(text, &[row()], histories)
        .unwrap();
    assert!(read.warning.is_some());
    assert_eq!(read.record().decision, Some(Decision::Unclear {}));
}

#[test]
fn one_linked_appointment_keeps_its_known_room_and_zone() {
    let mut input = with_move("2030-01-30T10:00:00");
    input["cards"][0]["kad"]["events"][40]["hearing"]["decision"]["room"] = json!(null);
    let mut histories = [saved_history(&input)];
    let now = "2030-01-15T12:00:00Z".parse().unwrap();
    let before = histories[0].hearing().calendar(now).unwrap();
    assert!(!before.contains("зал 7"));
    let text = legalflow_pdf::read(PDF).unwrap();
    let mut partial = text.clone();
    let finding = &mut partial.findings[0];
    finding.zone = None;
    finding.room = None;
    finding.quote = finding.quote.replace(" по Москве, зал 7", "");
    let events = BTreeSet::from(["a41".into()]);
    let mut doc = document(&events);
    for (digest, reading) in [("romashka", &text), ("partial", &partial)] {
        doc.digest = digest;
        let result = doc.reconcile(reading, &[row()], &histories).unwrap();
        assert!(result.warning.is_none());
        let record = result.record().clone();
        let change = histories[0].apply(Entry::Sourced(record)).unwrap();
        assert_eq!(change.is_some(), digest == "romashka");
    }
    let file = histories[0].hearing().calendar(now).unwrap();
    assert_eq!(file.matches("BEGIN:VEVENT").count(), 1);
    assert!(file.contains("DTSTART:20300130T080000Z"));
    assert!(file.contains("SEQUENCE:4\r\n"));
    assert!(file.contains("зал 7"));
}

#[test]
fn no_zone_no_time_and_two_different_hours_require_review() {
    let histories = [basis(false)];
    let text = legalflow_pdf::read(PDF).unwrap();
    let mut missing = text.clone();
    missing.findings[0].at = None;
    assert_review(&histories, &missing);
    let mut unknown = text.clone();
    unknown.findings[0].zone = Some("МСК+".into());
    assert_review(&histories, &unknown);
    let mut more = text.clone();
    more.findings.push(text.findings[0].clone());
    more.findings[1].room = None;
    more.findings[1].zone = None;
    assert_review(&histories, &more);
    more.findings[1].at = Some("10:00:00".parse().unwrap());
    assert_review(&histories, &more);
    let local = "2030-01-30T11:00:00".parse().unwrap();
    for zone in [None, Some("Местное без уточнения пояса")] {
        assert!(act_zone(local, zone, None).is_none());
    }
    assert!(act_zone(local, Some("МСК+1"), Some("Europe/Moscow")).is_none());
    let samara = Some("Europe/Samara");
    assert_eq!(act_zone(local, Some("МСК+1"), samara).as_deref(), samara);
}

#[test]
fn cancellation_matches_the_previous_day_and_checks_any_explicit_time() {
    let mut histories = [basis(true)];
    let mut text = legalflow_pdf::read(PDF).unwrap();
    let f = &mut text.findings[0];
    f.kind = Kind::Cancel;
    f.day = f.previous.take();
    f.at = Some("10:00:00".parse().unwrap());
    f.quote = "Отменить ранее назначенное на 28.01.2030 в 10:00 судебное заседание.".into();
    assert_review(&histories, &text);
    text.findings[0].at = None;
    text.findings[0].quote = "Судебное заседание 28.01.2030 отменить.".into();
    let events = BTreeSet::from(["a41".into()]);
    let matched = document(&events)
        .reconcile(&text, &[row()], &histories)
        .unwrap();
    let record = matched.record().clone();
    assert_eq!(record.decision, Some(Decision::Cancelled {}));
    histories[0].apply(Entry::Sourced(record)).unwrap();
    let now = "2030-01-15T12:00:00Z".parse().unwrap();
    assert_eq!(histories[0].hearing().status(), Status::Cancelled);
    assert!(histories[0].hearing().calendar(now).is_none());
}

#[test]
fn cancellation_without_hours_holds_both_candidates_until_the_act_is_linked() {
    let card = basis(true);
    let record = |order| {
        let (r, link) = card
            .records()
            .find(|(r, _)| r.order == Some(order))
            .unwrap();
        assert!(matches!(link, Link::Confirmed { .. }));
        r.clone()
    };
    let mut sessions = Vec::new();
    for name in ["session", "other", "independent"] {
        let mut id = super::identity();
        if name == "independent" {
            id.proceeding_id = "other".into();
        }
        id.hearing_id = name.into();
        let mut history = History::new(id).unwrap();
        let mut prior = record(2);
        if name == "other" {
            prior.act_id = Some("b40".into());
            let Some(Decision::Scheduled { local, .. }) = &mut prior.decision else {
                panic!("Нужно второе назначение");
            };
            *local = "2030-01-29T11:00:00".parse().unwrap();
        }
        history.apply(Entry::Sourced(prior)).unwrap();
        if name == "other" {
            let edit = serde_json::from_value(json!({
                "act_id":"b40", "edited_at":"2030-01-15T08:30:00Z", "author":"Юрист",
                "action":{"kind":"manual", "local":"2030-01-28T11:00:00"}
            }))
            .unwrap();
            history.apply(edit).unwrap();
        }
        sessions.push(history);
    }
    let mut text = legalflow_pdf::read(PDF).unwrap();
    let f = &mut text.findings[0];
    f.kind = Kind::Cancel;
    f.day = f.previous.take();
    f.at = None;
    f.quote = "Судебное заседание 28.01.2030 отменить.".into();
    let events = BTreeSet::from(["a41".into()]);
    let doc = document(&events);
    let mut free = row();
    free.session = None;
    let holds: Vec<_> = doc
        .precautions(&text, &[free], &sessions)
        .into_iter()
        .map(|(id, review)| (id.hearing_id.clone(), review))
        .collect();
    assert_eq!(holds.len(), 2);
    let now = "2030-01-15T12:00:00Z".parse().unwrap();
    for ((name, hold), session) in holds.into_iter().zip(&mut sessions) {
        assert_eq!(name, session.hearing().identity().hearing_id);
        session.apply(Entry::Review(hold)).unwrap();
        assert!(session.hearing().calendar(now).is_none());
    }
    assert!(sessions[2].hearing().calendar(now).is_some());
    sessions[0].apply(Entry::Sourced(record(3))).unwrap();
    let result = doc.reconcile(&text, &[row()], &sessions).unwrap();
    let update = doc.clarification(&result);
    let act = result.record().clone();
    sessions[0].apply(Entry::Sourced(act)).unwrap();
    for session in &mut sessions {
        if session.needs_review(&update) {
            session.apply(Entry::Review(update.clone())).unwrap();
        }
    }
    assert_eq!(sessions[0].hearing().status(), Status::Cancelled);
    assert!(sessions[0].hearing().calendar(now).is_none());
    let retained = sessions[1].hearing().calendar(now).unwrap();
    assert!(retained.contains("DTSTART:20300128T080000Z"));
    assert!(sessions[1].hearing().selected().is_some());
    assert!(sessions[2].hearing().calendar(now).is_some());
}

#[test]
fn separate_delivery_attaches_only_an_invitation_not_already_issued() {
    let text = legalflow_pdf::read(PDF).unwrap();
    let events = BTreeSet::from(["a41".into()]);
    let id = super::identity();
    for (initial, issued) in [("10", false), ("11", true)] {
        let tmp = setup();
        let root = tmp.path();
        run(root, &with_move(&format!("2030-01-30T{initial}:00:00")));
        let path = root.join("db");
        let mut store = Store::open(&path).unwrap();
        let current = store.load(&id).unwrap();
        let mut letter = current.records().last().unwrap().0.clone();
        letter.source = Source::Mail;
        letter.record_id = "mail-a41".into();
        let Some(Decision::Scheduled { local, .. }) = &mut letter.decision else {
            panic!("Нужно назначение");
        };
        *local = "2030-01-30T10:00:00".parse().unwrap();
        store.record(&id, 1, &Entry::Sourced(letter)).unwrap();
        let histories = [store.load(&id).unwrap()];
        let result = document(&events)
            .reconcile(&text, &[row()], &histories)
            .unwrap();
        let tx = store.case_session().unwrap();
        tx.record_text(&result, true).unwrap();
        tx.finish().unwrap();
        drop(store);

        let mut request = super::inbox()["chat"].clone();
        request["as_of"] = json!("2030-01-15T11:00:00Z");
        request["hearing"] = json!(id);
        request["title"] = json!(super::example()["cards"][0]["title"]);
        request["parties"] = json!("ООО «Ромашка»");
        request["reply"] = json!("accepted");
        let file = root.join("request.json");
        std::fs::write(&file, request.to_string()).unwrap();
        let deliver = || -> serde_json::Value {
            let out = std::process::Command::new(env!("CARGO_BIN_EXE_legalflow"))
                .arg("deliver")
                .arg(&file)
                .arg("--db")
                .arg(&path)
                .output()
                .unwrap();
            assert!(out.status.success());
            serde_json::from_slice(&out.stdout).unwrap()
        };
        let response = deliver();
        assert_eq!(response["received"].as_array().unwrap().len(), 1);
        let message = &response["received"][0];
        assert!(message["text"].as_str().unwrap().contains("11:00"));
        if issued {
            assert!(message["ics"].is_null());
        } else {
            let ics = message["ics"].as_str().unwrap();
            assert!(ics.contains("DTSTART:20300130T080000Z"));
        }
        assert_eq!(deliver()["received"], json!([]));
    }
}

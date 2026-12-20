use super::{Value, first, fs, inbox, json, only, run, setup, variants::edit};
use legalflow_hearings::Identity;
use legalflow_storage::Store;
use std::path::Path;

fn identity(session: &str) -> Identity {
    serde_json::from_value(json!({
        "case_id":"romashka11","proceeding_id":"first","court_id":"demo",
        "hearing_id":session,"number":"Д-011/2030","court":"Учебный суд Москвы"
    }))
    .unwrap()
}

pub(super) fn calendar(root: &Path, session: &str) -> Option<String> {
    let mut db = Store::read_only(&root.join("db")).unwrap();
    let history = db.load(&identity(session)).unwrap();
    let now = "2030-01-16T12:10:00Z".parse().unwrap();
    history.hearing().calendar(now)
}

fn no_invitation(root: &Path, report: &Value) {
    assert_ne!(report["review"], json!([]));
    for message in report["received"].as_array().unwrap() {
        assert_eq!(message["files"], json!([]));
    }
    assert_eq!(run(root, &inbox())["received"], json!([]));
    assert!(calendar(root, "session").is_none());
}

fn pair(root: &Path, reverse: bool, separate: bool, chain: bool) {
    only(root, 17);
    let path = root.join("mail/17.eml");
    let raw = fs::read_to_string(&path).unwrap();
    let (head, first) = raw.split_at(raw.find("Определение от").unwrap());
    let second = first.replace("a41", "a42").replace("30.01", "31.01");
    let second = if chain {
        second.replace("14.01", "15.01").replace("28.01", "30.01")
    } else {
        second
    };
    let (a, b) = if reverse {
        (second.as_str(), first)
    } else {
        (first, second.as_str())
    };
    let other = "Определение от 15.01.2030\nОб истребовании доказательств\n\
                 Скачать: https://kad.arbitr.ru/PdfDocument/romashka11/701/request.pdf\n";
    if separate {
        fs::write(path, format!("{head}{a}\n{other}")).unwrap();
        fs::write(root.join("mail/18.eml"), format!("{head}{b}")).unwrap();
        let manifest = root.join("mail/inbox.json");
        let mut rows: Vec<Value> = serde_json::from_slice(&fs::read(&manifest).unwrap()).unwrap();
        let mut entry = rows[0].clone();
        entry["uid"] = json!(18);
        rows.push(entry);
        fs::write(manifest, json!(rows).to_string()).unwrap();
    } else {
        fs::write(path, format!("{head}{a}\n{b}\n{other}")).unwrap();
    }
}

#[test]
fn competing_transfers_do_not_pick_a_date_by_row_or_envelope_order() {
    for (reverse, separate) in [(false, false), (true, false), (false, true), (true, true)] {
        let tmp = setup();
        let root = tmp.path();
        run(root, &first());
        pair(root, reverse, separate, false);
        let report = run(root, &inbox());
        assert!(report["received"].to_string().contains("истребовании"));
        no_invitation(root, &report);
    }
}

#[test]
fn an_unambiguous_chain_uses_act_dates_and_sends_only_the_last_invitation() {
    for (reverse, separate) in [(false, false), (true, false), (false, true), (true, true)] {
        let tmp = setup();
        let root = tmp.path();
        run(root, &first());
        pair(root, reverse, separate, true);
        let report = run(root, &inbox());
        assert_eq!(report["review"], json!([]));
        let received = report["received"].to_string();
        assert_eq!(received.matches("BEGIN:VCALENDAR").count(), 1);
        assert!(received.contains("DTSTART:20300131T080000Z"));
        assert!(calendar(root, "session").unwrap().contains("SEQUENCE:4"));
    }
}

#[test]
fn an_unlinked_cancellation_or_another_direct_transfer_keeps_the_decision_separate() {
    for cancellation in [false, true] {
        let tmp = setup();
        let root = tmp.path();
        run(root, &first());
        only(root, 11);
        edit(root, 11, |raw| {
            let title = "Об истребовании доказательств";
            if cancellation {
                return raw.replace(title, "Об отмене судебного заседания");
            }
            let change = "Перенесено с 28.01.2030 11:00 на 30.01.2030 12:00 (МСК), зал 7";
            raw.replacen(title, &format!("Об отложении\n{change}"), 1)
                .replace(title, &format!("Об отложении</td>\n<td>{change}"))
        });
        let report = run(root, &inbox());
        assert_eq!(report["cases"][1]["documents"][0]["event"], "902");
        assert_eq!(report["mail_results"][0]["status"], "Частично");
        no_invitation(root, &report);
    }
}

#[test]
fn a_known_judgment_cannot_become_a_transfer_with_the_same_number() {
    let tmp = setup();
    let root = tmp.path();
    let mut input = first();
    let events = input["cards"][0]["kad"]["events"].as_array_mut().unwrap();
    events.push(json!({
        "id":"a41","date":"2030-01-14","title":"Решение о взыскании долга"
    }));
    run(root, &input);
    only(root, 17);
    let report = run(root, &inbox());
    assert_eq!(report["mail_results"][0]["status"], "На сверке");
    assert_eq!(report["calls"], json!(["Почта"]));
    assert_eq!(report["cases"][0]["documents"], json!([]));
    assert_eq!(report["received"], json!([]));
}

#[test]
fn a_judgment_reported_by_kad_later_is_not_a_second_source_of_the_transfer() {
    let tmp = setup();
    let root = tmp.path();
    run(root, &first());
    only(root, 17);
    let initial = run(root, &inbox());
    assert_eq!(initial["review"], json!([]));
    assert!(calendar(root, "session").is_some());
    let mut input = first();
    input["action"] = json!("poll");
    input["query"] = json!("https://kad.arbitr.ru/Card/romashka11.first.demo");
    input["as_of"] = json!("2030-01-15T11:00:00Z");
    let events = input["cards"][0]["kad"]["events"].as_array_mut().unwrap();
    events.push(json!({
        "id":"a41","date":"2030-01-14","title":"О взыскании долга",
        "document_kind":"Решение"
    }));
    let report = run(root, &input);
    let sources = report["mail_events"][0]["sources"].as_array().unwrap();
    assert_eq!(sources.len(), 1);
    assert_eq!(sources[0]["source"], "Почта");
    assert!(report["kad_history"][40]["review"].is_string());
    assert_eq!(report["received"].as_array().unwrap().len(), 1);
    assert_eq!(report["received"][0]["files"], json!([]));
    assert!(calendar(root, "session").is_none());
    assert_eq!(run(root, &input)["received"], json!([]));
}

#[test]
fn two_new_mail_uids_with_contradictory_kinds_do_not_borrow_an_act_id() {
    for reverse in [false, true] {
        let tmp = setup();
        let root = tmp.path();
        run(root, &first());
        pair(root, reverse, true, false);
        let uid = if reverse { 17 } else { 18 };
        edit(root, uid, |mut raw| {
            let begin = raw.find("Определение от").unwrap();
            let end = raw.find("Скачать:").unwrap();
            raw.replace_range(begin..end, "Решение от 14.01.2030\nО взыскании долга\n");
            raw.replace("a42", "a41")
        });
        let report = run(root, &inbox());
        assert_eq!(report["review"].as_array().unwrap().len(), 2);
        assert_eq!(report["cases"][0]["mail_count"], 1);
        assert_eq!(report["cases"][0]["documents"][0]["event"], "701");
        let text = report["received"].to_string();
        assert_eq!(text.matches("истребовании").count(), 1);
        assert!(text.contains("сверка"));
        assert_eq!(report["received"].as_array().unwrap().len(), 2);
        no_invitation(root, &report);
    }
}

fn two_sessions() -> Value {
    let mut input = first();
    let events = input["cards"][0]["kad"]["events"].as_array_mut().unwrap();
    let mut other = events.last().unwrap().clone();
    other["id"] = json!("b40");
    other["hearing"]["id"] = json!("other");
    other["hearing"]["decision"]["local"] = json!("2030-01-29T11:00:00");
    events.push(other);
    input
}

#[test]
fn a_corrected_second_session_at_the_old_time_is_also_a_candidate() {
    let tmp = setup();
    let root = tmp.path();
    run(root, &two_sessions());
    let edit = serde_json::from_value(json!({
        "act_id":"b40", "edited_at":"2030-01-15T08:30:00Z", "author":"Юрист",
        "action":{"kind":"manual", "local":"2030-01-28T11:00:00"}
    }))
    .unwrap();
    Store::open(&root.join("db"))
        .unwrap()
        .record(&identity("other"), 1, &edit)
        .unwrap();
    only(root, 17);
    let report = run(root, &inbox());
    assert_eq!(report["mail_results"][0]["status"], "На сверке");
    assert_eq!(report["calls"], json!(["Почта"]));
    assert_eq!(report["cases"][0]["mail_count"], 0);
    for key in ["other", "session"] {
        let file = calendar(root, key).unwrap();
        assert!(file.contains("DTSTART:20300128T080000Z"));
    }
}

#[test]
fn a_disputed_time_is_visible_in_the_mail_report_and_the_calendar() {
    let tmp = setup();
    let root = tmp.path();
    run(root, &first());
    super::kad(root, false, "2030-01-15T09:00:00Z");
    only(root, 17);
    edit(root, 17, |s| {
        s.replace("30.01.2030 11:00", "30.01.2030 12:00")
    });
    let report = run(root, &inbox());
    assert_ne!(report["mail_results"][0]["status"], "Полностью");
    assert!(
        !report["mail_results"]
            .to_string()
            .contains("Уже известно из КАД")
    );
    no_invitation(root, &report);
}

#[test]
fn conflicting_transfers_stay_disputed_across_two_separate_inbox_runs() {
    for (reverse, later_act) in [(false, false), (true, false), (false, true), (true, true)] {
        let tmp = setup();
        let root = tmp.path();
        run(root, &first());
        pair(root, reverse, true, false);
        if later_act {
            edit(root, if reverse { 17 } else { 18 }, |s| {
                s.replace("14.01.2030", "15.01.2030")
            });
        }
        let path = root.join("mail/inbox.json");
        let rows: Vec<Value> = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        fs::write(&path, json!([rows[0]]).to_string()).unwrap();
        let report = run(root, &inbox());
        assert_eq!(report["review"], json!([]));
        assert!(calendar(root, "session").is_some());
        fs::write(&path, json!(rows).to_string()).unwrap();
        let mut later = inbox();
        later["as_of"] = json!("2030-01-15T10:30:00Z");
        let next = run(root, &later);
        assert_eq!(next["received"].as_array().unwrap().len(), 1);
        assert!(next["received"].to_string().contains("приостановлен"));
        no_invitation(root, &next);
    }
}

#[test]
fn two_times_for_one_act_block_the_file_in_one_or_two_letters() {
    for separate in [false, true] {
        let tmp = setup();
        let root = tmp.path();
        run(root, &first());
        pair(root, false, separate, false);
        edit(root, if separate { 18 } else { 17 }, |s| {
            s.replace("a42", "a41")
        });
        let report = run(root, &inbox());
        assert_eq!(report["cases"][0]["mail_count"], 1);
        assert_eq!(report["cases"][0]["documents"][0]["event"], "701");
        no_invitation(root, &report);
    }
}

fn cancel_without_time(root: &Path) {
    only(root, 17);
    edit(root, 17, |mut raw| {
        let start = raw.find("Определение от").unwrap();
        let end = raw.find("Скачать:").unwrap();
        raw.replace_range(
            start..end,
            "Определение от 15.01.2030\nОб отмене судебного заседания\n",
        );
        raw.replace("a41", "a42")
    });
}

#[test]
fn clarified_cancellation_releases_only_the_unaffected_session_and_only_its_own_hold() {
    for kad_first in [false, true] {
        for (second, same_date) in [(false, true), (true, true), (false, false)] {
            let tmp = setup();
            let root = tmp.path();
            let mut input = two_sessions();
            run(root, &input);
            let original = calendar(root, "other").unwrap();
            assert!(original.contains("DTSTART:20300129T080000Z"));
            cancel_without_time(root);
            if second {
                edit(root, 17, |raw| {
                    let start = raw.find("Определение от").unwrap();
                    let another = raw[start..].replace("a42", "a43");
                    format!("{raw}\n{another}")
                });
            }
            input["action"] = json!("poll");
            input["query"] = json!("https://kad.arbitr.ru/Card/romashka11.first.demo");
            input["as_of"] = if kad_first {
                json!("2030-01-15T09:00:00Z")
            } else {
                json!("2030-01-15T11:00:00Z")
            };
            let events = input["cards"][0]["kad"]["events"].as_array_mut().unwrap();
            let date = if same_date {
                "2030-01-15"
            } else {
                "2030-01-14"
            };
            events.push(json!({
                "id":"a42","date":date,"title":"Определение об отмене судебного заседания",
                "hearing":{"id":"session","order":3,"decision":{"kind":"cancelled"}}
            }));
            if kad_first {
                run(root, &input);
            }
            let mail = run(root, &inbox());
            assert!(!mail["received"].to_string().contains("BEGIN:VCALENDAR"));
            if !kad_first {
                assert!(calendar(root, "session").is_none());
                assert!(calendar(root, "other").is_none());
                let poll = run(root, &input);
                assert!(!poll["received"].to_string().contains("BEGIN:VCALENDAR"));
            }
            let repeat = run(root, &inbox());
            assert_eq!(repeat["received"], json!([]));
            let clarified = repeat["review"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|row| row["clarification"].is_string())
                .count();
            assert_eq!(clarified, usize::from(!kad_first && same_date));
            assert!(calendar(root, "session").is_none());
            let expected = (same_date && !second).then_some(original);
            assert_eq!(calendar(root, "other"), expected);
        }
    }
}

#[test]
fn the_first_file_is_sent_when_another_sessions_cancellation_is_clarified() {
    let tmp = setup();
    let root = tmp.path();
    run(root, &first());
    cancel_without_time(root);
    let mail = run(root, &inbox());
    no_invitation(root, &mail);

    let mut poll = two_sessions();
    poll["action"] = json!("poll");
    poll["query"] = json!("https://kad.arbitr.ru/Card/romashka11.first.demo");
    poll["as_of"] = json!("2030-01-15T11:00:00Z");
    let pending = run(root, &poll);
    assert!(!pending["received"].to_string().contains("BEGIN:VCALENDAR"));
    assert!(calendar(root, "other").is_none());

    poll["as_of"] = json!("2030-01-15T12:00:00Z");
    let events = poll["cards"][0]["kad"]["events"].as_array_mut().unwrap();
    events.push(json!({
        "id":"a42","date":"2030-01-15","title":"Определение об отмене судебного заседания",
        "hearing":{"id":"session","order":3,"decision":{"kind":"cancelled"}}
    }));
    let confirmed = run(root, &poll);
    let text = confirmed["received"].to_string();
    assert_eq!(text.matches("BEGIN:VCALENDAR").count(), 1);
    assert!(text.contains("DTSTART:20300129T080000Z"));
    assert!(calendar(root, "other").is_some());
    assert!(calendar(root, "session").is_none());
    assert_eq!(run(root, &poll)["received"], json!([]));
    assert_eq!(run(root, &inbox())["received"], json!([]));
}

#[test]
fn an_earlier_kad_act_cannot_resolve_a_later_or_same_day_dispute() {
    for cancellation in [false, true] {
        for kad_first in [false, true] {
            let tmp = setup();
            let root = tmp.path();
            run(root, &first());
            if cancellation {
                cancel_without_time(root);
            } else {
                pair(root, false, false, false);
            }
            if kad_first {
                super::kad(root, false, "2030-01-15T09:00:00Z");
            }
            let report = run(root, &inbox());
            no_invitation(root, &report);
            let next = super::kad(root, false, "2030-01-15T11:00:00Z");
            assert!(!next["received"].to_string().contains("BEGIN:VCALENDAR"));
            assert!(calendar(root, "session").is_none());
            let last = super::kad(root, true, "2030-01-15T12:00:00Z");
            assert!(!last["received"].to_string().contains("BEGIN:VCALENDAR"));
            assert!(calendar(root, "session").is_none());
            let mut db = Store::read_only(&root.join("db")).unwrap();
            let history = db.load(&identity("session")).unwrap();
            assert_eq!(
                history.hearing().status(),
                legalflow_hearings::Status::Cancelled
            );
            assert!(history.hearing().order_warning().is_none());
        }
    }
}

#[test]
fn a_known_appointment_without_new_time_does_not_hold_an_independent_session() {
    let tmp = setup();
    let root = tmp.path();
    let mut input = first();
    let events = input["cards"][0]["kad"]["events"].as_array_mut().unwrap();
    events.pop();
    let mut other = events.last().unwrap().clone();
    other["id"] = json!("b39");
    other["hearing"]["id"] = json!("other");
    other["hearing"]["decision"]["local"] = json!("2030-01-26T11:00:00");
    events.push(other);
    run(root, &input);
    only(root, 17);
    edit(root, 17, |mut raw| {
        let start = raw.find("Определение от").unwrap();
        let end = raw.find("Скачать:").unwrap();
        raw.replace_range(
            start..end,
            "Определение от 05.01.2030\nО назначении судебного заседания\n",
        );
        raw.replace("a41", "a39")
    });
    let report = run(root, &inbox());
    assert_eq!(report["review"], json!([]));
    assert_eq!(report["received"], json!([]));
    for key in ["other", "session"] {
        assert!(calendar(root, key).is_some());
    }
}

#[test]
fn a_possible_cancellation_precedes_or_accompanies_the_first_mail_only_appointment() {
    for separate in [false, true] {
        let tmp = setup();
        let root = tmp.path();
        let mut input = first();
        input["mode"] = json!("mail_only");
        run(root, &input);
        cancel_without_time(root);
        if separate {
            let only_cancel = run(root, &inbox());
            assert_eq!(only_cancel["received"], json!([]));
            assert_eq!(only_cancel["review"].as_array().unwrap().len(), 1);
        }
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/mail");
        for name in ["1.headers", "1.txt"] {
            fs::copy(source.join(name), root.join("mail").join(name)).unwrap();
        }
        let path = root.join("mail/inbox.json");
        let mut rows: Vec<Value> = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        let mut earlier = rows[0].clone();
        earlier["uid"] = json!(1);
        rows.push(earlier);
        fs::write(path, json!(rows).to_string()).unwrap();
        let mut next = inbox();
        next["as_of"] = json!("2030-01-15T10:30:00Z");
        let report = run(root, &next);
        assert_eq!(report["cases"][0]["kad_count"], 0);
        assert_eq!(report["cases"][0]["mail_count"], 1);
        assert_eq!(report["received"].as_array().unwrap().len(), 1);
        no_invitation(root, &report);
    }
}

#[test]
fn a_disagreement_between_versions_cannot_hide_a_cancellation_or_a_second_move() {
    for (html_first, cancel) in [(true, true), (false, true), (true, false), (false, false)] {
        let tmp = setup();
        let root = tmp.path();
        run(root, &first());
        only(root, 11);
        edit(root, 11, |raw| {
            let raw = if cancel {
                raw.replacen(
                    "Об истребовании доказательств",
                    "Об отмене судебного заседания",
                    1,
                )
            } else {
                raw.replacen("30.01.2030", "31.01.2030", 1)
                    .replacen("a41", "a42", 1)
            };
            let mut parts: Vec<_> = raw.split("--sample-alt").collect();
            if html_first {
                parts.swap(1, 2);
            }
            parts.join("--sample-alt")
        });
        let report = run(root, &inbox());
        assert!(report["review"].to_string().contains("расходятся"));
        let blocked = if cancel { "701" } else { "a41" };
        assert_eq!(report["cases"][0]["mail_count"], 1);
        assert_ne!(report["cases"][0]["documents"][0]["event"], blocked);
        assert_eq!(report["cases"][1]["documents"][0]["event"], "902");
        no_invitation(root, &report);
    }
}

#[test]
fn a_newer_appointment_in_the_same_case_gets_its_own_file_after_an_unlinked_notice() {
    let tmp = setup();
    let root = tmp.path();
    run(root, &first());
    cancel_without_time(root);
    let mail = run(root, &inbox());
    no_invitation(root, &mail);
    let mut form = first();
    form["action"] = json!("poll");
    form["query"] = json!("https://kad.arbitr.ru/Card/romashka11.first.demo");
    form["as_of"] = json!("2030-01-16T10:00:00Z");
    let events = form["cards"][0]["kad"]["events"].as_array_mut().unwrap();
    let mut new = events.last().unwrap().clone();
    new["id"] = json!("a43");
    new["title"] = json!("Определение о назначении");
    new["date"] = json!("2030-01-16");
    new["hearing"]["order"] = json!(4);
    new["hearing"]["decision"]["local"] = json!("2030-01-31T11:00:00");
    events.push(new);
    let report = run(root, &form);
    let messages = report["received"].to_string();
    assert_eq!(messages.matches("BEGIN:VCALENDAR").count(), 1);
    assert!(messages.contains("DTSTART:20300131T080000Z"));
    assert!(calendar(root, "session").is_some());
}

#[test]
fn the_next_transfer_can_name_the_time_only_the_pdf_confirmed() {
    for disagreement in [false, true] {
        let tmp = setup();
        let root = tmp.path();
        let mut input = first();
        let rows = input["cards"][0]["kad"]["events"].as_array_mut().unwrap();
        let mut event = rows.last().unwrap().clone();
        event["id"] = json!("a41");
        event["date"] = json!("2030-01-14");
        event["hearing"]["order"] = json!(3);
        event["hearing"]["decision"]["local"] = json!("2030-01-30T10:00:00");
        rows.push(event);
        run(root, &input);
        only(root, 17);
        if !disagreement {
            edit(root, 17, |s| {
                s.replace("30.01.2030 11:00", "30.01.2030 10:00")
            });
        }
        let pdf = include_bytes!("../../../../examples/pdf-study/romashka.pdf");
        fs::write(root.join("mail/romashka11/a41/move.pdf"), pdf).unwrap();
        let read = run(root, &inbox());
        let plan = &read["cases"][0]["plan"];
        assert_eq!(plan[0]["start"], "2030-01-30T08:00:00Z", "{read}");
        if disagreement {
            let receipt = &read["review"][0];
            assert!(receipt["clarification"].as_str().unwrap().contains("11:00"));
            assert!(
                !receipt["warning"]
                    .as_str()
                    .unwrap()
                    .contains("приостановлена")
            );
            assert_eq!(run(root, &inbox())["review"], read["review"]);
        }
        pair(root, false, true, true);
        let mut next = inbox();
        next["as_of"] = json!("2030-01-15T11:00:00Z");
        let last = run(root, &next);
        assert_eq!(last["cases"][0]["plan"][0]["start"], "2030-01-31T08:00:00Z");
        let messages = last["received"].to_string();
        assert_eq!(messages.matches("BEGIN:VCALENDAR").count(), 1);
        let file = calendar(root, "session").unwrap();
        assert!(file.contains("DTSTART:20300131T080000Z"));
        assert_eq!(run(root, &next)["received"], json!([]));
    }
}

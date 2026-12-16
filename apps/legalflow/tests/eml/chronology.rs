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

fn calendar(root: &Path, session: &str) -> Option<String> {
    let mut db = Store::read_only(&root.join("db")).unwrap();
    let history = db.load(&identity(session)).unwrap();
    let now = "2030-01-15T12:10:00Z".parse().unwrap();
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

#[test]
fn a_corrected_second_session_at_the_old_time_is_also_a_candidate() {
    let tmp = setup();
    let root = tmp.path();
    let mut input = first();
    let events = input["cards"][0]["kad"]["events"].as_array_mut().unwrap();
    let mut other = events.last().unwrap().clone();
    other["id"] = json!("b40");
    other["hearing"]["id"] = json!("other");
    other["hearing"]["decision"]["local"] = json!("2030-01-29T11:00:00");
    events.push(other);
    run(root, &input);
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

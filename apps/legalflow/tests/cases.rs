use serde_json::{Value, json};
use std::path::Path;
use std::process::Command;

fn example() -> Value {
    serde_json::from_str(include_str!("../../../examples/case.json")).unwrap()
}

fn run(dir: &Path, input: &Value) -> Value {
    serde_json::from_slice(&invoke(dir, "case", input)).unwrap()
}

fn invoke(dir: &Path, command: &str, input: &Value) -> Vec<u8> {
    let path = dir.join("input.json");
    std::fs::write(&path, input.to_string()).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_legalflow"))
        .arg(command)
        .arg(path)
        .arg("--db")
        .arg(dir.join("cases.db"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "Не удалось добавить дело - {}",
        String::from_utf8_lossy(&output.stderr)
    );
    output.stdout
}

fn only(result: &Value) -> &Value {
    let received = result["received"].as_array().unwrap();
    assert_eq!(received.len(), 1, "{result}");
    assert_eq!(received[0]["recipient"], "owner");
    &received[0]
}

#[test]
fn one_summary_after_forty_entries_then_open_by_link() {
    let tmp = tempfile::tempdir().unwrap();
    let mut input = example();
    let first = run(tmp.path(), &input);
    assert_eq!(first["calls"], json!(["КАД"]));
    assert_eq!(first["kad_count"], 40);
    let message = only(&first);
    let text = message["text"].as_str().unwrap();
    for detail in [
        "Д-011/2030",
        "Ромашка",
        "Учебный покупатель",
        "поставки № 17",
        "Первая инстанция",
        "28.01.2030 11:00",
        "UTC+03:00",
        "зал 7",
        "Представить расчёт",
        "22.01.2030",
    ] {
        assert!(text.contains(detail), "{detail} - {text}");
    }
    let files = message["files"].as_array().unwrap();
    assert_eq!(files.len(), 1);
    let file = files[0].as_str().unwrap();
    assert!(file.contains("DTSTART:20300128T080000Z"));
    assert!(!file.contains("20300125"));
    input["query"] = first["link"].clone();
    input["client"] = json!("buyer");
    input["mode"] = json!("mail_only");
    let again = run(tmp.path(), &input);
    assert_eq!(again["received"], json!([]));
    assert_eq!(again["client"], "seller");
    assert_eq!(again["mode"], "monitor");
    assert_eq!(again["kad_count"], 40);
}

fn action(input: &Value, name: &str, link: &Value) -> Value {
    let mut next = input.clone();
    next["action"] = json!(name);
    next["query"] = link.clone();
    next["client"] = Value::Null;
    next["mode"] = Value::Null;
    next
}

#[test]
fn stopping_control_preserves_history_and_prevents_another_lookup() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let input = example();
    let initial = run(dir, &input);
    let link = &initial["link"];
    let mut stop = action(&input, "stop", link);
    stop["chat"]["subscribed"] = json!(false);
    let stopped = run(dir, &stop);
    assert_eq!(stopped["mode"], "mail_only");
    assert_eq!(stopped["calls"], json!([]));
    assert_eq!(stopped["received"], json!([]));
    let poll = run(dir, &action(&input, "poll", link));
    assert_eq!(poll["calls"], json!([]));
    assert_eq!(poll["confirmed"], initial["confirmed"]);
    assert_eq!(poll["kad_history"], initial["kad_history"]);
}

#[test]
fn preview_suggests_a_known_client_or_asks_and_never_monitors() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let mut input = example();
    input["client"] = Value::Null;
    input["mode"] = Value::Null;
    let preview = run(dir, &input);
    assert_eq!(preview["suggested"], "seller");
    assert!(preview["prompt"].as_str().unwrap().contains("Ромашка"));
    assert!(preview["mode"].is_null());
    assert_eq!(preview["received"], json!([]));
    assert_eq!(preview["calls"], json!(["КАД"]));
    let link = &preview["link"];
    assert_eq!(run(dir, &action(&input, "poll", link))["calls"], json!([]));

    input["known_clients"] = json!([]);
    input["query"] = link.clone();
    let ask = run(dir, &input);
    assert_eq!(ask["prompt"], "Чьи интересы мы представляем?");
    assert_eq!(ask["parties"].as_array().unwrap().len(), 2);
    input["client"] = json!("buyer");
    let card = run(dir, &input);
    assert_eq!(card["client"], "buyer");
    assert_eq!(card["modes"], json!(["Только почта", "Взять на контроль"]));
    assert_eq!(run(dir, &action(&input, "poll", link))["calls"], json!([]));
    input["mode"] = json!("monitor");
    let result = run(dir, &input);
    assert_eq!(result["client"], "buyer");
    let text = only(&result)["text"].as_str().unwrap();
    assert!(!text.contains("Представить расчёт"));
}

#[test]
fn only_mail_then_monitoring_reuses_the_sent_file_even_if_room_was_missing() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let mut input = example();
    input["mode"] = json!("mail_only");
    input["cards"][0]["mail"]["events"][0]["hearing"]["decision"]["room"] = Value::Null;
    let first = run(dir, &input);
    assert_eq!(first["kad_count"], 0);
    assert_eq!(first["received"], json!([]));
    let link = &first["link"];
    let poll = run(dir, &action(&input, "poll", link));
    assert_eq!(poll["calls"], json!([]));
    assert_eq!(poll["mode"], "mail_only");
    let mail = action(&input, "mail", link);
    let notice = run(dir, &mail);
    assert_eq!(notice["calls"], json!(["Почта"]));
    assert_eq!(notice["mail_count"], 1);
    assert_eq!(only(&notice)["files"].as_array().unwrap().len(), 1);
    assert_eq!(run(dir, &mail)["received"], json!([]));
    let control = action(&input, "monitor", link);
    let summary = run(dir, &control);
    assert_eq!(summary["calls"], json!(["КАД"]));
    assert_eq!(summary["kad_count"], 40);
    assert_eq!(only(&summary)["files"], json!([]));
    let text = only(&summary)["text"].as_str().unwrap();
    assert!(text.contains("28.01.2030 11:00") && text.contains("зал 7"));
    assert_eq!(run(dir, &control)["received"], json!([]));
    assert_eq!(run(dir, &input)["mode"], "monitor");
}

#[test]
fn interrupted_read_then_recovery_and_one_change_from_both_sources() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let mut partial = example();
    partial["cards"][0]["kad"]["complete"] = json!(false);
    partial["cards"][0]["kad"]["events"]
        .as_array_mut()
        .unwrap()
        .pop();
    let failed = run(dir, &partial);
    assert_eq!(failed["received"], json!([]));
    assert_eq!(failed["kad_count"], 0);
    assert!(failed["warning"].as_str().unwrap().contains("КАД"));
    assert_eq!(failed["mode"], "monitor");
    let link = &failed["link"];
    let mut poll = action(&example(), "poll", link);
    poll["as_of"] = json!("2030-01-16T06:00:00Z");
    let recovered = run(dir, &poll);
    assert_eq!(recovered["kad_count"], 40);
    assert_eq!(only(&recovered)["files"].as_array().unwrap().len(), 1);
    assert_eq!(run(dir, &poll)["received"], json!([]));
    poll["as_of"] = json!("2030-01-17T06:00:00Z");
    let cancel = json!({
        "id": "a41", "title": "Отмена", "date": "2030-01-17",
        "hearing": {"id": "session", "order": 3, "decision": {"kind": "cancelled"}}
    });
    for source in ["kad", "mail"] {
        let list = &mut poll["cards"][0][source]["events"];
        list.as_array_mut().unwrap().push(cancel.clone());
    }
    let change = run(dir, &poll);
    assert_eq!(change["kad_count"], 41);
    let text = only(&change)["text"].as_str().unwrap();
    assert!(text.contains("Отменено") && text.contains("28.01.2030"));
    assert_eq!(only(&change)["files"], json!([]));
    let mail = run(dir, &action(&poll, "mail", link));
    assert_eq!(mail["mail_count"], 2);
    assert_eq!(mail["received"], json!([]));
    assert_eq!(run(dir, &poll)["received"], json!([]));
}

#[test]
fn disputed_time_and_a_second_proceeding_do_not_share_a_calendar() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let mut input = example();
    let mut other = input["cards"][0].clone();
    other["proceeding_id"] = json!("dispute");
    input["cards"].as_array_mut().unwrap().push(other);
    let choose = run(dir, &input);
    assert_eq!(choose["received"], json!([]));
    let options = choose["choices"].as_array().unwrap();
    assert_eq!(options.len(), 2);
    input["query"] = options[0]["link"].clone();
    input["mode"] = json!("mail_only");
    let first = run(dir, &input);
    let link = &first["link"];
    input["cards"][0]["mail"]["events"][0]["hearing"]["decision"]["local"] =
        json!("2030-01-28T12:00:00");
    only(&run(dir, &action(&input, "mail", link)));
    let review = run(dir, &action(&input, "monitor", link));
    let message = only(&review);
    assert_eq!(message["files"], json!([]));
    let text = message["text"].as_str().unwrap();
    assert!(text.contains("сверк") && text.contains("11:00") && text.contains("12:00"));
    input["query"] = options[1]["link"].clone();
    input["mode"] = json!("monitor");
    let second = run(dir, &input);
    let file = only(&second)["files"][0].as_str().unwrap();
    assert!(file.contains("UID:romashka11.dispute.demo.session"));
    assert_ne!(first["link"], second["link"]);
}

#[test]
fn unsafe_link_and_unconfirmed_chat_do_not_start_a_lookup() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    for link in [
        "https://kad.arbitr.ru.evil.invalid/Card/romashka11.first.demo",
        "https://kad.arbitr.ru@fake.invalid/Card/romashka11.first.demo",
        "https://kad.arbitr.ru/Card/../secret",
    ] {
        let mut input = example();
        input["query"] = json!(link);
        assert_eq!(run(dir, &input)["calls"], json!([]));
    }
    let mut denied = example();
    denied["chat"]["confirmed_private_chat"] = json!(false);
    let result = run(dir, &denied);
    assert_eq!(result["calls"], json!([]));
    assert_eq!(result["received"], json!([]));
    assert!(result["parties"].is_null());
    only(&run(dir, &example()));
}

#[test]
fn new_motion_without_a_hearing_is_reported_once_mail_first() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let mut input = example();
    let card = run(dir, &input);
    let link = &card["link"];
    let motion = json!({"id": "a41", "date": "2030-01-16", "title": "Ходатайство ответчика"});
    for source in ["kad", "mail"] {
        let list = &mut input["cards"][0][source]["events"];
        list.as_array_mut().unwrap().push(motion.clone());
    }
    input["as_of"] = json!("2030-01-16T06:00:00Z");
    let mail = run(dir, &action(&input, "mail", link));
    let message = only(&mail);
    assert_eq!(message["files"], json!([]));
    assert!(message["text"].as_str().unwrap().contains("Ходатайство"));
    let poll = run(dir, &action(&input, "poll", link));
    assert_eq!(poll["received"], json!([]));
    assert_eq!(poll["kad_count"], 41);
}

#[test]
fn successful_reopen_can_finish_but_never_repeat_an_interrupted_first_read() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let mut input = example();
    input["cards"][0]["kad"]["complete"] = json!(false);
    let pending = run(dir, &input);
    assert!(pending["kad_success"].is_null());
    assert_eq!(pending["received"], json!([]));
    let mut restored = action(&example(), "open", &pending["link"]);
    restored["as_of"] = json!("2030-01-16T06:00:00Z");
    let first = run(dir, &restored);
    assert_eq!(first["calls"], json!(["КАД"]));
    assert_eq!(first["kad_count"], 40);
    only(&first);
    assert_eq!(run(dir, &restored)["received"], json!([]));
}

#[test]
fn another_party_or_court_cannot_overwrite_the_saved_client() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let input = example();
    let first = run(dir, &input);
    for field in ["court", "party"] {
        let mut changed = input.clone();
        if field == "court" {
            changed["cards"][0]["court"] = json!("Другой учебный суд");
        } else {
            changed["cards"][0]["parties"][0]["name"] = json!("Другая сторона");
        }
        let result = run(dir, &changed);
        assert!(result["warning"].as_str().unwrap().contains("сверка"));
        assert_eq!(result["received"], json!([]));
        assert!(result["client"].is_null());
    }
    let mut reordered = input;
    reordered["cards"][0]["parties"]
        .as_array_mut()
        .unwrap()
        .reverse();
    let same = run(dir, &reordered);
    assert_eq!(same["client"], first["client"]);
    assert_eq!(same["received"], json!([]));
}

fn update(id: &str, order: u32) -> Value {
    let mut next = example()["cards"][0]["mail"]["events"][0].clone();
    next["id"] = json!(id);
    next["hearing"]["order"] = json!(order);
    next["title"] = json!(format!("Новый акт {id}"));
    next
}

fn push(input: &mut Value, source: &str, event: Value) {
    input["cards"][0][source]["events"]
        .as_array_mut()
        .unwrap()
        .push(event);
}

#[test]
fn late_success_preserves_both_later_outages_and_late_failure_is_ignored() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let link = &run(dir, &example())["link"];
    let mut poll = action(&example(), "poll", link);
    let mut failed = poll.clone();
    failed["as_of"] = json!("2030-01-17T06:00:00Z");
    failed["cards"][0]["kad"]["complete"] = json!(false);
    failed["cards"][0]["mail"]["complete"] = json!(false);
    run(dir, &failed);
    run(dir, &action(&failed, "mail", link));
    poll["as_of"] = json!("2030-01-16T06:00:00Z");
    let mut cancel = update("a41", 3);
    cancel["hearing"]["decision"] = json!({"kind":"cancelled"});
    push(&mut poll, "kad", cancel);
    let result = run(dir, &poll);
    only(&result);
    let warning = result["warning"].as_str().unwrap();
    assert!(warning.contains("КАД") && warning.contains("Почта"));
    poll["as_of"] = json!("2030-01-18T06:00:00Z");
    run(dir, &poll);
    run(dir, &action(&poll, "mail", link));
    assert!(run(dir, &failed)["warning"].is_null());
}

#[test]
fn new_act_with_unchanged_time_is_visible_and_broken_order_requires_review() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let link = &run(dir, &example())["link"];
    let mut poll = action(&example(), "poll", link);
    poll["as_of"] = json!("2030-01-16T06:00:00Z");
    push(&mut poll, "kad", update("a41", 3));
    push(&mut poll, "mail", update("a41", 3));
    let change = run(dir, &poll);
    assert!(only(&change)["text"].as_str().unwrap().contains("a41"));
    assert_eq!(only(&change)["files"], json!([]));
    assert_eq!(
        run(dir, &action(&poll, "mail", link))["received"],
        json!([])
    );
    poll["as_of"] = json!("2030-01-17T06:00:00Z");
    let mut conflict = update("a42", 3);
    conflict["hearing"]["decision"] = json!({"kind":"cancelled"});
    push(&mut poll, "kad", conflict);
    let review = run(dir, &poll);
    assert!(only(&review)["text"].as_str().unwrap().contains("сверк"));
    assert_eq!(only(&review)["files"], json!([]));
}

#[test]
fn fresh_appointment_after_cancellation_needs_a_file_even_at_the_same_time() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let mut input = example();
    input["mode"] = json!("mail_only");
    let link = &run(dir, &input)["link"];
    let mut mail = action(&input, "mail", link);
    only(&run(dir, &mail));
    mail["as_of"] = json!("2030-01-16T06:00:00Z");
    let mut cancel = update("a41", 3);
    cancel["hearing"]["decision"] = json!({"kind":"cancelled"});
    push(&mut mail, "mail", cancel.clone());
    only(&run(dir, &mail));
    push(&mut mail, "kad", cancel);
    push(&mut mail, "kad", update("a42", 4));
    let result = run(dir, &action(&mail, "monitor", link));
    let file = only(&result)["files"][0].as_str().unwrap();
    assert!(file.contains("SEQUENCE:4"));
}

#[test]
fn renewal_in_a_later_check_does_not_depend_on_arrival_order() {
    for reversed in [true, false] {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let link = &run(dir, &example())["link"];
        let mut poll = action(&example(), "poll", link);
        poll["as_of"] = json!("2030-01-17T06:00:00Z");
        let mut cancellation = update("a41", 3);
        cancellation["hearing"]["decision"] = json!({"kind":"cancelled"});
        let mut events = [cancellation, update("a42", 4)];
        if reversed {
            events.reverse();
        }
        for event in events {
            push(&mut poll, "kad", event.clone());
            push(&mut poll, "mail", event);
        }
        let result = run(dir, &poll);
        let file = only(&result)["files"][0].as_str().unwrap();
        assert!(file.contains("DTSTART:20300128T080000Z") && file.contains("SEQUENCE:4"));
        assert_eq!(run(dir, &poll)["received"], json!([]));
        let mail = run(dir, &action(&poll, "mail", link));
        assert_eq!(mail["received"], json!([]));
    }
}

#[test]
fn previous_mail_check_and_receipt_are_reused_when_the_card_has_no_hearings() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let mut input = example();
    let id = json!({
        "case_id":"romashka11", "proceeding_id":"first", "court_id":"demo",
        "hearing_id":"session", "number":"Д-011/2030", "court":"Учебный суд Москвы"
    });
    let at = "2030-01-14T06:00:00Z";
    let before = json!({
        "as_of": at, "hearing": id, "reports": [],
        "checks": [{"source":"mail", "at":at, "reports":[{
            "source":"mail", "record_id":"m1", "act_id":"a40", "order":2,
            "received_at":"2030-01-13T06:00:00Z", "act_date":"2030-01-10",
            "act":"Определение об отложении",
            "decision":input["cards"][0]["mail"]["events"][0]["hearing"]["decision"]
        }]}]
    });
    invoke(dir, "replay", &before);
    let mut delivery = input["chat"].clone();
    delivery["hearing"] = id;
    delivery["as_of"] = json!(at);
    delivery["parties"] = json!("Наш клиент ООО «Ромашка»");
    delivery["title"] = json!("Долг");
    delivery["reply"] = json!("accepted");
    let sent: Value = serde_json::from_slice(&invoke(dir, "deliver", &delivery)).unwrap();
    assert!(only(&sent)["ics"].is_string());
    let kad = &mut input["cards"][0]["kad"]["events"];
    kad.as_array_mut().unwrap().truncate(38);
    let first = run(dir, &input);
    let message = only(&first);
    assert!(message["text"].as_str().unwrap().contains("28.01.2030"));
    assert_eq!(message["files"], json!([]));
    let mut mail = action(&input, "mail", &first["link"]);
    let mut cancel = update("a41", 3);
    cancel["hearing"]["decision"] = json!({"kind":"cancelled"});
    push(&mut mail, "mail", cancel);
    let result = run(dir, &mail);
    assert!(only(&result)["text"].as_str().unwrap().contains("Отменено"));
    assert_eq!(run(dir, &mail)["received"], json!([]));
}

#[test]
fn first_summary_explains_a_conflicting_order() {
    let tmp = tempfile::tempdir().unwrap();
    let mut input = example();
    let mut conflict = update("a41", 2);
    conflict["hearing"]["decision"] = json!({"kind":"cancelled"});
    push(&mut input, "kad", conflict);
    let first = run(tmp.path(), &input);
    let text = only(&first)["text"].as_str().unwrap();
    assert!(text.contains("сверк") && text.contains("порядок противоречат истории"));
    assert_eq!(only(&first)["files"], json!([]));
}

#[test]
fn a_verified_link_cannot_select_another_card_through_its_number() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let mut input = example();
    input["query"] = json!("https://kad.arbitr.ru/Card/romashka11.first.demo");
    input["cards"][0]["proceeding_id"] = json!("other");
    input["cards"][0]["number"] = input["query"].clone();
    let result = run(dir, &input);
    assert!(result["client"].is_null());
    assert_eq!(result["received"], json!([]));
    let other = json!("https://kad.arbitr.ru/Card/romashka11.other.demo");
    let poll = run(dir, &action(&input, "poll", &other));
    assert_eq!(poll["calls"], json!([]));

    let mut many = example();
    let mut broken = many["cards"][0].clone();
    broken["proceeding_id"] = json!("../bad");
    many["cards"].as_array_mut().unwrap().push(broken);
    let result = run(dir, &many);
    assert!(result["choices"].is_null());
    assert_eq!(result["received"], json!([]));
    assert!(!result.to_string().contains("../bad"));
}

#[test]
fn mixed_update_is_in_the_receipt_log_after_reopening_and_never_repeated() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let link = &run(dir, &example())["link"];
    let mut poll = action(&example(), "poll", link);
    poll["as_of"] = json!("2030-01-17T06:00:00Z");
    let motion = json!({"id":"a41","title":"Ходатайство","date":"2030-01-17"});
    push(&mut poll, "kad", motion);
    let mut cancel = update("a42", 3);
    cancel["hearing"]["decision"] = json!({"kind":"cancelled"});
    push(&mut poll, "kad", cancel);
    let result = run(dir, &poll);
    assert_eq!(result["received"].as_array().unwrap().len(), 2);
    let restored = run(dir, &poll);
    assert_eq!(restored["received"], json!([]));
    assert_eq!(restored["confirmed"].as_array().unwrap().len(), 3);
    for i in 0usize..2 {
        let original = &result["received"][i]["text"];
        assert_eq!(&restored["confirmed"][i + 1]["text"], original);
    }
}

#[test]
fn saved_receipts_are_private_and_cannot_be_requested_from_another_chat() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let first = run(dir, &example());
    for field in [
        "recipient",
        "confirmed_private_chat",
        "access",
        "subscribed",
        "channel_allowed",
    ] {
        let mut denied = action(&example(), "open", &first["link"]);
        denied["chat"][field] = if field == "recipient" {
            json!("other")
        } else {
            json!(false)
        };
        let result = run(dir, &denied);
        assert_eq!(result["calls"], json!([]));
        assert_eq!(result["received"], json!([]));
        assert!(result["card"].is_null() && result["confirmed"].is_null());
    }
    assert_eq!(run(dir, &example())["confirmed"], first["confirmed"]);
}

#[test]
fn conflicting_transfer_and_cancellation_in_one_reply_withhold_the_file() {
    for (mode, source, name) in [("monitor", "kad", "poll"), ("mail_only", "mail", "mail")] {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let mut input = example();
        input["mode"] = json!(mode);
        let link = &run(dir, &input)["link"];
        let mut next = action(&input, name, link);
        next["as_of"] = json!("2030-01-17T06:00:00Z");
        let mut moved = update("a41", 3);
        moved["hearing"]["decision"]["local"] = json!("2030-01-30T10:00:00");
        push(&mut next, source, moved);
        let mut conflict = update("a42", 3);
        conflict["hearing"]["decision"] = json!({"kind":"cancelled"});
        push(&mut next, source, conflict);
        let result = run(dir, &next);
        assert_eq!(only(&result)["files"], json!([]));
        assert!(only(&result)["text"].as_str().unwrap().contains("сверк"));
        assert_eq!(run(dir, &next)["received"], json!([]));

        next["as_of"] = json!("2030-01-18T06:00:00Z");
        push(&mut next, source, update("a43", 4));
        let restored = run(dir, &next);
        assert_eq!(only(&restored)["files"].as_array().unwrap().len(), 1);
    }
}

#[test]
fn cancellation_and_new_appointment_in_the_first_card_supersede_the_mail_file() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let mut input = example();
    input["mode"] = json!("mail_only");
    let link = &run(dir, &input)["link"];
    only(&run(dir, &action(&input, "mail", link)));
    let mut cancel = update("a41", 3);
    cancel["hearing"]["decision"] = json!({"kind":"cancelled"});
    push(&mut input, "kad", cancel);
    push(&mut input, "kad", update("a42", 4));
    let result = run(dir, &action(&input, "monitor", link));
    let file = only(&result)["files"][0].as_str().unwrap();
    assert!(file.contains("SEQUENCE:4"));
}

fn sweep(input: &Value, time: &str) -> Value {
    json!({
        "action": "schedule", "as_of": time, "chat": input["chat"], "cards": input["cards"]
    })
}

fn postpone(input: &mut Value) {
    let mut event = input["cards"][0]["mail"]["events"][0].clone();
    event["id"] = json!("a41");
    event["date"] = json!("2030-01-15");
    event["hearing"]["order"] = json!(3);
    event["hearing"]["decision"]["local"] = json!("2030-01-30T11:00:00");
    for source in ["kad", "mail"] {
        input["cards"][0][source]["events"]
            .as_array_mut()
            .unwrap()
            .push(event.clone());
    }
}

#[test]
fn catch_up_once_after_shutdown_and_keep_the_next_round() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let mut input = example();
    input["as_of"] = json!("2030-01-15T06:30:00+03:00");
    let first = run(dir, &input);
    let link = &first["link"];
    postpone(&mut input);
    let mut tick = sweep(&input, "2030-01-15T16:00:00+03:00");
    let catch_up = run(dir, &tick);
    assert_eq!(catch_up["calls"], json!([link]));
    let message = only(&catch_up);
    let text = message["text"].as_str().unwrap();
    for detail in ["перенесено", "28.01.2030", "30.01.2030 11:00", "зал 7"] {
        assert!(text.contains(detail), "{text}");
    }
    assert_eq!(message["files"].as_array().unwrap().len(), 1);
    let file = message["files"][0].as_str().unwrap();
    assert!(file.contains("DTSTART:20300130T080000Z"));
    assert!(!file.contains("DTSTART:20300128"));
    let old = only(&first)["files"][0].as_str().unwrap();
    let uid = old.lines().find(|l| l.starts_with("UID:")).unwrap();
    assert!(file.contains(uid));
    let sequence = |ics: &str| {
        ics.lines()
            .find_map(|l| l.strip_prefix("SEQUENCE:"))
            .unwrap()
            .parse::<u32>()
            .unwrap()
    };
    assert!(sequence(file) > sequence(old));
    assert!(text.contains("Определение об отложении"));
    assert_eq!(catch_up["cases"][0]["deadlines"], first["deadlines"]);
    assert_eq!(run(dir, &tick)["calls"], json!([]));
    input["as_of"] = tick["as_of"].clone();
    let mail = run(dir, &action(&input, "mail", link));
    assert_eq!(mail["received"], json!([]));
    assert_eq!(mail["confirmed"].as_array().unwrap().len(), 2);
    tick["as_of"] = json!("2030-01-15T17:59:59+03:00");
    assert_eq!(run(dir, &tick)["calls"], json!([]));
    tick["as_of"] = json!("2030-01-15T18:00:00+03:00");
    let next = run(dir, &tick);
    assert_eq!(next["calls"], json!([link]));
    assert_eq!(next["received"], json!([]));
}

#[test]
fn rounds_follow_moscow_time_across_midnight_and_many_missed_days() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let input = example();
    let first = run(dir, &input);
    let link = &first["link"];
    for (time, due) in [
        ("2030-01-15T11:59:59+03:00", false),
        ("2030-01-15T12:00:00+03:00", true),
        ("2030-01-15T12:00:01+03:00", false),
        ("2030-01-15T18:00:00+03:00", true),
        ("2030-01-16T00:00:00+03:00", false),
        ("2030-01-16T03:29:59Z", false),
        ("2030-01-16T03:30:00Z", true),
        ("2030-01-16T06:30:01+03:00", false),
        ("2030-01-19T00:01:00+03:00", true),
        ("2030-01-19T06:29:59+03:00", false),
    ] {
        let tick = run(dir, &sweep(&input, time));
        let expected = if due { json!([link]) } else { json!([]) };
        assert_eq!(tick["calls"], expected, "{time}");
        assert_eq!(tick["received"], json!([]));
    }
}

fn second_case(input: &Value, key: &str) -> Value {
    let mut other = input.clone();
    other["cards"][0]["proceeding_id"] = json!(key);
    other
}

#[test]
fn failure_survives_reopen_and_only_outstanding_cases_are_read() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let input = example();
    let first = run(dir, &input);
    let other = second_case(&input, "second");
    let second = run(dir, &other);
    let mut view = second_case(&input, "view");
    view["mode"] = Value::Null;
    run(dir, &view);
    let mut mail = second_case(&input, "mail");
    mail["mode"] = json!("mail_only");
    let saved = run(dir, &mail);
    let mut tick = sweep(&input, "2030-01-15T12:00:00+03:00");
    tick["cards"] = json!([other["cards"][0], input["cards"][0]]);
    tick["cards"][1]["kad"]["error"] = json!("нет ответа");
    let result = run(dir, &tick);
    assert_eq!(result["calls"], json!([first["link"], second["link"]]));
    assert_eq!(result["cases"].as_array().unwrap().len(), 2);
    let failed = &result["cases"][0];
    assert_eq!(failed["kad_success"], first["kad_success"]);
    assert_eq!(failed["gap"]["from"], first["kad_success"]);
    assert_eq!(failed["gap"]["to"], "2030-01-15T09:00:00Z");
    assert!(failed["warning"].as_str().unwrap().contains("нет ответа"));
    assert!(result["cases"][1]["gap"].is_null());
    let retry = run(dir, &tick);
    assert_eq!(retry["calls"], json!([]));
    assert_eq!(retry["cases"][0], *failed);
    let letter = run(dir, &action(&mail, "mail", &saved["link"]));
    assert_eq!(letter["calls"], json!(["Почта"]));
    only(&letter);
    let next = run(dir, &sweep(&input, "2030-01-15T16:00:00+03:00"));
    assert_eq!(next["calls"], json!([first["link"]]));
    assert!(next["cases"][0]["gap"].is_null());
    assert!(next["cases"][0]["warning"].is_null());
}

#[test]
fn pause_is_global_mail_continues_and_recovery_does_not_repeat_the_file() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let mut input = example();
    let first = run(dir, &input);
    let other = second_case(&input, "second");
    let second = run(dir, &other);
    postpone(&mut input);
    let mut tick = sweep(&input, "2030-01-15T09:00:00Z");
    tick["cards"][0]["kad"] = json!({"confirmation_required": true});
    let pause = run(dir, &tick);
    assert_eq!(pause["calls"], json!([first["link"]]));
    assert_eq!(pause["paused_since"], tick["as_of"]);
    let alert = only(&pause);
    assert!(alert["text"].as_str().unwrap().contains("подтверждение"));
    assert_eq!(alert["files"], json!([]));
    tick["as_of"] = json!("2030-01-15T15:00:00Z");
    let again = run(dir, &tick);
    assert_eq!(again["calls"], json!([]));
    assert_eq!(again["received"], json!([]));
    assert!(again["cases"][1]["gap"].is_object());
    assert_eq!(again["alerts"].as_array().unwrap().len(), 1);
    input["as_of"] = tick["as_of"].clone();
    for name in ["poll", "monitor", "open"] {
        let denied = run(dir, &action(&input, name, &first["link"]));
        assert_eq!(denied["calls"], json!([]));
        assert_eq!(denied["received"], json!([]));
    }
    let letter = run(dir, &action(&input, "mail", &first["link"]));
    assert_eq!(only(&letter)["files"].as_array().unwrap().len(), 1);
    let mut resume = sweep(&input, "2030-01-15T15:01:00Z");
    resume["restore"] = pause["paused_since"].clone();
    resume["cards"] = json!([input["cards"][0], other["cards"][0]]);
    let mut denied = resume.clone();
    denied["chat"]["access"] = json!(false);
    assert_eq!(run(dir, &denied)["calls"], json!([]));
    assert_eq!(run(dir, &tick)["paused_since"], pause["paused_since"]);
    let done = run(dir, &resume);
    assert!(done["paused_since"].is_null());
    assert_eq!(done["calls"], json!([first["link"], second["link"]]));
    assert_eq!(done["received"], json!([]));
    assert_eq!(run(dir, &resume)["calls"], json!([]));
    tick["as_of"] = json!("2030-01-16T03:30:00Z");
    let next = run(dir, &tick);
    only(&next);
    assert_eq!(next["alerts"].as_array().unwrap().len(), 2);
    assert_eq!(run(dir, &resume)["paused_since"], tick["as_of"]);
}

#[test]
fn late_sweep_can_fill_a_gap_before_a_later_failure() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let mut input = example();
    run(dir, &input);
    let mut failure = sweep(&input, "2030-01-15T15:00:00Z");
    failure["cards"][0]["kad"]["complete"] = json!(false);
    run(dir, &failure);
    postpone(&mut input);
    let earlier = sweep(&input, "2030-01-15T13:00:00Z");
    let late = run(dir, &earlier);
    only(&late);
    assert_eq!(late["cases"][0]["kad_success"], earlier["as_of"]);
    assert!(late["cases"][0]["warning"].is_string());
    assert_eq!(late["cases"][0]["gap"]["from"], earlier["as_of"]);
    assert_eq!(late["cases"][0]["gap"]["to"], failure["as_of"]);
    let next = run(dir, &failure);
    assert_eq!(next["cases"][0]["gap"]["from"], earlier["as_of"]);
    assert_eq!(run(dir, &earlier)["calls"], json!([]));
}

#[test]
fn challenge_on_monitor_keeps_the_choice_and_stale_challenges_cannot_pause_again() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let mut input = example();
    input["mode"] = json!("mail_only");
    let link = &run(dir, &input)["link"];
    let mut start = action(&input, "monitor", link);
    start["as_of"] = json!("2030-01-15T09:00:00Z");
    start["cards"][0]["kad"] = json!({"confirmation_required": true});
    let pause = run(dir, &start);
    only(&pause);
    let mut resume = sweep(&input, "2030-01-15T13:00:00Z");
    resume["restore"] = pause["paused_since"].clone();
    let result = run(dir, &resume);
    assert_eq!(result["calls"], json!([link]));
    assert!(only(&result)["text"].as_str().unwrap().contains("сводка"));
    start["action"] = json!("poll");
    for at in ["2030-01-15T09:00:00Z", "2030-01-15T10:00:00Z"] {
        start["as_of"] = json!(at);
        assert_eq!(run(dir, &start)["received"], json!([]));
    }
    assert!(run(dir, &resume)["paused_since"].is_null());
}

#[test]
fn subscription_does_not_control_the_schedule() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let mut input = example();
    let link = &run(dir, &input)["link"];
    postpone(&mut input);
    let mut tick = sweep(&input, "2030-01-15T09:00:00Z");
    tick["chat"]["subscribed"] = json!(false);
    let checked = run(dir, &tick);
    assert_eq!(checked["calls"], json!([link]));
    assert_eq!(checked["received"], json!([]));
    tick["chat"]["subscribed"] = json!(true);
    let result = run(dir, &tick);
    assert_eq!(result["calls"], json!([]));
    assert_eq!(result["cases"][0]["kad_count"], 41);
    assert_eq!(result["cases"][0]["confirmed"].as_array().unwrap().len(), 1);
}

#[test]
fn partial_challenge_stops_every_card_but_not_another_cases_mail() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let input = example();
    let first = run(dir, &input);
    let other = second_case(&input, "second");
    let second = run(dir, &other);
    let mut tick = sweep(&input, "2030-01-15T09:00:00Z");
    tick["cards"][0]["kad"] = json!({"confirmation_required": true});
    tick["cards"][0].as_object_mut().unwrap().remove("title");
    tick["cards"]
        .as_array_mut()
        .unwrap()
        .push(other["cards"][0].clone());
    let pause = run(dir, &tick);
    assert_eq!(pause["calls"], json!([first["link"]]));
    only(&pause);
    let letter = run(dir, &action(&tick, "mail", &second["link"]));
    assert_eq!(letter["mail_count"], 1);
}

#[test]
fn old_payload_without_first_attempt_keeps_its_receipt_and_mode() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let input = example();
    let first = run(dir, &input);
    let link = first["link"].as_str().unwrap();
    {
        let path = dir.join("cases.db");
        let mut db = legalflow_storage::Store::open(&path).unwrap();
        let tx = db.case_session().unwrap();
        let mut old: Value = serde_json::from_str(&tx.load(link).unwrap().unwrap()).unwrap();
        for source in ["kad", "mail"] {
            old[source].as_object_mut().unwrap().remove("first_attempt");
        }
        tx.save(link, &old.to_string()).unwrap();
    }
    let result = run(dir, &sweep(&input, "2030-01-15T10:00:00Z"));
    assert_eq!(result["calls"], json!([link]));
    assert_eq!(result["cases"][0]["confirmed"], first["confirmed"]);
    assert_eq!(result["cases"][0]["mode"], "monitor");
    assert_eq!(result["received"], json!([]));
}

#[test]
fn owner_without_case_notifications_still_receives_service_alert_and_processes_mail() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let mut input = example();
    let first = run(dir, &input);
    postpone(&mut input);
    input["chat"]["subscribed"] = json!(false);
    let mut tick = sweep(&input, "2030-01-15T09:00:00Z");
    tick["cards"][0]["kad"] = json!({"confirmation_required":true});
    let paused = run(dir, &tick);
    assert_eq!(only(&paused)["files"], json!([]));
    let mut mail = action(&input, "mail", &first["link"]);
    mail["as_of"] = json!("2030-01-15T10:00:00Z");
    let result = run(dir, &mail);
    assert_eq!(result["calls"], json!(["Почта"]));
    assert_eq!(result["mail_success"], mail["as_of"]);
    assert_eq!(result["mail_count"], 2);
    assert_eq!(result["received"], json!([]));
    assert_eq!(result["confirmed"], first["confirmed"]);
    let mut resume = sweep(&input, "2030-01-15T11:00:00Z");
    resume["restore"] = paused["paused_since"].clone();
    resume["chat"]["subscribed"] = json!(true);
    let done = run(dir, &resume);
    assert_eq!(done["received"], json!([]));
    assert_eq!(done["cases"][0]["confirmed"], first["confirmed"]);
}

#[test]
fn explicit_choice_on_a_saved_preview_survives_a_challenge() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let mut input = example();
    input["mode"] = Value::Null;
    let first = run(dir, &input);
    let other = second_case(&input, "second");
    run(dir, &other);
    input["query"] = first["link"].clone();
    input["mode"] = json!("monitor");
    input["as_of"] = json!("2030-01-15T09:00:00Z");
    let mut challenge = input.clone();
    challenge["cards"][0]["kad"] = json!({"confirmation_required":true});
    let paused = run(dir, &challenge);
    only(&paused);
    let mut resume = sweep(&input, "2030-01-15T10:00:00Z");
    resume["restore"] = paused["paused_since"].clone();
    let result = run(dir, &resume);
    assert_eq!(result["calls"], json!([first["link"]]));
    assert!(only(&result)["text"].as_str().unwrap().contains("сводка"));
    assert_eq!(run(dir, &resume)["calls"], json!([]));
}

#[test]
fn unsuccessful_access_check_keeps_the_original_pause() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let input = example();
    run(root, &input);
    let mut tick = sweep(&input, "2030-01-15T09:00:00Z");
    tick["cards"][0]["kad"] = json!({"confirmation_required":true});
    let paused = run(root, &tick);
    tick["restore"] = paused["paused_since"].clone();
    tick["as_of"] = json!("2030-01-15T09:01:00Z");
    let denied = run(root, &tick);
    assert_eq!(denied["paused_since"], paused["paused_since"]);
    assert_eq!(denied["received"], json!([]));
    assert_eq!(denied["alerts"].as_array().unwrap().len(), 1);
    tick["as_of"] = json!("2030-01-15T09:02:00Z");
    tick["cards"] = input["cards"].clone();
    tick["cards"][0]["kad"]["complete"] = json!(false);
    let incomplete = run(root, &tick);
    assert_eq!(incomplete["paused_since"], paused["paused_since"]);
    assert_eq!(incomplete["cases"][0]["kad_success"], input["as_of"]);
}

#[test]
fn initial_alert_keeps_the_count_but_the_case_shows_the_current_round() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let input = example();
    run(root, &input);
    let second = second_case(&input, "second");
    run(root, &second);
    let mut noon = sweep(&input, "2030-01-15T09:00:00Z");
    noon["cards"] = json!([input["cards"][0], second["cards"][0]]);
    noon["cards"][1]["kad"] = json!({"confirmation_required": true});
    let pause = run(root, &noon);
    assert_eq!(pause["recovery"]["remaining"], 1);
    assert!(only(&pause)["text"].as_str().unwrap().contains("дел - 1"));
    let later = run(root, &sweep(&input, "2030-01-15T15:00:00Z"));
    assert_eq!(later["recovery"]["remaining"], 2);
    assert_eq!(later["alerts"], pause["alerts"]);
    assert_eq!(later["received"], json!([]));
    for case in later["cases"].as_array().unwrap() {
        assert!(case["pause"].as_str().unwrap().contains("дел - 2"));
    }
}

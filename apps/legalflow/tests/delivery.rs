use serde_json::{Value, json};
use std::path::Path;
use std::process::Command;

fn example(name: &str) -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples")
        .join(format!("{name}.json"));
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

fn run(dir: &Path, command: &str, data: &Value) -> String {
    let path = dir.join("input.json");
    std::fs::write(&path, data.to_string()).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_legalflow"))
        .arg(command)
        .arg(path)
        .arg("--db")
        .arg(dir.join("test.db"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{command} - {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

fn deliver(dir: &Path, input: &Value, reply: &str) -> Value {
    let mut input = input.clone();
    input["reply"] = json!(reply);
    serde_json::from_str(&run(dir, "deliver", &input)).unwrap()
}

fn only(report: &Value) -> &Value {
    let received = report["received"].as_array().unwrap();
    assert_eq!(received.len(), 1);
    assert_eq!(received[0]["recipient"], "owner");
    &received[0]
}

fn initial(dir: &Path) -> Value {
    run(dir, "replay", &example("initial"));
    let input = example("telegram");
    let report = deliver(dir, &input, "accepted");
    let file = only(&report)["ics"].as_str().unwrap();
    assert!(file.contains("DTSTART:20300125T070000Z"));
    assert!(file.contains("SEQUENCE:1"));
    assert!(file.contains("UID:romashka7.first.demo.recovery@legalflow.invalid"));
    assert_eq!(report["attempts"][0]["result"], "Принято");
    assert_eq!(report["waiting"], 0);
    input
}

#[test]
fn cancellation_replaces_rejected_move_and_late_mail_does_not_resend() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let input = initial(dir);
    let mut other = example("outage");
    other["hearing"]["proceeding_id"] = json!("other");
    run(dir, "replay", &other);
    run(dir, "replay", &example("outage"));
    let failed = deliver(dir, &input, "rejected");
    assert_eq!(failed["received"], json!([]));
    assert_eq!(failed["waiting"], 1);
    assert_eq!(failed["attempts"][1]["result"], "Временный отказ");

    run(dir, "replay", &example("cancel-move"));
    let report = deliver(dir, &input, "accepted");
    let message = only(&report);
    assert!(message["ics"].is_null());
    let text = message["text"].as_str().unwrap();
    assert!(text.contains("Отменено заседание"));
    assert!(text.contains("28.01.2030 11:00"));
    assert!(text.contains("25.01.2030 10:00"));
    assert!(text.contains("календар"));
    assert!(text.contains("Д-007") && text.contains("Ромашка"));
    assert!(!text.contains("перенесено"));
    assert_eq!(report["waiting"], 0);

    let restored = run(dir, "replay", &example("recovered"));
    assert!(restored.contains("Акт a2") && restored.contains("Акт a3"));
    assert!(restored.contains("заседание отменено"));
    let again = deliver(dir, &input, "accepted");
    assert_eq!(again["received"], json!([]));
    assert_eq!(again["attempts"], report["attempts"]);

    let mut second = input;
    second["hearing"] = other["hearing"].take();
    let report = deliver(dir, &second, "accepted");
    let file = only(&report)["ics"].as_str().unwrap();
    assert!(file.contains("UID:romashka7.other.demo.recovery@legalflow.invalid"));
}

#[test]
fn late_move_before_delivery_identifies_the_cancelled_date_in_legal_order() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let input = initial(dir);
    run(dir, "replay", &example("cancel-move"));
    let plan = run(dir, "replay", &example("recovered"));
    assert!(plan.contains("заседание отменено"));
    let report = deliver(dir, &input, "accepted");
    let message = only(&report);
    let text = message["text"].as_str().unwrap();
    let cancelled = "Отменено заседание 28.01.2030 11:00";
    assert!(text.contains(cancelled), "{text}");
    assert!(text.contains("25.01.2030 10:00"), "{text}");
    assert!(message["ics"].is_null());
    run(dir, "replay", &example("outage"));
    assert_eq!(deliver(dir, &input, "accepted")["received"], json!([]));
}

#[test]
fn retry_uses_current_time_room_and_calendar_without_pdf() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let input = initial(dir);
    let mut moved = example("outage");
    moved["checks"][2]["reports"][1]["decision"]["room"] = json!("зал 7");
    run(dir, "replay", &moved);
    assert_eq!(deliver(dir, &input, "rejected")["waiting"], 1);
    let report = deliver(dir, &input, "accepted");
    let message = only(&report);
    let text = message["text"].as_str().unwrap();
    for detail in [
        "перенесено",
        "25.01.2030 10:00",
        "28.01.2030 11:00",
        "UTC+03:00",
        "зал 7",
        "По данным КАД",
        "Определение",
        "истец",
        "ответчик",
        "договор № 17",
    ] {
        assert!(text.contains(detail), "{detail} - {text}");
    }
    let file = message["ics"].as_str().unwrap();
    assert!(file.contains("UID:romashka7.first.demo.recovery@legalflow.invalid"));
    assert!(file.contains("SEQUENCE:2"));
    assert!(file.contains("DTSTART:20300128T080000Z"));
    assert!(!file.contains("20300125"));
    assert_eq!(deliver(dir, &input, "accepted")["received"], json!([]));
}

#[test]
fn lost_reply_or_interruption_blocks_a_copy_but_not_a_later_cancellation() {
    for reply in ["lost", "interrupted"] {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        run(dir, "replay", &example("outage"));
        let input = example("telegram");
        only(&deliver(dir, &input, reply));
        let again = deliver(dir, &input, "accepted");
        assert_eq!(again["received"], json!([]));
        assert_eq!(again["waiting"], 0);
        assert_eq!(again["attempts"][0]["result"], "Результат неизвестен");
        run(dir, "replay", &example("cancel-move"));
        let report = deliver(dir, &input, "accepted");
        assert!(only(&report)["ics"].is_null());
        assert_eq!(report["attempts"].as_array().unwrap().len(), 2);
    }
}

#[test]
fn unknown_move_does_not_hide_the_last_confirmed_calendar_date() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let input = initial(dir);
    run(dir, "replay", &example("outage"));
    deliver(dir, &input, "interrupted");
    run(dir, "replay", &example("cancel-move"));
    let report = deliver(dir, &input, "accepted");
    let message = only(&report);
    assert!(message["ics"].is_null());
    let text = message["text"].as_str().unwrap();
    assert!(text.contains("28.01.2030 11:00"), "{text}");
    assert!(text.contains("25.01.2030 10:00"), "{text}");
}

#[test]
fn earlier_time_already_passed_still_warns_about_the_previous_file() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let mut input = initial(dir);
    let mut change = example("initial");
    let mut act = change["checks"][0]["reports"][0].take();
    act["source"] = json!("act_text");
    act["record_id"] = json!("text1");
    act["decision"]["local"] = json!("2030-01-25T09:00:00");
    change["checks"] = json!([]);
    change["reports"] = json!([act]);
    run(dir, "replay", &change);
    input["as_of"] = json!("2030-01-25T06:30:00Z");
    let report = deliver(dir, &input, "accepted");
    let message = only(&report);
    assert!(message["ics"].is_null());
    let text = message["text"].as_str().unwrap();
    assert!(text.contains("09:00") && text.contains("10:00"));
    assert!(text.contains("календар"));
    assert_eq!(deliver(dir, &input, "accepted")["received"], json!([]));
}

#[test]
fn current_permission_required_even_after_a_temporary_failure() {
    for field in [
        "recipient",
        "confirmed_private_chat",
        "access",
        "subscribed",
        "channel_allowed",
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let mut input = example("telegram");
        run(dir, "replay", &example("outage"));
        deliver(dir, &input, "rejected");
        input[field] = if field == "recipient" {
            json!("another")
        } else {
            json!(false)
        };
        let report = deliver(dir, &input, "accepted");
        let denied = json!({"status": "Нет разрешения на отправку", "received": []});
        assert_eq!(report, denied);
    }
}

#[test]
fn disputed_date_stops_the_file_and_manual_choice_restores_it() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let mut data = example("review");
    let choice = data["reports"].as_array_mut().unwrap().pop().unwrap();
    let mut input = example("telegram");
    input["hearing"] = data["hearing"].clone();
    run(dir, "replay", &data);
    let report = deliver(dir, &input, "accepted");
    assert!(only(&report)["ics"].is_null());
    assert!(only(&report)["text"].as_str().unwrap().contains("сверка"));
    data["reports"].as_array_mut().unwrap().push(choice);
    run(dir, "replay", &data);
    let report = deliver(dir, &input, "accepted");
    let file = only(&report)["ics"].as_str().unwrap();
    assert!(file.contains("DTSTART:20300128T080000Z"));
    assert!(file.contains("SEQUENCE:3"));
}

#[test]
fn automatic_resolution_explains_both_times_and_expired_dates_have_no_invitation() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let data = example("automatic");
    let mut input = example("telegram");
    input["hearing"] = data["hearing"].clone();
    run(dir, "replay", &data);
    let report = deliver(dir, &input, "accepted");
    let message = only(&report);
    let text = message["text"].as_str().unwrap();
    assert!(text.contains("25.01.2030 10:00"), "{text}");
    assert!(text.contains("перенесено"), "{text}");
    assert!(text.contains("28.01.2030 10:00"));
    assert!(text.contains("28.01.2030 11:00"));
    assert!(text.contains("по тексту определения"));
    let file = message["ics"].as_str().unwrap();
    assert!(file.contains("20300128T080000Z"));

    let mut expired = example("telegram");
    expired["as_of"] = json!("2030-01-28T08:00:00Z");
    run(dir, "replay", &example("outage"));
    let report = deliver(dir, &expired, "accepted");
    assert_eq!(report["received"], json!([]));
    assert_eq!(report["waiting"], 0);
}

#[test]
fn manual_time_keeps_both_dates_of_an_unsent_move() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let data = example("review");
    let mut input = example("telegram");
    input["hearing"] = data["hearing"].clone();
    run(dir, "replay", &data);
    let report = deliver(dir, &input, "accepted");
    let text = only(&report)["text"].as_str().unwrap();
    assert!(text.contains("25.01.2030 10:00"), "{text}");
    assert!(text.contains("28.01.2030 11:00"), "{text}");
    assert!(text.contains("перенесено") && text.contains("юристом"));
    assert!(text.contains("Источники расходятся"), "{text}");
    assert!(!text.contains("Заседание перенесено"), "{text}");
}

#[test]
fn file_retry_keeps_accepted_text_and_uses_the_new_room() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let input = example("telegram");
    run(dir, "replay", &example("outage"));
    let partial = deliver(dir, &input, "file_rejected");
    assert!(only(&partial)["ics"].is_null());
    assert_eq!(partial["attempts"][0]["text"], "Принято");
    assert_eq!(partial["attempts"][0]["file"], "Временный отказ");
    assert_eq!(partial["file_waiting"], true);
    let remaining = || {
        let output = Command::new(env!("CARGO_BIN_EXE_legalflow"))
            .args(["service-info", "--db"])
            .arg(dir.join("test.db"))
            .output()
            .unwrap();
        assert!(output.status.success());
        let info: Value = serde_json::from_slice(&output.stdout).unwrap();
        info["автоматическая_доставка"]["файлы_заседаний"].clone()
    };
    assert_eq!(remaining(), 1);
    let mut mail = example("recovered");
    mail["checks"][0]["reports"][0]["decision"]["room"] = json!("зал 17");
    run(dir, "replay", &mail);
    let retry = deliver(dir, &input, "accepted");
    assert_eq!(only(&retry)["text"], "");
    assert_eq!(retry["file_waiting"], false);
    assert!(only(&retry)["ics"].as_str().unwrap().contains("зал 17"));
    assert_eq!(remaining(), 0);
    assert_eq!(retry["attempts"].as_array().unwrap().len(), 1);
    let calls = retry["attempts"][0]["files"].as_array().unwrap();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0]["result"], "Временный отказ");
    assert_eq!(calls[1]["result"], "Принято");
    assert_eq!(deliver(dir, &input, "accepted")["received"], json!([]));
}

#[test]
fn unknown_text_stays_visible_without_a_spurious_file_or_automatic_copy() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let input = example("telegram");
    run(dir, "replay", &example("outage"));
    let first = deliver(dir, &input, "text_lost");
    assert!(only(&first)["ics"].is_null());
    let next = deliver(dir, &input, "accepted");
    assert_eq!(next["received"], json!([]));
    let entry = &next["attempts"][0];
    assert_eq!(entry["text"], "Результат неизвестен");
    assert!(entry["file"].is_null());
    assert!(entry["check"].as_str().unwrap().contains("сообщение"));
}

#[test]
fn invalid_service_response_is_not_printed_or_saved() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let input = example("telegram");
    run(dir, "replay", &example("outage"));
    let marker = "synthetic-private-response";
    let samples = [("deliver", input.clone()), ("case", example("case"))];
    for (command, mut data) in samples {
        data["reply"] = json!(marker);
        let path = dir.join("response.json");
        std::fs::write(&path, data.to_string()).unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_legalflow"))
            .arg(command)
            .arg(&path)
            .arg("--db")
            .arg(dir.join("test.db"))
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        assert!(!String::from_utf8_lossy(&output.stderr).contains(marker));
    }
    let bytes = std::fs::read(dir.join("test.db")).unwrap();
    assert!(!String::from_utf8_lossy(&bytes).contains(marker));
    assert!(only(&deliver(dir, &input, "accepted"))["ics"].is_string());
}

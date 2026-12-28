use super::{file, only, request, schedule};
use serde_json::{Value, json};
use std::fs;
use std::path::Path;
use std::process::Command;

const PUBLIC: &str = "https://kad.arbitr.ru/Card/00000000-0000-4000-8000-000000000015";
const SELLER: &str = "00000000-0000-4000-8000-000000000019";

fn read(dir: &Path, input: &Value, mode: &str) -> Value {
    let fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../integrations/kad/tests/driver.cjs");
    let package = serde_json::to_string(&fixture).unwrap();
    let driver = dir.join(format!("driver-{mode}.cjs"));
    let script = format!("module.exports = require({package})('{mode}', __dirname);");
    if !driver.exists() {
        fs::write(&driver, script).unwrap();
    }
    let path = dir.join("input.json");
    fs::write(&path, input.to_string()).unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_legalflow"));
    command.env_remove("LEGALFLOW_KAD_ZONES");
    if mode == "window" {
        command.env("LEGALFLOW_KAD_WINDOW", "1");
    }
    if mode == "configured" {
        command.env("LEGALFLOW_KAD_ZONES", r#"{"demo":"Europe/Moscow"}"#);
    }
    command
        .arg("case")
        .arg(path)
        .arg("--db")
        .arg(dir.join("db"));
    command.arg("--kad-live");
    let query = input["query"].as_str().unwrap_or_default();
    let bind = mode == "pdf" || (mode == "rounds" && query.contains("103.kad-"));
    if bind && input["action"] == "open" {
        fs::create_dir_all(dir.join("Дело")).unwrap();
        command.arg("--case-dir").arg(dir.join("Дело"));
    }
    command.env("LEGALFLOW_KAD_HOME", dir.join("session"));
    let output = command
        .env("LEGALFLOW_PLAYWRIGHT", driver)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
#[ignore = "Отдельный шаг GitHub Actions с Chromium"]
fn pdf_limit_pauses_all_kad_checks_and_alerts_once() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let mut open = request();
    open["query"] = json!(format!(
        "{PUBLIC}.kad-00000000-0000-4000-8000-000000000016.demo"
    ));
    open["client"] = json!(SELLER);
    open["mode"] = json!("monitor");
    let result = read(dir, &open, "pdf");
    assert_eq!(result["documents"][0]["original_name"], "order.pdf");
    assert_eq!(result["documents"][0]["folder"], "01 Первая инстанция");
    assert_eq!(result["document_gaps"].as_object().unwrap().len(), 1);
    assert!(file(&result).contains("DTSTART:20300128T080000Z"));
    open["action"] = json!("documents");
    let retry = read(dir, &open, "pdf");
    let noon = read(dir, &schedule("2030-01-15T09:00:00Z"), "first");
    assert!(noon["paused_since"].is_string());
    assert_eq!(noon["calls"], json!([]));
    assert_eq!(noon["alerts"].as_array().unwrap().len(), 1);
    let alerts = |view: &Value| view["received"].as_array().unwrap().len();
    assert_eq!(alerts(&retry) + alerts(&noon), 1);
    assert_eq!(alerts(&read(dir, &open, "pdf")), 0);
    assert_eq!(noon["recovery"]["reason"], "КАД ограничил частоту запросов");
    assert_eq!(noon["recovery"]["stage"], "PDF");
    let mut check = schedule("2030-01-15T09:03:00Z");
    check["restore"] = noon["paused_since"].clone();
    fs::write(dir.join("step"), "pdf-fail").unwrap();
    let denied = read(dir, &check, "pdf");
    assert_eq!(denied["calls"], json!(["PDF"]));
    assert_eq!(denied["received"], json!([]));
    assert_eq!(denied["paused_since"], noon["paused_since"]);
    assert_eq!(denied["recovery"]["reason"], "КАД запросил подтверждение");
    fs::write(dir.join("original.pdf"), crate::sample::pdf("32")).unwrap();
    fs::write(dir.join("step"), "pdf-ok").unwrap();
    check["as_of"] = json!("2030-01-15T09:05:00Z");
    let done = read(dir, &check, "pdf");
    assert_eq!(done["calls"], json!(["PDF", open["query"]]));
    assert!(done["paused_since"].is_null());
    assert!(done["cases"][0]["documents"][0]["path"].is_string());
    assert!(!dir.join("unsafe").exists());
    assert_eq!(read(dir, &open, "pdf")["calls"], json!([]));
}

#[test]
#[ignore = "Отдельный шаг GitHub Actions с Chromium"]
fn window_waits_for_the_number_and_preserves_history_on_script_failure() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let first = read(root, &selected(), "window");
    assert_eq!(first["kad_count"], 3);
    let gap = read(root, &schedule("2030-01-15T09:00:00Z"), "blank");
    let case = &gap["cases"][0];
    assert!(gap["paused_since"].is_null());
    assert_eq!(case["kad_success"], first["kad_success"]);
    assert_eq!(case["kad_history"], first["kad_history"]);
    assert!(case["gap"].is_object());
    assert!(case["warning"].to_string().contains("сценария"));
    let missing = read(root, &schedule("2030-01-15T09:05:00Z"), "empty");
    let case = &missing["cases"][0];
    assert!(missing["paused_since"].is_null());
    assert_eq!(case["kad_success"], first["kad_success"]);
    assert_eq!(case["kad_history"], first["kad_history"]);
    assert!(
        case["warning"]
            .to_string()
            .contains("не появилась карточка")
    );
}

#[test]
#[ignore = "Отдельный шаг GitHub Actions с Chromium"]
fn expands_the_selected_live_card_and_recovers_after_wrong_page() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let mut open = request();
    open["query"] = json!("А00-001/2030");
    let found = read(dir, &open, "first");
    assert_eq!(
        found["choices"].as_array().map(Vec::len),
        Some(2),
        "{found}"
    );
    let first = &found["choices"][0];
    assert_ne!(first["link"], found["choices"][1]["link"]);
    assert_ne!(first["title"], found["choices"][1]["title"]);
    assert_eq!(first["parties"][0]["name"], "ООО «Ромашка»");
    open["query"] = first["link"].clone();
    open["client"] = json!(SELLER);
    open["mode"] = json!("monitor");
    let initial = read(dir, &open, "first");
    assert_eq!(initial["kad_count"], 3, "{initial}");
    assert!(file(&initial).contains("DTSTART:20300128T080000Z"));
    let noon = schedule("2030-01-15T09:00:00Z");
    let failed = read(dir, &noon, "wrong");
    let case = &failed["cases"][0];
    assert!(case["warning"].is_string());
    assert_eq!(case["kad_history"], initial["kad_history"]);
    assert_eq!(failed["received"], json!([]));
    let retry = schedule("2030-01-15T09:05:00Z");
    let moved = read(dir, &retry, "moved");
    assert_eq!(moved["cases"][0]["kad_count"], 4, "{moved}");
    assert!(file(&moved).contains("DTSTART:20300130T080000Z"));
    let text = only(&moved)["text"].as_str().unwrap();
    assert!(text.contains(PUBLIC) && text.contains("28.01.2030") && text.contains("30.01.2030"));
    let repeat = read(dir, &schedule("2030-01-15T15:00:00Z"), "moved");
    assert_eq!(repeat["received"], json!([]));
    let pause = read(dir, &schedule("2030-01-16T03:30:00Z"), "challenge");
    assert!(pause["paused_since"].is_string(), "{pause}");
    assert_eq!(only(&pause)["files"], json!([]));
    assert_eq!(read(dir, &open, "first")["calls"], json!([]));
}

#[test]
#[ignore = "Отдельный шаг GitHub Actions с Chromium"]
fn rejects_foreign_links_and_mismatched_live_cards() {
    let tmp = tempfile::tempdir().unwrap();
    let mut open = request();
    for invalid in [
        "https://kad.arbitr.ru.example.org/Card?number=A00-001/2030",
        "https://kad.arbitr.ru/Card?number=A00-001/2030&query=x",
        "https://kad.arbitr.ru/Card/romashka11.first.demo",
        "Д-011/2030",
    ] {
        open["query"] = json!(invalid);
        let response = read(tmp.path(), &open, "first");
        assert_eq!(response["calls"], json!([]), "{invalid}");
    }
    open["query"] = json!(PUBLIC);
    let mismatch = read(tmp.path(), &open, "mismatch");
    assert!(mismatch["warning"].is_string());
    assert!(mismatch["choices"].is_null());
    assert_eq!(mismatch["received"], json!([]));
}

fn selected() -> Value {
    let mut open = request();
    open["query"] = json!(format!(
        "{PUBLIC}.kad-00000000-0000-4000-8000-000000000016.demo"
    ));
    open["client"] = json!(SELLER);
    open["mode"] = json!("monitor");
    open
}

#[test]
#[ignore = "Отдельный шаг GitHub Actions с Chromium"]
fn different_dates_without_a_transfer_require_review() {
    let tmp = tempfile::tempdir().unwrap();
    let answer = read(tmp.path(), &selected(), "overlap");
    let message = only(&answer);
    assert_eq!(message["files"], json!([]), "{answer}");
    let text = message["text"].as_str().unwrap();
    assert!(text.contains("28.01.2030") && text.contains("30.01.2030"));
    assert!(text.contains("сверки"));
}

#[test]
#[ignore = "Отдельный шаг GitHub Actions с Chromium"]
fn unknown_court_time_zone_requires_review_even_if_publication_is_moscow_time() {
    let tmp = tempfile::tempdir().unwrap();
    let answer = read(tmp.path(), &selected(), "nozone");
    let message = only(&answer);
    assert_eq!(message["files"], json!([]), "{answer}");
    let text = message["text"].as_str().unwrap();
    assert!(text.contains("часовой пояс") && text.contains("28.01.2030"));
    let retry = read(tmp.path(), &schedule("2030-01-15T09:00:00Z"), "configured");
    assert!(retry["cases"][0]["warning"].is_null(), "{retry}");
    assert_eq!(retry["cases"][0]["kad_success"], "2030-01-15T09:00:00Z");
    let fresh = tempfile::tempdir().unwrap();
    let answer = read(fresh.path(), &selected(), "configured");
    assert!(file(&answer).contains("20300128T080000Z"));
}

#[test]
#[ignore = "Отдельный шаг GitHub Actions с Chromium"]
fn rate_limit_during_loading_pauses_following_requests() {
    let tmp = tempfile::tempdir().unwrap();
    let answer = read(tmp.path(), &selected(), "limit");
    assert!(answer["paused_since"].is_string(), "{answer}");
    assert_eq!(only(&answer)["files"], json!([]));
    assert_eq!(read(tmp.path(), &selected(), "first")["calls"], json!([]));
}

#[test]
#[ignore = "Отдельный шаг GitHub Actions с Chromium"]
fn confirmed_profile_survives_a_failed_first_read() {
    let tmp = tempfile::tempdir().unwrap();
    let first = read(tmp.path(), &selected(), "wrong");
    assert_eq!(first["mode"], "monitor", "{first}");
    assert_eq!(first["kad_count"], 0);
    let retry = read(tmp.path(), &schedule("2030-01-15T09:00:00Z"), "first");
    assert!(file(&retry).contains("20300128T080000Z"));
}

#[test]
#[ignore = "Отдельный шаг GitHub Actions с Chromium"]
fn two_selections_send_the_transfer_only_once() {
    let tmp = tempfile::tempdir().unwrap();
    let mut other = selected();
    other["query"] = json!(other["query"].as_str().unwrap().replace("16.", "17."));
    assert_eq!(read(tmp.path(), &other, "first")["kad_count"], 3);
    assert_eq!(read(tmp.path(), &selected(), "first")["kad_count"], 3);
    let noon = read(tmp.path(), &schedule("2030-01-15T09:00:00Z"), "moved");
    assert_eq!(noon["cases"][1]["kad_count"], 4);
    assert!(file(&noon).contains("20300130T080000Z"));
}

#[test]
#[ignore = "Отдельный шаг GitHub Actions с Chromium"]
fn late_earlier_order_does_not_break_the_import() {
    let tmp = tempfile::tempdir().unwrap();
    let first = read(tmp.path(), &selected(), "later");
    assert!(file(&first).contains("20300130T080000Z"));
    let noon = read(tmp.path(), &schedule("2030-01-15T09:00:00Z"), "overlap");
    assert_eq!(noon["cases"][0]["kad_count"], 4, "{noon}");
    let msg = only(&noon);
    assert_eq!(msg["files"], json!([]));
    let text = msg["text"].as_str().unwrap();
    assert!(text.contains("28.01.2030") && text.contains("30.01.2030"));
    let next = read(tmp.path(), &schedule("2030-01-15T15:00:00Z"), "overlap");
    assert_eq!(next["received"], json!([]));
}

#[test]
#[ignore = "Отдельный шаг GitHub Actions с Chromium"]
fn unknown_first_zone_and_denied_hearing_do_not_confirm_a_date() {
    for mode in ["mixed", "negative", "negative_note", "unknown_time"] {
        let tmp = tempfile::tempdir().unwrap();
        let first = read(tmp.path(), &selected(), mode);
        let msg = only(&first);
        assert_eq!(msg["files"], json!([]), "{mode}");
        assert!(msg["text"].as_str().unwrap().contains("28.01.2030"));
    }
}

#[test]
#[ignore = "Отдельный шаг GitHub Actions с Chromium"]
fn next_appointment_after_past_hearing_gets_its_own_calendar_entry() {
    let tmp = tempfile::tempdir().unwrap();
    let mut early = selected();
    early["as_of"] = json!("2030-01-10T12:00:00Z");
    let past = read(tmp.path(), &early, "past");
    let new = read(tmp.path(), &schedule("2030-01-15T09:00:00Z"), "separate");
    let uid = |v: &Value| {
        file(v)
            .replace("\r\n ", "")
            .lines()
            .find(|s| s.starts_with("UID:"))
            .unwrap()
            .to_string()
    };
    assert_ne!(uid(&past), uid(&new));
    assert!(!only(&new)["text"].as_str().unwrap().contains("перенесено"));
}

#[test]
#[ignore = "Отдельный шаг GitHub Actions с Chromium"]
fn live_database_and_restored_session_reject_unrelated_requests() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let paused = read(dir, &selected(), "busy");
    assert!(paused["paused_since"].is_string(), "{paused}");
    let mut resume = schedule("2030-01-15T09:00:00Z");
    resume["restore"] = paused["paused_since"].clone();
    let restored = read(dir, &resume, "first");
    assert!(restored["paused_since"].is_null());
    assert_eq!(restored["cases"][0]["kad_count"], 3, "{restored}");
    assert!(file(&restored).contains("20300128T080000Z"));
    let old = read(dir, &selected(), "limit");
    assert_eq!(old["calls"], json!([]), "{old}");
    let mut fake = selected();
    fake["cards"] = json!([]);
    let path = dir.join("fake.json");
    fs::write(&path, fake.to_string()).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_legalflow"))
        .arg("case")
        .arg(path)
        .arg("--db")
        .arg(dir.join("db"))
        .output()
        .unwrap();
    assert!(!output.status.success() && output.stdout.is_empty());
}

#[test]
#[ignore = "Отдельный шаг GitHub Actions с Chromium"]
fn offline_database_cannot_be_reused_for_website_reads() {
    let tmp = tempfile::tempdir().unwrap();
    let mut input = selected();
    input["cards"] = json!([]);
    let path = tmp.path().join("request.json");
    fs::write(&path, input.to_string()).unwrap();
    let call = || {
        let mut command = Command::new(env!("CARGO_BIN_EXE_legalflow"));
        command.arg("case").arg(&path).arg("--db");
        command.arg(tmp.path().join("db"));
        command
    };
    assert!(call().output().unwrap().status.success());
    fs::write(&path, schedule("2030-01-15T09:00:00Z").to_string()).unwrap();
    let output = call().arg("--kad-live").output().unwrap();
    assert!(!output.status.success() && output.stdout.is_empty());
}

#[test]
#[ignore = "Отдельный шаг GitHub Actions с Chromium"]
fn same_day_cancellation_and_appointment_require_review_in_any_id_order() {
    for mode in [
        "cancel_first",
        "cancel_last",
        "cancel_first_new",
        "cancel_last_new",
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let answer = read(tmp.path(), &selected(), mode);
        let message = only(&answer);
        assert_eq!(message["files"], json!([]), "{mode}");
        assert!(message["text"].as_str().unwrap().contains("сверки"));
        if mode.ends_with("_new") {
            let text = message["text"].as_str().unwrap();
            assert!(text.contains("28.01.2030") && text.contains("30.01.2030"));
        }
    }
}

#[test]
#[ignore = "Отдельный шаг GitHub Actions с Chromium"]
fn conflicting_times_in_one_event_block_the_calendar_file() {
    for mode in ["two_times", "two_dates", "title_time"] {
        let tmp = tempfile::tempdir().unwrap();
        let answer = read(tmp.path(), &selected(), mode);
        let message = only(&answer);
        assert_eq!(message["files"], json!([]), "{mode}");
        let text = message["text"].as_str().unwrap();
        assert!(text.contains("сверки") && text.contains("11:00") && text.contains("12:30"));
    }
}

#[test]
#[ignore = "Отдельный шаг GitHub Actions с Chromium"]
fn clear_cancellation_in_details_is_reported_once_without_a_file() {
    for mode in ["revoked", "revoked_hearing"] {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        assert!(file(&read(dir, &selected(), "first")).contains("20300128T080000Z"));
        let report = read(dir, &schedule("2030-01-15T09:00:00Z"), mode);
        let message = only(&report);
        let text = message["text"].as_str().unwrap();
        assert!(
            text.contains("Отменено заседание") && text.contains("28.01.2030"),
            "{text}"
        );
        assert_eq!(message["files"], json!([]));
        let repeat = read(dir, &schedule("2030-01-15T15:00:00Z"), mode);
        assert_eq!(repeat["received"], json!([]));
    }
}

#[test]
#[ignore = "Отдельный шаг GitHub Actions с Chromium"]
fn cancellation_with_new_date_preserves_history_until_corrected() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let initial = read(dir, &selected(), "first");
    for (at, mode) in [
        ("2030-01-15T09:00:00Z", "revoked_conflict"),
        ("2030-01-15T09:05:00Z", "revoked_conflict_hearing"),
        ("2030-01-15T09:06:00Z", "revoked_combined_hearing"),
        ("2030-01-15T09:07:00Z", "revoked_split_hearing"),
        ("2030-01-15T09:08:00Z", "revoked_title_hearing"),
    ] {
        let report = read(dir, &schedule(at), mode);
        let case = &report["cases"][0];
        assert_eq!(report["received"], json!([]), "{mode}");
        assert_eq!(case["kad_success"], initial["kad_success"]);
        assert_eq!(case["kad_history"], initial["kad_history"]);
        assert!(case["warning"].as_str().unwrap().contains("заседани"));
    }
    let fixed = read(dir, &schedule("2030-01-15T09:10:00Z"), "revoked");
    assert_eq!(fixed["cases"][0]["kad_count"], 4);
    assert!(only(&fixed)["text"].as_str().unwrap().contains("Отменено"));
    assert_eq!(only(&fixed)["files"], json!([]));
}

#[test]
#[ignore = "Отдельный шаг GitHub Actions с Chromium"]
fn visible_picture_prompt_alone_pauses_all_requests_once() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let mut other = selected();
    other["query"] = json!(other["query"].as_str().unwrap().replace("16.", "17."));
    let initial = read(dir, &selected(), "hidden_picture");
    assert!(file(&initial).contains("20300128T080000Z"));
    assert_eq!(read(dir, &other, "first")["kad_count"], 3);
    let paused = read(dir, &schedule("2030-01-15T09:00:00Z"), "picture");
    assert!(paused["paused_since"].is_string());
    assert_eq!(paused["calls"].as_array().unwrap().len(), 1);
    assert_eq!(paused["cases"][0]["kad_success"], initial["kad_success"]);
    assert_eq!(only(&paused)["files"], json!([]));
    let repeat = read(dir, &schedule("2030-01-15T15:00:00Z"), "first");
    assert_eq!(repeat["calls"], json!([]));
    assert_eq!(repeat["received"], json!([]));
    assert_eq!(repeat["paused_since"], paused["paused_since"]);
}

#[test]
#[ignore = "Отдельный шаг GitHub Actions с Chromium"]
fn visible_picture_prompt_takes_priority_over_navigation_failure() {
    let tmp = tempfile::tempdir().unwrap();
    let paused = read(tmp.path(), &selected(), "picture_timeout");
    assert!(paused["paused_since"].is_string(), "{paused}");
    assert_eq!(only(&paused)["files"], json!([]));
    assert_eq!(read(tmp.path(), &selected(), "first")["calls"], json!([]));
}

#[test]
#[ignore = "Отдельный шаг GitHub Actions с Chromium"]
fn thirteen_cards_share_the_session_and_cache_but_not_history() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    fs::write(root.join("original.pdf"), crate::sample::pdf("32")).unwrap();
    let mut third = selected();
    for i in 101..=113 {
        let mut open = selected();
        let link = open["query"]
            .as_str()
            .unwrap()
            .replace("015.", &format!("{i}."));
        open["query"] = json!(link);
        let first = read(root, &open, "rounds");
        assert_eq!(first["kad_count"], 3, "{i}");
        if i == 103 {
            third = open;
        }
    }
    third["action"] = json!("documents");
    let saved = read(root, &third, "rounds");
    assert!(saved["documents"][0]["path"].is_string(), "{saved}");
    let counts = || {
        let log = fs::read_to_string(root.join("counts")).unwrap();
        ["browser", "card", "history", "asset", "pdf"]
            .map(|name| log.lines().filter(|&line| line == name).count())
    };
    let morning = counts();
    fs::write(root.join("step"), "moved").unwrap();
    let noon = read(root, &schedule("2030-01-15T09:00:00Z"), "rounds");
    assert_eq!(noon["calls"].as_array().unwrap().len(), 13);
    assert!(file(&noon).contains("20300130T080000Z"));
    assert_eq!(noon["cases"][2]["kad_count"], 4);
    assert_eq!(read(root, &third, "rounds")["calls"], json!([]));
    assert_eq!((morning, counts()), ([1, 13, 39, 2, 1], [1, 26, 78, 2, 1]));

    fs::write(root.join("step"), "overlay").unwrap();
    let evening = schedule("2030-01-15T15:00:00Z");
    let paused = read(root, &evening, "rounds");
    assert_eq!(paused["calls"].as_array().unwrap().len(), 3);
    assert_eq!(paused["recovery"]["remaining"], 11);
    assert_eq!(paused["recovery"]["stage"], "история");
    let text = only(&paused)["text"].as_str().unwrap();
    assert!(text.contains("18:00:00 МСК") && text.contains("11"));
    let path = saved["documents"][0]["path"].as_str().unwrap();
    let path = root.join("Дело").join(path);
    fs::remove_file(&path).unwrap();
    third["as_of"] = evening["as_of"].clone();
    let waiting = read(root, &third, "rounds");
    assert_eq!(waiting["calls"], json!([]));
    assert!(!path.exists());
    fs::copy(root.join("original.pdf"), &path).unwrap();
    assert_eq!(read(root, &third, "rounds")["calls"], json!([]));
    assert_eq!(counts()[4], 1);
    assert_eq!(read(root, &evening, "rounds")["calls"], json!([]));

    let mut retry = schedule("2030-01-15T15:05:00Z");
    retry["restore"] = paused["paused_since"].clone();
    fs::write(root.join("step"), "denied").unwrap();
    let denied = read(root, &retry, "rounds");
    assert_eq!(denied["calls"], json!([third["query"]]));
    assert_eq!(denied["paused_since"], paused["paused_since"]);
    assert_eq!(denied["received"], json!([]));
    assert_eq!(denied["recovery"]["reason"], "КАД ограничил доступ");

    fs::write(root.join("step"), "moved").unwrap();
    retry["as_of"] = json!("2030-01-15T15:06:00Z");
    let recovered = read(root, &retry, "rounds");
    assert_eq!(recovered["calls"].as_array().unwrap().len(), 11);
    assert_eq!(recovered["calls"][0], third["query"]);
    assert!(recovered["paused_since"].is_null());
    assert_eq!(recovered["received"], json!([]));
    assert_eq!(counts(), [1, 41, 119, 2, 1]);
    assert_eq!(read(root, &retry, "rounds")["calls"], json!([]));
}

#[test]
#[ignore = "Отдельный шаг GitHub Actions с Chromium"]
fn broken_image_is_not_a_captcha() {
    let tmp = tempfile::tempdir().unwrap();
    let result = read(tmp.path(), &selected(), "image");
    assert!(result["paused_since"].is_null());
    assert_eq!(result["kad_count"], 3);
}

#[test]
#[ignore = "Отдельный шаг GitHub Actions с Chromium"]
fn retry_deadline_is_global_but_only_temporary_outage_expires() {
    for mode in ["temporary", "rate", "temporary_prompt", "card_prompt"] {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let initial = read(root, &selected(), "first");
        let paused = read(root, &schedule("2030-01-15T09:00:00Z"), mode);
        let text = only(&paused)["text"].as_str().unwrap();
        assert!(text.contains("12:10:00 МСК"), "{text}");
        let mut early = schedule("2030-01-15T09:09:59Z");
        early["restore"] = paused["paused_since"].clone();
        assert_eq!(read(root, &early, "first")["calls"], json!([]));
        let mut next = schedule("2030-01-15T09:10:00Z");
        if mode.ends_with("_prompt") {
            assert!(text.contains("подтверждение"));
            assert_eq!(paused["recovery"]["temporary"], false);
        }
        if mode == "card_prompt" {
            assert_eq!(paused["recovery"]["stage"], "карточка");
        }
        if mode != "temporary" {
            let wait = read(root, &next, "first");
            assert_eq!(wait["calls"], json!([]));
            assert_eq!(wait["cases"][0]["kad_success"], initial["kad_success"]);
            next["restore"] = paused["paused_since"].clone();
        }
        let done = read(root, &next, "moved");
        assert!(done["paused_since"].is_null());
        assert!(file(&done).contains("20300130T080000Z"));
    }
}

#[test]
#[ignore = "Отдельный шаг GitHub Actions с Chromium"]
fn restoring_search_does_not_choose_a_proceeding() {
    let tmp = tempfile::tempdir().unwrap();
    let mut open = request();
    open["query"] = json!("А00-001/2030");
    let paused = read(tmp.path(), &open, "picture_timeout");
    let mut retry = schedule("2030-01-15T09:00:00Z");
    retry["restore"] = paused["paused_since"].clone();
    let done = read(tmp.path(), &retry, "first");
    assert_eq!(done["calls"], json!([open["query"]]));
    assert!(done["paused_since"].is_null());
    assert_eq!(done["cases"], json!([]));
}

#[test]
#[ignore = "Отдельный шаг GitHub Actions с Chromium"]
fn restart_keeps_fresh_assets_and_observes_cookie_expiry() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let mut open = selected();
    let link = open["query"].as_str().unwrap().replace("015.", "101.");
    open["query"] = json!(link);
    for mode in ["rounds", "rounds_restart", "rounds_expired"] {
        let result = read(root, &open, mode);
        assert!(result["paused_since"].is_null(), "{mode}");
        assert_eq!(result["kad_count"], 3, "{mode}");
    }
    let log = fs::read_to_string(root.join("counts")).unwrap();
    let count = |name: &str| log.lines().filter(|&line| line == name).count();
    assert_eq!(
        (count("browser"), count("asset"), count("retained")),
        (3, 2, 1)
    );
}

#[test]
#[ignore = "Отдельный шаг GitHub Actions с Chromium"]
fn failed_history_page_is_a_local_gap_and_does_not_replace_the_last_success() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let mut open = selected();
    let link = open["query"].as_str().unwrap().to_owned();
    open["query"] = json!(link.replace("015.", "103."));
    let initial = read(root, &open, "rounds_gap");
    open["query"] = json!(link.replace("015.", "104."));
    read(root, &open, "rounds_gap");
    fs::write(root.join("step"), "missing").unwrap();
    let noon = read(root, &schedule("2030-01-15T09:00:00Z"), "rounds_gap");
    assert_eq!(noon["calls"].as_array().unwrap().len(), 2);
    assert!(noon["paused_since"].is_null());
    let gap = &noon["cases"][0];
    assert!(gap["gap"].is_object());
    assert_eq!(gap["kad_success"], initial["kad_success"]);
    assert_eq!(gap["kad_history"], initial["kad_history"]);
    assert_eq!(noon["cases"][1]["kad_success"], "2030-01-15T09:00:00Z");
}

#[test]
#[ignore = "Отдельный шаг GitHub Actions с Chromium"]
fn stale_asset_is_replaced_once() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let mut open = selected();
    let link = open["query"].as_str().unwrap().replace("015.", "101.");
    open["query"] = json!(link);
    for (step, expected) in [("short", 2), ("new", 4), ("fresh", 4)] {
        fs::write(root.join("step"), step).unwrap();
        let report = read(root, &open, "rounds_cache");
        assert_eq!(report["kad_count"], 3);
        let log = fs::read_to_string(root.join("counts")).unwrap();
        assert_eq!(log.lines().filter(|&s| s == "asset").count(), expected);
    }
}

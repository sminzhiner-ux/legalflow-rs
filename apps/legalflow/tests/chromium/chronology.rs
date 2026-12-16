use super::{control, file, only, pages, request, run, schedule};
use serde_json::json;
use std::fs;

#[path = "chronology/originals.rs"]
mod originals;

const PUBLIC: &str = "https://kad.arbitr.ru/Card/00000000-0000-4000-8000-000000000015";
const SNAPSHOT: &str = "00000000-0000-4000-8000-000000000015.html";
const SOURCE: &str =
    include_str!("../../../../examples/kad/chronology/00000000-0000-4000-8000-000000000015.html");
const CHANGE: &str = r#"<div class="js-chrono-item" data-instance_id="again" data-id="a41" data-date="14.01.2030" data-session="session" data-order="2">
  <p class="case-type">Определение</p>
  <h2><span class="js-case-result-text">Об отложении судебного заседания</span></h2>
  <p class="additional-info">Судебное заседание 30.01.2030 в 11:00, зал 7</p>
  <p class="js-case-publish_info">Дата публикации: 15.01.2030 г. 11:57:00 МСК</p>
</div>"#;

fn changed() -> String {
    let row = r#"<div class="js-chrono-item" data-instance_id="again" data-id="a20""#;
    SOURCE
        .replace("total=\"37\"", "total=\"38\"")
        .replace(row, &format!("{CHANGE}{row}"))
}

#[test]
#[ignore = "Отдельный шаг GitHub Actions с Chromium"]
fn late_original_does_not_repeat_the_move() {
    let tmp = pages();
    let dir = tmp.path();
    let path = dir.join(SNAPSHOT);
    fs::write(&path, SOURCE).unwrap();
    let initial = control(dir, PUBLIC);
    assert_eq!(initial["kad_count"], 40);
    assert!(file(&initial).contains("DTSTART:20300128T080000Z"));
    fs::write(&path, changed()).unwrap();
    let moved = run(dir, &schedule("2030-01-15T09:00:00Z"));
    assert!(file(&moved).contains("DTSTART:20300130T080000Z"));
    let link =
        r#"<a href="/PdfDocument/00000000-0000-4000-8000-000000000015/a41/order.pdf">PDF</a>"#;
    let late = changed().replace(CHANGE, &CHANGE.replace("</div>", &format!("{link}</div>")));
    fs::write(&path, late).unwrap();
    let result = run(dir, &schedule("2030-01-15T15:00:00Z"));
    assert_eq!(result["received"], json!([]));
    let case = &result["cases"][0];
    assert_eq!(case["kad_success"], "2030-01-15T15:00:00Z");
    assert_eq!(case["kad_count"], 41);
    assert_eq!(case["documents"][0]["event"], "again:a41");
    assert!(case["documents"][0]["error"].is_string());
}

#[test]
#[ignore = "Отдельный шаг GitHub Actions с Chromium"]
fn repeated_instances_and_page_two_give_one_move_after_recovery() {
    let tmp = pages();
    let dir = tmp.path();
    let path = dir.join(SNAPSHOT);
    fs::write(&path, SOURCE).unwrap();
    let initial = control(dir, PUBLIC);
    assert_eq!(initial["kad_count"], 40, "{initial}");
    assert!(file(&initial).contains("DTSTART:20300128T080000Z"));
    assert!(only(&initial)["text"].as_str().unwrap().contains(PUBLIC));
    assert!(!only(&initial)["text"].as_str().unwrap().contains(".demo"));
    let history = initial["kad_history"].as_array().unwrap();
    for id in ["old:a1", "appeal:a3", "again:a4", "again:a40"] {
        assert!(history.iter().any(|item| item["event"]["id"] == id));
    }
    assert!(history.iter().any(|item| {
        item["event"]["id"] == "appeal:a3"
            && item["event"]["instance"]["court"] == "Учебный апелляционный суд"
    }));
    let change = changed();
    let broken = change.replace("data-page=\"2\"", "data-page=\"3\"");
    fs::write(&path, broken).unwrap();
    let noon = schedule("2030-01-15T09:00:00Z");
    let gap = run(dir, &noon);
    assert_eq!(gap["received"], json!([]));
    let stale = &gap["cases"][0];
    assert!(stale["warning"].is_string());
    assert_eq!(stale["gap"]["from"], initial["kad_success"]);
    assert_eq!(stale["kad_history"], initial["kad_history"]);
    fs::write(&path, change).unwrap();
    let result = run(dir, &schedule("2030-01-15T09:05:00Z"));
    let message = only(&result)["text"].as_str().unwrap();
    assert!(message.contains(PUBLIC) && !message.contains(".demo"));
    for part in [
        "28.01.2030 11:00",
        "30.01.2030 11:00",
        "зал 7",
        "Об отложении",
    ] {
        assert!(message.contains(part), "{message}");
    }
    assert!(file(&result).contains("DTSTART:20300130T080000Z"));
    assert!(file(&result).contains("SEQUENCE:2"));
    let uid = file(&initial)
        .lines()
        .find(|line| line.starts_with("UID:"))
        .unwrap();
    assert!(file(&result).contains(uid));
    let new = &result["cases"][0]["kad_history"][40];
    assert_eq!(new["event"]["id"], "again:a41");
    assert_eq!(new["event"]["published"], "2030-01-15");
    assert_eq!(new["received_at"], "2030-01-15T09:05:00Z");
    let repeat = run(dir, &schedule("2030-01-15T15:00:00Z"));
    assert_eq!(repeat["received"], json!([]));
    assert_eq!(repeat["cases"][0]["kad_count"], 41);
}

#[test]
#[ignore = "Отдельный шаг GitHub Actions с Chromium"]
fn number_link_reads_the_same_card_and_broken_sections_never_give_a_file() {
    let tmp = pages();
    let dir = tmp.path();
    let path = dir.join(SNAPSHOT);
    let index = include_str!("../../../../examples/kad/chronology/search.html");
    fs::write(dir.join("search.html"), index).unwrap();
    fs::write(&path, SOURCE).unwrap();
    let mut input = request();
    input["query"] = json!("https://kad.arbitr.ru/Card?number=Д-011/2030");
    let view = run(dir, &input);
    assert_eq!(view["court"], "Учебный суд Москвы", "{view}");
    assert_eq!(view["parties"][0]["name"], "ООО «Ромашка»");
    assert_eq!(view["stage"], "Первая инстанция");
    assert_eq!(view["kad_count"], 40);
    assert_eq!(view["received"], json!([]));
    input["query"] = json!(PUBLIC);
    assert_eq!(run(dir, &input)["link"], view["link"]);
    for invalid in [
        format!("{PUBLIC}/../x"),
        format!("{PUBLIC}?q=1"),
        "https://kad.arbitr.ru/Card?number=Д-011/2030&x=y".into(),
    ] {
        input["query"] = json!(invalid);
        assert_eq!(run(dir, &input)["calls"], json!([]));
    }
    for invalid in [
        SOURCE.replace("js-collapse", "missing"),
        SOURCE.replace("--active", "--inactive"),
        SOURCE.replace("data-id=\"old\"", "data-id=\"again\""),
        SOURCE.replace("data-instance_id=\"old\"", "data-instance_id=\"again\""),
        SOURCE.replace("data-id=\"a20\"", "data-id=\"a21\""),
        SOURCE.replace("data-page_num=\"2\"", "data-page_num=\"3\""),
        SOURCE.replace("data-zone=\"Europe/Moscow\"", ""),
        SOURCE.replace("28.01.2030 в 11:00", "28.01.2030 в 11:00 или 12:00"),
        SOURCE.replace(PUBLIC, "https://kad.arbitr.ru/Card/other"),
    ] {
        fs::write(&path, invalid).unwrap();
        let rejected = control(dir, PUBLIC);
        assert!(rejected["warning"].is_string(), "{rejected}");
        assert_eq!(rejected["received"], json!([]));
        assert!(rejected["kad_success"].is_null());
    }
}

#[test]
#[ignore = "Отдельный шаг GitHub Actions с Chromium"]
fn confirmation_inside_a_later_page_pauses_the_whole_source() {
    let tmp = pages();
    let dir = tmp.path();
    let replaced = CHANGE.replace("Об отложении", r#"<form id="confirm"></form>"#);
    let challenge = changed().replace(CHANGE, &replaced);
    fs::write(dir.join(SNAPSHOT), challenge).unwrap();
    let paused = control(dir, PUBLIC);
    assert!(paused["paused_since"].is_string(), "{paused}");
    assert_eq!(only(&paused)["files"], json!([]));
    assert_eq!(run(dir, &request())["calls"], json!([]));
}

#[test]
#[ignore = "Отдельный шаг GitHub Actions с Chromium"]
fn historical_and_requested_dates_cannot_replace_the_selected_hearing() {
    for (section, day, kind, title) in [
        ("old", "31.01.2030", "Определение", "О назначении"),
        ("appeal", "20.12.2029", "Определение", "О назначении"),
        (
            "again",
            "31.01.2030",
            "Документ",
            "Ходатайство об отложении",
        ),
    ] {
        let tmp = pages();
        let dir = tmp.path();
        let (before, after) = match section {
            "old" => ("old\" data-total=\"2", "old\" data-total=\"3"),
            "appeal" => ("appeal\" data-total=\"1", "appeal\" data-total=\"2"),
            _ => ("again\" data-total=\"37", "again\" data-total=\"38"),
        };
        let extra = CHANGE
            .replace("again", section)
            .replace("30.01.2030", day)
            .replace("Определение", kind)
            .replace("Об отложении", title);
        let target = format!("data-instance=\"{section}\" data-page=\"1\">");
        let start = format!("{target}\n    <div class=\"js-chrono-items-wrapper\">");
        let html = SOURCE
            .replace(before, after)
            .replace(&start, &format!("{start}{extra}"));
        fs::write(dir.join(SNAPSHOT), html).unwrap();
        let first = control(dir, PUBLIC);
        assert_eq!(first["kad_count"], 41, "{section} - {first}");
        assert!(file(&first).contains("DTSTART:20300128T080000Z"));
    }
}

#[test]
#[ignore = "Отдельный шаг GitHub Actions с Chromium"]
fn a_motion_mentioning_a_hearing_does_not_hide_an_actual_move() {
    let tmp = pages();
    let dir = tmp.path();
    let path = dir.join(SNAPSHOT);
    fs::write(&path, SOURCE).unwrap();
    assert_eq!(control(dir, PUBLIC)["kad_count"], 40);
    let motion = r#"<div class="js-chrono-item" data-instance_id="again" data-id="a42" data-date="14.01.2030">
      <p class="case-type">Документ</p>
      <span class="js-case-result-text">Ходатайство об отложении судебного заседания</span>
    </div>"#;
    let html = changed()
        .replace("total=\"38\"", "total=\"39\"")
        .replace(CHANGE, &format!("{motion}{CHANGE}"));
    fs::write(path, html).unwrap();
    let result = run(dir, &schedule("2030-01-15T09:00:00Z"));
    assert_eq!(result["cases"][0]["kad_count"], 42);
    let received = result["received"].as_array().unwrap();
    assert_eq!(received.len(), 2);
    assert_eq!(received[0]["files"], json!([]));
    assert!(
        received[0]["text"]
            .as_str()
            .unwrap()
            .contains("Ходатайство")
    );
    let files = received[1]["files"].as_array().unwrap();
    assert_eq!(files.len(), 1);
    let calendar = files[0].as_str().unwrap();
    assert!(calendar.contains("DTSTART:20300130T080000Z"));
}

#[test]
#[ignore = "Отдельный шаг GitHub Actions с Chromium"]
fn appeal_notice_names_its_own_court() {
    let tmp = pages();
    let dir = tmp.path();
    let path = dir.join(SNAPSHOT);
    fs::write(&path, SOURCE).unwrap();
    assert_eq!(control(dir, PUBLIC)["kad_count"], 40);
    let extra = r#"<div class="js-chrono-item" data-instance_id="appeal" data-id="a42" data-date="14.01.2030">
      <p class="case-type">Постановление</p>
      <span class="js-case-result-text">Постановление по жалобе</span>
    </div>"#;
    let row = r#"<div class="js-chrono-item" data-instance_id="appeal""#;
    let html = SOURCE
        .replace("appeal\" data-total=\"1", "appeal\" data-total=\"2")
        .replace(row, &format!("{extra}{row}"));
    fs::write(path, html).unwrap();
    let result = run(dir, &schedule("2030-01-15T09:00:00Z"));
    let text = only(&result)["text"].as_str().unwrap();
    assert!(text.contains("Апелляционная инстанция · Учебный апелляционный суд"));
    assert!(!text.contains("Первая инстанция"));
    assert_eq!(only(&result)["files"], json!([]));
}

#[test]
#[ignore = "Отдельный шаг GitHub Actions с Chromium"]
fn public_link_keeps_control_on_a_verified_choice_after_rollback() {
    let tmp = pages();
    let dir = tmp.path();
    let path = dir.join(SNAPSHOT);
    fs::write(&path, SOURCE).unwrap();
    let mut input = request();
    input["query"] = json!(PUBLIC);
    input["client"] = json!("seller");
    let choice = run(dir, &input);
    assert_eq!(choice["client"], "seller");
    assert!(choice["mode"].is_null());
    // Контрольный символ в названии акта отклонит модуль сопоставления.
    let invalid = SOURCE.replace("заседания</span>", "заседания&#7;</span>");
    fs::write(&path, invalid).unwrap();
    let failed = control(dir, PUBLIC);
    assert_eq!(failed["mode"], "monitor", "{failed}");
    assert_eq!(failed["kad_count"], 0);
    let warning = failed["warning"].as_str().unwrap();
    assert!(warning.contains("карточка не принята"), "{warning}");
    assert_eq!(failed["received"], json!([]));
    fs::write(&path, SOURCE).unwrap();
    let retry = run(dir, &schedule("2030-01-15T09:00:00Z"));
    assert!(file(&retry).contains("DTSTART:20300128T080000Z"));
}

#[test]
#[ignore = "Отдельный шаг GitHub Actions с Chromium"]
fn motion_type_stays_visible_when_its_title_only_names_the_requested_action() {
    let tmp = pages();
    let dir = tmp.path();
    let path = dir.join(SNAPSHOT);
    fs::write(&path, SOURCE).unwrap();
    assert_eq!(control(dir, PUBLIC)["kad_count"], 40);
    let motion = CHANGE.replace("Определение", "Ходатайство");
    fs::write(path, changed().replace(CHANGE, &motion)).unwrap();
    let result = run(dir, &schedule("2030-01-15T09:00:00Z"));
    let text = only(&result)["text"].as_str().unwrap();
    assert!(text.contains("Ходатайство · Об отложении судебного заседания"));
    assert_eq!(only(&result)["files"], json!([]));
}

#[test]
#[ignore = "Отдельный шаг GitHub Actions с Chromium"]
fn cancellation_with_a_conflicting_date_blocks_both_kinds_of_entry() {
    let tmp = pages();
    let dir = tmp.path();
    let path = dir.join(SNAPSHOT);
    fs::write(&path, SOURCE).unwrap();
    let initial = control(dir, PUBLIC);
    assert_eq!(initial["kad_count"], 40);
    let cancel = CHANGE.replace("Об отложении", "Об отмене");
    for (kind, at) in [
        ("Определение", "2030-01-15T09:00:00Z"),
        ("Судебное заседание", "2030-01-15T09:05:00Z"),
    ] {
        let row = cancel.replace("Определение", kind);
        fs::write(&path, changed().replace(CHANGE, &row)).unwrap();
        let result = run(dir, &schedule(at));
        assert_eq!(result["received"], json!([]), "{kind}");
        let case = &result["cases"][0];
        assert_eq!(case["kad_success"], initial["kad_success"]);
        let warning = case["warning"].as_str().unwrap();
        assert!(warning.contains("заседани"), "{warning}");
    }
    let clear = cancel.replace(
        "Судебное заседание 30.01.2030 в 11:00, зал 7",
        "Судебное заседание отменено",
    );
    fs::write(path, changed().replace(CHANGE, &clear)).unwrap();
    let result = run(dir, &schedule("2030-01-15T09:10:00Z"));
    assert_eq!(only(&result)["files"], json!([]));
    assert!(only(&result)["text"].as_str().unwrap().contains("Отменено"));
}

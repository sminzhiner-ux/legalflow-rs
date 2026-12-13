use super::{control, file, only, pages, request, run, schedule};
use serde_json::json;
use std::fs;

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
fn repeated_instances_and_page_two_give_one_move_after_recovery() {
    let tmp = pages();
    let dir = tmp.path();
    let path = dir.join(SNAPSHOT);
    fs::write(&path, SOURCE).unwrap();
    let initial = control(dir, PUBLIC);
    assert_eq!(initial["kad_count"], 40, "{initial}");
    assert!(file(&initial).contains("DTSTART:20300128T080000Z"));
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

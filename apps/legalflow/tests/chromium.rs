use serde_json::{Value, json};
use std::fs;
use std::path::Path;
use std::process::Command;

const FIRST: &str = "https://kad.arbitr.ru/Card/romashka11.first.demo";
const OTHER: &str = "https://kad.arbitr.ru/Card/romashka11.other.demo";
const CARD: &str = "romashka11.first.demo.html";
const INITIAL: &str = include_str!("../../../examples/kad/romashka11.first.demo.html");
const MOVE: &str = r#"<li id="a41" class="hearing">
  <time>2030-01-14</time> <b>Отложение по ходатайству истца</b> <em>2030-01-15</em>
  <section data-session="session" data-order="2">
    <strong>Перенесено</strong> <time>2030-01-30 11:00</time> <span>Europe/Moscow</span> <i>зал 7</i>
  </section>
</li>"#;

fn pages() -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/kad");
    for file in ["search.html", CARD, "romashka11.other.demo.html"] {
        fs::copy(source.join(file), tmp.path().join(file)).unwrap();
    }
    tmp
}

fn request() -> Value {
    serde_json::from_str(include_str!("../../../examples/kad/open.json")).unwrap()
}

fn run(dir: &Path, input: &Value) -> Value {
    let path = dir.join("input.json");
    fs::write(&path, input.to_string()).unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_legalflow"));
    cmd.arg("case").arg(path).arg("--db").arg(dir.join("db"));
    if input["action"] != "mail" {
        cmd.arg("--kad-pages").arg(dir);
    }
    let output = cmd.output().unwrap();
    assert!(
        output.status.success(),
        "Чтение HTML через Chromium - {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

fn control(dir: &Path, link: &str) -> Value {
    let mut input = request();
    input["query"] = json!(link);
    input["client"] = json!("seller");
    input["mode"] = json!("monitor");
    run(dir, &input)
}

fn schedule(at: &str) -> Value {
    let mut input = request();
    input["action"] = json!("schedule");
    input["as_of"] = json!(at);
    input
}

fn moved() -> String {
    INITIAL
        .replace("total=\"40\"", "total=\"41\"")
        .replace("</ol>", &format!("{MOVE}</ol>"))
}

fn only(result: &Value) -> &Value {
    let received = result["received"].as_array().unwrap();
    assert_eq!(received.len(), 1, "{result}");
    assert_eq!(received[0]["recipient"], "owner");
    &received[0]
}

fn file(result: &Value) -> &str {
    let files = only(result)["files"].as_array().unwrap();
    assert_eq!(files.len(), 1);
    files[0].as_str().unwrap()
}

#[test]
#[ignore = "Отдельный шаг GitHub Actions с Chromium"]
fn search_then_read_the_selected_proceeding_and_detect_a_move() {
    let tmp = pages();
    let dir = tmp.path();
    let found = run(dir, &request());
    assert_eq!(found["choices"][0]["link"], FIRST, "{found}");
    assert_eq!(found["choices"][1]["link"], OTHER);
    assert_eq!(found["choices"][1]["stage"], "Обособленный спор");
    let mut open = request();
    open["query"] = json!(FIRST);
    let preview = run(dir, &open);
    assert_eq!(preview["court"], "Учебный суд Москвы");
    assert_eq!(preview["parties"][0]["name"], "ООО «Ромашка»");
    assert_eq!(preview["stage"], "Первая инстанция");
    assert_eq!(preview["kad_history"][0]["event"]["title"], "Пояснения № 1");
    let noon = schedule("2030-01-15T09:00:00Z");
    assert_eq!(run(dir, &noon)["calls"], json!([]));

    let initial = control(dir, FIRST);
    assert_eq!(initial["kad_count"], 40, "{initial}");
    assert!(file(&initial).contains("DTSTART:20300128T080000Z"));
    fs::write(dir.join(CARD), moved()).unwrap();
    let result = run(dir, &noon);
    assert_eq!(result["calls"], json!([FIRST]));
    let text = only(&result)["text"].as_str().unwrap();
    for detail in [
        "28.01.2030 11:00",
        "30.01.2030 11:00",
        "UTC+03:00",
        "зал 7",
        "По данным КАД",
        "Отложение по ходатайству истца",
    ] {
        assert!(text.contains(detail), "{detail} - {text}");
    }
    let calendar = file(&result);
    assert!(calendar.contains("DTSTART:20300130T080000Z"));
    assert!(!calendar.contains("20300128"));
    let uid = "UID:romashka11.first.demo.session@legalflow.invalid";
    assert!(calendar.contains(uid) && file(&initial).contains(uid));
    assert!(calendar.contains("SEQUENCE:2"));
    assert_eq!(run(dir, &noon)["calls"], json!([]));
    let again = run(dir, &schedule("2030-01-15T15:00:00Z"));
    assert_eq!(again["received"], json!([]));
    let saved = &again["cases"][0];
    assert_eq!(saved["confirmed"].as_array().unwrap().len(), 2);
    assert_eq!(saved["confirmed"][1]["attachments"], 1);
    assert_eq!(saved["confirmed"][1]["text"], text);
    let entry = &saved["kad_history"][40];
    assert_eq!(entry["event"]["id"], "a41");
    assert_eq!(entry["event"]["date"], "2030-01-14");
    assert_eq!(entry["event"]["published"], "2030-01-15");
    assert_eq!(entry["received_at"], "2030-01-15T09:00:00Z");
}

fn letter() -> Value {
    let mut mail: Value = serde_json::from_str(include_str!("../../../examples/case.json")).unwrap();
    mail["action"] = json!("mail");
    mail["query"] = json!(FIRST);
    mail["as_of"] = json!("2030-01-15T10:00:00Z");
    let card = &mut mail["cards"][0];
    card.as_object_mut().unwrap().remove("kad");
    let event = &mut card["mail"]["events"][0];
    event["id"] = json!("a41");
    event["date"] = json!("2030-01-14");
    event["hearing"]["decision"]["local"] = json!("2030-01-30T11:00:00");
    mail
}

#[test]
#[ignore = "Отдельный шаг GitHub Actions с Chromium"]
fn broken_history_is_a_gap_for_one_case_then_mail_and_cancellation_do_not_repeat() {
    let tmp = pages();
    let dir = tmp.path();
    let initial = control(dir, FIRST);
    control(dir, OTHER);
    fs::write(dir.join(CARD), INITIAL.replace("total=\"40\"", "total=\"41\"")).unwrap();
    let noon = schedule("2030-01-15T09:00:00Z");
    let gap = run(dir, &noon);
    assert_eq!(gap["calls"], json!([FIRST, OTHER]));
    let case = &gap["cases"][0];
    assert_eq!(case["kad_history"], initial["kad_history"]);
    assert_eq!(case["gap"]["from"], "2030-01-15T03:30:00Z");
    assert_eq!(case["gap"]["to"], noon["as_of"]);
    assert!(case["warning"].as_str().unwrap().contains("не полностью"));
    assert_eq!(gap["cases"][1]["kad_success"], noon["as_of"]);
    assert_eq!(gap["received"], json!([]));

    for (minute, html) in [
        ("01", "<main>Ошибка</main>".to_string()),
        ("02", moved().replace("first.demo", "other.demo")),
        ("03", moved().replace("id=\"a41\"", "id=\"a40\"")),
    ] {
        fs::write(dir.join(CARD), html).unwrap();
        let broken = run(dir, &schedule(&format!("2030-01-15T09:{minute}:00Z")));
        assert_eq!(broken["calls"], json!([FIRST]));
        assert_eq!(broken["received"], json!([]));
        assert_eq!(broken["cases"][0]["kad_count"], 40);
        assert_eq!(broken["cases"][0]["kad_success"], initial["kad_success"]);
        assert!(broken["cases"][0]["warning"].is_string());
    }
    fs::write(dir.join(CARD), moved()).unwrap();
    let recovered = run(dir, &schedule("2030-01-15T09:04:00Z"));
    assert!(file(&recovered).contains("DTSTART:20300130T080000Z"));
    assert_eq!(run(dir, &letter())["received"], json!([]));
    let cancel = r#"<li id="a42" class="hearing">
      <time>2030-01-15</time> <b>Отмена заседания</b> <em>2030-01-15</em>
      <section data-session="session" data-order="3"><strong>Отменено</strong></section>
    </li>"#;
    let cancelled = moved()
        .replace("total=\"41\"", "total=\"42\"")
        .replace("</ol>", &format!("{cancel}</ol>"));
    fs::write(dir.join(CARD), cancelled).unwrap();
    let result = run(dir, &schedule("2030-01-15T15:00:00Z"));
    assert_eq!(only(&result)["files"], json!([]));
    assert!(only(&result)["text"].as_str().unwrap().contains("Отменено"));
    let next = run(dir, &schedule("2030-01-16T03:30:00Z"));
    assert_eq!(next["received"], json!([]));
    let case = &next["cases"][0];
    assert_eq!(case["confirmed"].as_array().unwrap().len(), 3);
    assert_eq!(case["mail_count"], 1);
    assert_eq!(case["kad_count"], 42);
}

#[test]
#[ignore = "Отдельный шаг GitHub Actions с Chromium"]
fn confirmation_blocks_every_page_until_restore_while_mail_continues() {
    let tmp = pages();
    let dir = tmp.path();
    control(dir, FIRST);
    control(dir, OTHER);
    let challenge = r#"<form id="confirm">Подтвердите доступ</form>"#;
    fs::write(dir.join(CARD), format!("{INITIAL}{challenge}")).unwrap();
    let paused = run(dir, &schedule("2030-01-15T09:00:00Z"));
    assert_eq!(paused["calls"], json!([FIRST]));
    assert!(only(&paused)["text"].as_str().unwrap().contains("КАД"));
    fs::write(dir.join(CARD), moved()).unwrap();
    assert_eq!(run(dir, &request())["calls"], json!([]));
    assert_eq!(run(dir, &letter())["calls"], json!(["Почта"]));
    let mut next = schedule("2030-01-15T15:00:00Z");
    let still = run(dir, &next);
    assert_eq!(still["calls"], json!([]));
    assert_eq!(still["received"], json!([]));
    assert_eq!(still["alerts"].as_array().unwrap().len(), 1);
    next["restore"] = paused["paused_since"].clone();
    let done = run(dir, &next);
    assert_eq!(done["calls"], json!([FIRST, OTHER]));
    assert_eq!(done["received"], json!([]));
    assert_eq!(done["cases"][0]["kad_count"], 41);
    assert_eq!(done["cases"][0]["confirmed"].as_array().unwrap().len(), 2);
    assert_eq!(done["alerts"][0]["resumed"], next["as_of"]);
}

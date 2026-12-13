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
    let driver = dir.join("driver.cjs");
    let script = format!("module.exports = require({package})('{mode}');");
    fs::write(&driver, script).unwrap();
    let path = dir.join("input.json");
    fs::write(&path, input.to_string()).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_legalflow"))
        .env("LEGALFLOW_PLAYWRIGHT", driver)
        .arg("case")
        .arg(path)
        .arg("--db")
        .arg(dir.join("db"))
        .arg("--kad-live")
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

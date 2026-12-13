use serde_json::{Value, json};
use std::path::Path;
use std::process::Command;

fn example() -> Value {
    serde_json::from_str(include_str!("../../../examples/case.json")).unwrap()
}

fn run(dir: &Path, input: &Value) -> Value {
    let path = dir.join("input.json");
    std::fs::write(&path, input.to_string()).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_legalflow"))
        .arg("case")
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
    serde_json::from_slice(&output.stdout).unwrap()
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

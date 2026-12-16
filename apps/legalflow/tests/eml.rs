use serde_json::{Value, json};
use std::fs;
use std::path::Path;
use std::process::Command;

#[path = "common/sample.rs"]
mod sample;

fn first() -> Value {
    serde_json::from_str(include_str!("../../../examples/case.json")).unwrap()
}

fn inbox() -> Value {
    serde_json::from_str(include_str!("../../../examples/inbox.json")).unwrap()
}

fn run(root: &Path, input: &Value) -> Value {
    let path = root.join("request.json");
    fs::write(&path, input.to_string()).unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_legalflow"));
    cmd.arg("case").arg(path).arg("--db").arg(root.join("db"));
    if input["action"] == "open" {
        let folder = root.join(input["cards"][0]["case_id"].as_str().unwrap());
        fs::create_dir_all(&folder).unwrap();
        cmd.arg("--case-dir").arg(folder);
    } else if input["cards"].is_null() {
        cmd.arg("--mail-dir").arg(root.join("mail"));
    }
    let result = cmd.output().unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    serde_json::from_slice(&result.stdout).unwrap()
}

fn setup() -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let mail = root.join("mail");
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/eml");
    fs::create_dir_all(mail.join("romashka11/a41")).unwrap();
    for name in ["inbox.json", "11.eml", "12.eml", "13.eml"] {
        fs::copy(source.join(name), mail.join(name)).unwrap();
    }
    fs::write(mail.join("romashka11/a41/move.pdf"), sample::pdf("move")).unwrap();
    let second = serde_json::from_str(include_str!("../../../examples/second.json")).unwrap();
    run(root, &second);
    tmp
}

#[test]
fn whole_digest_routes_three_acts_and_keeps_submission_separate() {
    let tmp = setup();
    let root = tmp.path();
    run(root, &first());
    let report = run(root, &inbox());
    let one = &report["cases"][0];
    let two = &report["cases"][1];
    assert_eq!(one["mail_count"], 2, "{}", report["review"]);
    assert_eq!(two["mail_count"], 1);
    assert_eq!(report["review"], json!([]));
    assert_eq!(report["calls"], json!(["Почта", "PDF"]));
    assert_eq!(one["documents"].as_array().unwrap().len(), 2);
    assert_eq!(two["documents"].as_array().unwrap().len(), 1);
    for (key, doc, event, mark) in [
        ("romashka11", &one["documents"][0], "a41", "move"),
        ("romashka11", &one["documents"][1], "701", "evidence"),
        ("second", &two["documents"][0], "902", "decision"),
    ] {
        assert_eq!(doc["event"], event);
        assert_eq!(doc["uid"], 11);
        let path = root.join(key).join(doc["path"].as_str().unwrap());
        assert_eq!(fs::read(path).unwrap(), sample::pdf(mark));
    }
    let messages = report["received"].as_array().unwrap();
    assert_eq!(messages.len(), 3);
    let files: Vec<_> = messages
        .iter()
        .flat_map(|m| m["files"].as_array().unwrap())
        .collect();
    assert_eq!(files.len(), 1);
    let file = files[0].as_str().unwrap();
    assert!(file.contains("DTSTART:20300130T080000Z"));
    assert_eq!(one["filings"][0]["submission"], "2030-118");
    assert_eq!(one["filings"][0]["status"], "Документы приняты");
    assert_eq!(two["filings"], json!([]));
    assert_eq!(two["mode"], "mail_only");
    for line in report["mail_log"].as_array().unwrap() {
        assert!(!line.as_str().unwrap().ends_with(" 13"));
    }
    let repeat = run(root, &inbox());
    assert_eq!(repeat["received"], json!([]));
    assert_eq!(repeat["cases"], report["cases"]);
}

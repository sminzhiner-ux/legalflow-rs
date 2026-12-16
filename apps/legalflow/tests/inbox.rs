use serde_json::{Value, json};
use std::fs;
use std::path::Path;
use std::process::Command;

fn example() -> Value {
    serde_json::from_str(include_str!("../../../examples/case.json")).unwrap()
}

fn inbox() -> Value {
    serde_json::from_str(include_str!("../../../examples/inbox.json")).unwrap()
}

fn run(root: &Path, request: &Value) -> Value {
    let path = root.join("request.json");
    fs::write(&path, request.to_string()).unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_legalflow"));
    cmd.arg("case").arg(path).arg("--db").arg(root.join("db"));
    if request["action"] == "open" {
        cmd.arg("--case-dir").arg(root.join("archive"));
    } else if request["cards"].is_null() {
        cmd.arg("--mail-dir").arg(root.join("mail"));
    }
    let output = cmd.output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

fn setup() -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    let mail = tmp.path().join("mail");
    fs::create_dir(&mail).unwrap();
    fs::create_dir(tmp.path().join("archive")).unwrap();
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/mail");
    for entry in fs::read_dir(source).unwrap() {
        let file = entry.unwrap();
        if file.path().is_file() {
            fs::copy(file.path(), mail.join(file.file_name())).unwrap();
        }
    }
    tmp
}

#[test]
fn one_move_and_no_request_for_ordinary_mail() {
    let tmp = setup();
    let root = tmp.path();
    let first = run(root, &example());
    let report = run(root, &inbox());
    let audit = report["mail_log"].as_array().unwrap();
    assert!(audit.contains(&json!("EXAMINE")));
    assert!(audit.contains(&json!("BODY 1")));
    assert!(audit.contains(&json!("BODY 2")));
    assert!(!audit.iter().any(|a| a.as_str().unwrap().ends_with(" 3")));
    assert_eq!(report["received"].as_array().unwrap().len(), 1);
    let message = &report["received"][0];
    let text = message["text"].as_str().unwrap();
    for part in ["28.01.2030 11:00", "30.01.2030 11:00", "зал 7"] {
        assert!(text.contains(part), "{text}");
    }
    assert_eq!(message["files"].as_array().unwrap().len(), 1);
    let file = message["files"][0].as_str().unwrap();
    assert!(file.contains("DTSTART:20300130T080000Z"));
    let uid = first["received"][0]["files"][0]
        .as_str()
        .unwrap()
        .lines()
        .find(|line| line.starts_with("UID:"))
        .unwrap();
    assert!(file.contains(uid));
    assert_eq!(report["cases"][0]["mail_count"], 1);
    assert_eq!(run(root, &inbox())["received"], json!([]));
}

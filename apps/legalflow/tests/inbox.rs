use serde_json::{Value, json};
use std::fs;
use std::path::Path;
use std::process::Command;

#[path = "common/sample.rs"]
mod sample;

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
    fs::write(mail.join("2.pdf"), sample::pdf("move")).unwrap();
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

fn replace(path: &Path, old: &str, new: &str) {
    let text = fs::read_to_string(path).unwrap();
    assert!(text.contains(old));
    fs::write(path, text.replace(old, new)).unwrap();
}

#[test]
fn failed_authentication_and_untrusted_links_are_never_opened() {
    let tmp = setup();
    let root = tmp.path();
    run(root, &example());
    replace(&root.join("mail/1.txt"), "kad.arbitr.ru", "kad.arbitr.ru.x");
    replace(
        &root.join("mail/inbox.json"),
        "\"dkim\": \"my.arbitr.ru\"",
        "\"dkim\": \"example.org\"",
    );
    let report = run(root, &inbox());
    assert_eq!(report["review"].as_array().unwrap().len(), 2);
    assert_eq!(report["cases"][0]["mail_count"], 0);
    assert_eq!(report["cases"][0]["documents"], json!([]));
    assert_eq!(report["calls"], json!(["Почта"]));
    assert!(!report.to_string().contains("BODY 2"));
    assert!(!report.to_string().contains("ATTACHMENT"));
    assert!(!report.to_string().contains("arbitr.ru.x"));
    let mut denied = inbox();
    denied["chat"]["access"] = json!(false);
    assert!(run(root, &denied)["mail_log"].is_null());
}

#[test]
fn ambiguous_notice_survives_restart_without_creating_a_case() {
    let tmp = setup();
    let root = tmp.path();
    run(root, &example());
    let mut other = example();
    other["cards"][0]["proceeding_id"] = json!("other");
    run(root, &other);
    for id in [1, 2] {
        let path = root.join(format!("mail/{id}.txt"));
        replace(&path, "romashka11.first.demo", "?");
    }
    let report = run(root, &inbox());
    assert_eq!(report["cases"].as_array().unwrap().len(), 2);
    for case in report["cases"].as_array().unwrap() {
        assert_eq!(case["mail_count"], 0);
    }
    let review = &report["review"];
    assert_eq!(review[0]["choices"].as_array().unwrap().len(), 2);
    fs::write(root.join("mail/inbox.json"), "[]").unwrap();
    assert_eq!(run(root, &inbox())["review"], *review);
}

#[test]
fn pause_allows_attachments_and_defers_only_kad_downloads() {
    let tmp = setup();
    let root = tmp.path();
    let mut tick = example();
    run(root, &tick);
    tick["action"] = json!("schedule");
    tick["as_of"] = json!("2030-01-15T09:00:00Z");
    tick["cards"][0]["kad"] = json!({"confirmation_required": true});
    assert_eq!(run(root, &tick)["paused_since"], tick["as_of"]);
    let first = run(root, &inbox());
    assert_eq!(first["received"].as_array().unwrap().len(), 1);
    assert_eq!(first["calls"], json!(["Почта"]));
    assert!(first.to_string().contains("ATTACHMENT 2"));
    assert!(first["cases"][0]["documents"][0]["path"].is_null());
    tick["restore"] = tick["as_of"].clone();
    tick["as_of"] = json!("2030-01-15T11:00:00Z");
    tick["cards"] = example()["cards"].clone();
    run(root, &tick);
    let mut retry = inbox();
    retry["action"] = json!("mail_files");
    retry["as_of"] = json!("2030-01-15T11:05:00Z");
    let next = run(root, &retry);
    assert_eq!(next["received"], json!([]));
    assert_eq!(next["calls"], json!(["PDF"]));
}

#[test]
fn mail_only_retries_missing_original_without_a_card_request() {
    let tmp = setup();
    let root = tmp.path();
    let mut input = example();
    input["mode"] = json!("mail_only");
    run(root, &input);
    let first = run(root, &inbox());
    assert_eq!(first["received"].as_array().unwrap().len(), 1);
    assert_eq!(first["calls"], json!(["Почта", "PDF"]));
    assert!(first["cases"][0]["documents"][0]["error"].is_string());
    let path = root.join("mail/romashka11/a41");
    fs::create_dir_all(&path).unwrap();
    let pdf = sample::pdf("move");
    fs::write(path.join("move.pdf"), &pdf).unwrap();
    let mut retry = inbox();
    retry["action"] = json!("mail_files");
    retry["as_of"] = json!("2030-01-15T11:00:00Z");
    let next = run(root, &retry);
    assert_eq!(next["received"], json!([]));
    assert_eq!(next["calls"], json!(["PDF"]));
    let docs = &next["cases"][0]["documents"];
    assert_eq!(docs[0]["path"], docs[1]["path"]);
    let file = root.join("archive").join(docs[0]["path"].as_str().unwrap());
    assert_eq!(fs::read(file).unwrap(), pdf);
    assert_eq!(docs[0]["original_name"], "move.pdf");
    assert_eq!(docs[1]["original_name"], "order.pdf");
    assert_eq!(run(root, &retry)["calls"], json!([]));
}

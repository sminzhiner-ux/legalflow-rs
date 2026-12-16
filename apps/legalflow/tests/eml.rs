use serde_json::{Value, json};
use std::fs;
use std::path::Path;
use std::process::Command;

#[path = "common/sample.rs"]
mod sample;

#[path = "eml/variants.rs"]
mod variants;

#[path = "eml/boundaries.rs"]
mod boundaries;

#[path = "eml/chronology.rs"]
mod chronology;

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

fn only(root: &Path, uid: u32) {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/eml");
    let mail = root.join("mail");
    let name = format!("{uid}.eml");
    fs::copy(source.join(&name), mail.join(&name)).unwrap();
    let manifest = json!([{
        "uid":uid, "from":"guard@arbitr.ru", "dkim":"arbitr.ru",
        "received_at":"2030-01-15T09:01:00Z"
    }]);
    fs::write(mail.join("inbox.json"), manifest.to_string()).unwrap();
}

fn check_documents(root: &Path, one: &Value, two: &Value) {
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
    assert_eq!(report["mail_results"].as_array().unwrap().len(), 2);
    assert_eq!(report["mail_results"][0]["status"], "Полностью");
    assert_eq!(report["mail_results"][1]["status"], "Полностью");
    assert_eq!(report["review"], json!([]));
    assert_eq!(report["calls"], json!(["Почта", "PDF"]));
    check_documents(root, one, two);
    let messages = report["received"].as_array().unwrap();
    assert_eq!(messages.len(), 3);
    let files: Vec<_> = messages
        .iter()
        .flat_map(|m| m["files"].as_array().unwrap())
        .collect();
    assert_eq!(files.len(), 1);
    let file = files[0].as_str().unwrap();
    assert!(file.contains("DTSTART:20300130T080000Z"));
    assert!(file.contains("SEQUENCE:3"));
    for part in ["28.01.2030 11:00", "30.01.2030 11:00", "зал 7"] {
        assert!(report["received"].to_string().contains(part));
    }
    assert_eq!(one["filings"][0]["submission"], "2030-118");
    assert_eq!(one["filings"][0]["status"], "Документы приняты");
    assert_eq!(two["filings"], json!([]));
    assert_eq!(two["mode"], "mail_only");
    for line in report["mail_log"].as_array().unwrap() {
        assert!(!line.as_str().unwrap().ends_with(" 13"));
    }
    let repeat = run(root, &inbox());
    assert_eq!(repeat["received"], json!([]));
    assert_eq!(repeat["mail_results"], json!([]));
    assert_eq!(repeat["cases"], report["cases"]);
}

fn kad(root: &Path, cancel: bool, at: &str) -> Value {
    let mut input = first();
    input["action"] = json!("poll");
    input["query"] = json!("https://kad.arbitr.ru/Card/romashka11.first.demo");
    input["as_of"] = json!(at);
    let rows = input["cards"][0]["kad"]["events"].as_array_mut().unwrap();
    let mut event = rows.last().unwrap().clone();
    event["id"] = json!("a41");
    event["date"] = json!("2030-01-14");
    event["hearing"]["order"] = json!(3);
    event["hearing"]["decision"]["local"] = json!("2030-01-30T11:00:00");
    rows.push(event.clone());
    if cancel {
        event["id"] = json!("a42");
        event["title"] = json!("Определение об отмене");
        event["date"] = json!("2030-01-15");
        event["hearing"]["order"] = json!(4);
        event["hearing"]["decision"] = json!({"kind":"cancelled"});
        rows.push(event);
    }
    run(root, &input)
}

fn another_copy(root: &Path) -> Value {
    let mail = root.join("mail");
    let manifest = fs::read_to_string(mail.join("inbox.json")).unwrap();
    let mut rows: Vec<Value> = serde_json::from_str(&manifest).unwrap();
    let mut copy = rows[0].clone();
    copy["uid"] = json!(51);
    copy["received_at"] = json!("2030-01-15T12:01:00Z");
    rows.push(copy);
    fs::copy(mail.join("11.eml"), mail.join("51.eml")).unwrap();
    fs::write(mail.join("inbox.json"), json!(rows).to_string()).unwrap();
    let mut input = inbox();
    input["as_of"] = json!("2030-01-15T12:05:00Z");
    run(root, &input)
}

#[test]
fn full_digest_and_kad_share_one_move_in_both_orders_including_a_new_mail_uid() {
    for mail_first in [false, true] {
        let tmp = setup();
        let root = tmp.path();
        let initial = run(root, &first());
        let (mail, card) = if mail_first {
            let mail = run(root, &inbox());
            (mail, kad(root, false, "2030-01-15T11:00:00Z"))
        } else {
            let card = kad(root, false, "2030-01-15T09:00:00Z");
            (run(root, &inbox()), card)
        };
        let row = &mail["mail_results"][0]["accepted"][0];
        assert_eq!(row["event"], "a41");
        if mail_first {
            assert_eq!(row["result"], "Добавлено");
        } else {
            assert_eq!(row["result"], "Уже известно из КАД");
        }
        let messages: Vec<_> = [&mail, &card]
            .into_iter()
            .flat_map(|r| r["received"].as_array().unwrap())
            .collect();
        assert_eq!(messages.len(), 3);
        let files: Vec<_> = messages
            .iter()
            .flat_map(|m| m["files"].as_array().unwrap())
            .collect();
        assert_eq!(files.len(), 1);
        let uid = initial["received"][0]["files"][0]
            .as_str()
            .unwrap()
            .lines()
            .find(|s| s.starts_with("UID:"))
            .unwrap();
        let file = files[0].as_str().unwrap();
        assert!(file.contains(uid) && file.contains("SEQUENCE:3"));
        assert!(file.contains("DTSTART:20300130T080000Z"));
        let repeated = another_copy(root);
        assert_eq!(repeated["received"], json!([]));
        assert_eq!(repeated["review"], json!([]));
        let case = &repeated["cases"][0];
        assert_eq!(case["mail_count"], 2);
        let sources = case["mail_events"][0]["sources"].as_array().unwrap();
        assert_eq!(sources.len(), 2);
        assert_eq!(sources[0]["source"], "Почта");
        assert_eq!(sources[1]["source"], "КАД");
        let docs = case["documents"].as_array().unwrap();
        assert_eq!(docs.len(), 4);
        assert_eq!(docs[0]["path"], docs[2]["path"]);
        assert_eq!(docs[1]["path"], docs[3]["path"]);
    }
}

#[test]
fn a_late_digest_keeps_cancellation_and_a_repeat_keeps_manual_correction() {
    use legalflow_storage::Store;

    for cancelled in [false, true] {
        let tmp = setup();
        let root = tmp.path();
        run(root, &first());
        only(root, 11);
        let db = root.join("db");
        let id = serde_json::from_value(json!({
            "case_id":"romashka11","proceeding_id":"first","court_id":"demo",
            "hearing_id":"session","number":"Д-011/2030","court":"Учебный суд Москвы"
        }))
        .unwrap();
        if cancelled {
            kad(root, true, "2030-01-15T09:00:00Z");
        }
        let report = run(root, &inbox());
        assert_eq!(report["review"], json!([]));
        if cancelled {
            assert_eq!(report["received"].as_array().unwrap().len(), 2);
            for message in report["received"].as_array().unwrap() {
                assert_eq!(message["files"], json!([]));
            }
        } else {
            let edit = serde_json::from_value(json!({
                "act_id":"a41", "edited_at":"2030-01-15T10:30:00Z", "author":"Юрист",
                "action":{"kind":"manual", "local":"2030-01-30T12:30:00"}
            }))
            .unwrap();
            Store::open(&db).unwrap().record(&id, 1, &edit).unwrap();
        }
        assert_eq!(another_copy(root)["received"], json!([]));
        let history = Store::read_only(&db).unwrap().load(&id).unwrap();
        let now = "2030-01-15T12:10:00Z".parse().unwrap();
        let file = history.hearing().calendar(now);
        if cancelled {
            assert!(file.is_none());
            assert_eq!(
                history.hearing().status(),
                legalflow_hearings::Status::Cancelled
            );
        } else {
            assert!(file.unwrap().contains("DTSTART:20300130T093000Z"));
        }
    }
}

use super::{example, fs, movement, run, setup};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdout, Command, Stdio};

struct Service(Child, BufReader<ChildStdout>);

impl Service {
    fn start(root: &Path, input: &Value) -> Self {
        Self::with_mail(root, input, "mail")
    }

    fn with_mail(root: &Path, input: &Value, mail: &str) -> Self {
        fs::write(root.join("source"), input.to_string()).unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_legalflow"))
            .current_dir(root)
            .env("TZ", "Pacific/Honolulu")
            .args([
                "service",
                "source",
                "--db",
                "db",
                "--mail-dir",
                mail,
                "--clock-stdin",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let out = BufReader::new(child.stdout.take().unwrap());
        Self(child, out)
    }

    fn at(&mut self, time: &str) -> Value {
        writeln!(self.0.stdin.as_mut().unwrap(), "{time}").unwrap();
        let mut line = String::new();
        self.1.read_line(&mut line).unwrap();
        assert!(!line.is_empty(), "Служба не выдала отчёт за {time}");
        serde_json::from_str(&line).unwrap()
    }

    fn stop(mut self) {
        writeln!(self.0.stdin.as_mut().unwrap(), "stop").unwrap();
        assert!(self.0.wait().unwrap().success());
    }
}

#[test]
fn service_catches_up_once_after_shutdown_and_keeps_running() {
    let tmp = setup();
    let root = tmp.path();
    let first = run(root, &example());
    let input = movement(false, "2030-01-15T06:00:00Z");
    let mut service = Service::start(root, &input);
    let catch_up = service.at("2030-01-15T15:00:00+03:00");
    assert_eq!(catch_up["calls"], json!([first["link"]]));
    assert_eq!(catch_up["cases"][0]["mail_count"], 1);
    let plan = catch_up["cases"][0]["plan"].as_array().unwrap();
    assert_eq!(plan.len(), 1);
    assert_eq!(plan[0]["start"], "2030-01-30T08:00:00Z");
    let messages = catch_up["received"].as_array().unwrap();
    assert_eq!(messages.len(), 1);
    let files = messages[0]["files"].as_array().unwrap();
    assert_eq!(files.len(), 1);
    let file = files[0].as_str().unwrap();
    assert!(file.contains("DTSTART:20300130T080000Z"));
    assert!(!file.contains("DTSTART:20300128"));
    service.stop();

    let mut service = Service::start(root, &input);
    for time in ["15:05", "17:59"] {
        let report = service.at(&format!("2030-01-15T{time}:00+03:00"));
        assert_eq!(report["calls"], json!([]));
        assert_eq!(report["received"], json!([]));
        assert_eq!(report["next_round"], "2030-01-15T15:00:00Z");
    }
    let evening = service.at("2030-01-15T18:00:00+03:00");
    assert_eq!(evening["calls"], json!([first["link"]]));
    assert_eq!(evening["received"], json!([]));
    service.stop();
}

#[test]
fn clock_boundaries_and_multiple_missed_rounds() {
    let tmp = setup();
    let root = tmp.path();
    let input = example();
    let first = run(root, &input);
    let mut service = Service::start(root, &input);
    for (at, due) in [
        ("2030-01-15T11:59:59+03:00", false),
        ("2030-01-15T12:00:00+03:00", true),
        ("2030-01-15T09:00:00Z", false),
        ("2030-01-15T18:00:00+03:00", true),
        ("2030-01-16T00:00:00+03:00", false),
        ("2030-01-16T06:29:59+03:00", false),
        ("2030-01-16T06:30:00+03:00", true),
        ("2030-01-20T12:00:00+03:00", true),
    ] {
        let report = service.at(at);
        let calls = if due {
            json!([first["link"]])
        } else {
            json!([])
        };
        assert_eq!(report["calls"], calls, "{at}");
    }
    service.stop();
}

#[test]
fn temporary_outage_waits_ten_minutes_but_mail_arrives() {
    let tmp = setup();
    let root = tmp.path();
    let input = example();
    let first = run(root, &input);
    let mut down = input.clone();
    down["cards"][0]["kad"]["retry_after_503"] = json!(600);
    let mut service = Service::start(root, &down);
    let pause = service.at("2030-01-15T09:00:00Z");
    assert_eq!(pause["recovery"]["retry_at"], "2030-01-15T09:10:00Z");
    fs::write(root.join("source"), input.to_string()).unwrap();
    let mail = service.at("2030-01-15T09:09:00Z");
    assert_eq!(mail["calls"], json!([]));
    assert_eq!(mail["cases"][0]["mail_count"], 1);
    assert_eq!(mail["cases"][0]["gap"]["from"], first["kad_success"]);
    let done = service.at("2030-01-15T09:10:00Z");
    assert_eq!(done["calls"], json!([first["link"]]));
    assert!(done["paused_since"].is_null());
    service.stop();
}

#[test]
fn failed_card_does_not_hide_other_cases_or_enable_monitoring() {
    let tmp = setup();
    let root = tmp.path();
    let mut input = example();
    input["mode"] = json!("mail_only");
    let mail = run(root, &input);
    let mut links = Vec::new();
    for key in ["alpha", "beta", "view"] {
        let mut card = example();
        card["cards"][0]["proceeding_id"] = json!(key);
        if key == "view" {
            card["mode"] = Value::Null;
        }
        let saved = run(root, &card);
        if key != "view" {
            links.push(saved["link"].clone());
        }
        input["cards"]
            .as_array_mut()
            .unwrap()
            .push(card["cards"][0].clone());
    }
    input["cards"][1]["kad"]["error"] = json!("нет ответа");
    let mut service = Service::start(root, &input);
    let report = service.at("2030-01-15T12:00:00Z");
    assert_eq!(report["calls"], json!(links));
    let cases = report["cases"].as_array().unwrap();
    assert_eq!(cases.len(), 3);
    assert_eq!(cases[0]["gap"]["from"], "2030-01-15T06:00:00Z");
    assert_eq!(cases[0]["mail_success"], "2030-01-15T12:00:00Z");
    assert!(cases[0]["warning"].as_str().unwrap().contains("нет ответа"));
    assert!(cases[1]["gap"].is_null());
    assert_eq!(cases[2]["link"], mail["link"]);
    assert_eq!(cases[2]["mail_count"], 1);
    assert_eq!(service.at("2030-01-15T12:01:00Z")["calls"], json!([]));
    service.stop();
}

#[test]
fn third_card_pauses_eleven_across_restart_until_explicit_recheck() {
    let tmp = setup();
    let root = tmp.path();
    let target = run(root, &example());
    let mut input = movement(false, "2030-01-15T06:00:00Z");
    for i in 0..12 {
        let mut other = example();
        let prefix = if i < 2 { "a" } else { "z" };
        other["cards"][0]["proceeding_id"] = json!(format!("{prefix}{i}"));
        run(root, &other);
        input["cards"]
            .as_array_mut()
            .unwrap()
            .push(other["cards"][0].clone());
    }
    let mut blocked = input.clone();
    blocked["cards"][0]["kad"]["confirmation_required"] = json!(true);
    let mut service = Service::start(root, &blocked);
    let pause = service.at("2030-01-15T09:00:00Z");
    assert_eq!(pause["calls"][2], target["link"]);
    assert_eq!(pause["recovery"]["remaining"], 11);
    assert_eq!(pause["received"].as_array().unwrap().len(), 1);
    service.0.kill().unwrap();
    service.0.wait().unwrap();

    let mut service = Service::start(root, &input);
    let mail = service.at("2030-01-15T09:04:00Z");
    assert_eq!(mail["calls"], json!([]));
    assert_eq!(mail["recovery"]["remaining"], 11);
    assert_eq!(mail["received"].as_array().unwrap().len(), 1);
    assert_eq!(mail["received"][0]["files"].as_array().unwrap().len(), 1);
    assert_eq!(mail["service_delivery"].as_array().unwrap().len(), 1);
    let done = service.at("2030-01-15T09:05:00Z restore 2030-01-15T09:00:00Z");
    assert_eq!(done["calls"][0], target["link"]);
    assert_eq!(done["calls"].as_array().unwrap().len(), 11);
    assert!(done["paused_since"].is_null());
    assert_eq!(done["received"], json!([]));
    service.stop();
}

pub(super) fn info(root: &Path) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_legalflow"))
        .args(["service-info", "--db"])
        .arg(root.join("db"))
        .output()
        .unwrap();
    assert!(output.status.success());
    serde_json::from_slice(&output.stdout).unwrap()
}

fn check_queue(root: &Path, text: bool, files: usize, uncertain: bool) {
    assert_eq!(
        info(root),
        json!({
            "пауза_кад":null, "чат":null, "неизвестная_доставка":uncertain,
            "автоматическая_доставка":{
                "есть_задания_на_текст":text,
                "файлы_заседаний":files, "файлы_поручений":0
            }
        })
    );
}

#[test]
fn delivery_retry_respects_current_rights_and_an_unknown_result_is_final() {
    for reply in ["rejected", "text_lost", "file_rejected"] {
        let tmp = setup();
        let root = tmp.path();
        run(root, &example());
        let mut input = movement(false, "2030-01-15T06:00:00Z");
        input["reply"] = json!(reply);
        let mut service = Service::start(root, &input);
        let first = service.at("2030-01-15T12:00:00Z");
        assert_eq!(
            first["cases"][0]["plan"][0]["start"],
            "2030-01-30T08:00:00Z"
        );
        let pending = || {
            check_queue(
                root,
                reply == "rejected",
                usize::from(reply == "file_rejected"),
                reply == "text_lost",
            );
        };
        pending();
        input["reply"] = json!("accepted");
        fs::write(root.join("source"), input.to_string()).unwrap();
        let mut db = legalflow_storage::Store::open(&root.join("db")).unwrap();
        let policy = |db: &mut legalflow_storage::Store, access: bool| {
            let mut chat = input["chat"].clone();
            chat["access"] = json!(access);
            let tx = db.case_session().unwrap();
            tx.set_demo_access(&chat.to_string()).unwrap();
            tx.finish().unwrap();
        };
        policy(&mut db, false);
        let denied = service.at("2030-01-15T12:01:00Z");
        assert!(denied["cases"].is_null() && denied["received"].is_null());
        pending();
        policy(&mut db, true);
        let retry = service.at("2030-01-15T12:02:00Z");
        let messages = retry["received"].as_array().unwrap();
        if reply == "text_lost" {
            assert!(messages.is_empty());
        } else {
            assert_eq!(messages.len(), 1);
            assert_eq!(messages[0]["files"].as_array().unwrap().len(), 1);
            assert_eq!(messages[0]["text"] == "", reply == "file_rejected");
        }
        assert_eq!(service.at("2030-01-15T12:03:00Z")["received"], json!([]));
        service.stop();
        check_queue(root, false, 0, reply == "text_lost");
    }
}

fn cancel_by_mail(root: &Path) {
    let path = root.join("mail/2.txt");
    super::replace(&path, "a41", "a42");
    super::replace(&path, "об отложении", "об отмене");
    super::replace(
        &path,
        "3 | 30.01.2030 11:00 | Europe/Moscow | зал 7",
        "4 | отменено",
    );
}

#[test]
fn cancellation_before_delayed_answer_prevents_the_old_file() {
    let tmp = setup();
    let root = tmp.path();
    run(root, &example());
    let mut input = movement(false, "2030-01-15T06:00:00Z");
    input["delay_text"] = json!(true);
    let mut service = Service::start(root, &input);
    let sent = service.at("2030-01-15T09:00:00Z");
    assert_eq!(sent["waiting_text"], 1);
    assert_eq!(sent["received"][0]["files"], json!([]));
    cancel_by_mail(root);
    input["delay_text"] = json!(false);
    fs::write(root.join("source"), input.to_string()).unwrap();
    let cancelled = service.at("2030-01-15T09:05:00Z");
    assert_eq!(cancelled["cases"][0]["plan"], json!([]));
    assert_eq!(cancelled["received"].as_array().unwrap().len(), 1);
    assert_eq!(cancelled["received"][0]["files"], json!([]));
    service.stop();
    let mut service = Service::start(root, &input);
    let after = service.at("2030-01-15T09:06:00Z");
    assert_eq!(after["cases"][0]["plan"], json!([]));
    assert_eq!(after["received"], json!([]));
    service.stop();
}

#[test]
fn system_clock_starts_without_input_and_excludes_a_second_process() {
    let tmp = setup();
    let root = tmp.path();
    fs::write(root.join("source"), example().to_string()).unwrap();
    fs::write(root.join("mail/inbox.json"), "[]").unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_legalflow"));
    cmd.current_dir(root)
        .args(["service", "source", "--db", "db", "--mail-dir", "mail"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped());
    let mut child = cmd.spawn().unwrap();
    let mut out = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    out.read_line(&mut line).unwrap();
    let report: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(report["calls"], json!([]));
    assert!(report["next_round"].is_string());
    let second = cmd.arg("--clock-stdin").output().unwrap();
    assert!(!second.status.success());
    Service(child, out).stop();
    assert!(cmd.output().unwrap().status.success());
}

#[test]
fn missing_mail_directory_does_not_block_catch_up_or_delivery() {
    let tmp = setup();
    let root = tmp.path();
    run(root, &example());
    let input = movement(false, "2030-01-15T06:00:00Z");
    let mut service = Service::with_mail(root, &input, "offline/mail");
    let report = service.at("2030-01-15T12:00:00Z");
    assert_eq!(report["calls"].as_array().unwrap().len(), 1);
    assert_eq!(report["received"][0]["files"].as_array().unwrap().len(), 1);
    assert!(report["warning"].is_string());
    fs::create_dir(root.join("offline")).unwrap();
    fs::rename(root.join("mail"), root.join("offline/mail")).unwrap();
    let mut supplied = input.clone();
    supplied["batch"] = json!([100, 0]);
    fs::write(root.join("source"), supplied.to_string()).unwrap();
    let after = service.at("2030-01-15T12:01:00Z");
    assert_eq!(after["cases"][0]["mail_count"], 1);
    assert!(after["cases"][0]["documents"][1]["path"].is_string());
    assert_eq!(after["received"], json!([]));
    service.stop();
}

#[test]
fn unavailable_policy_keeps_intake_private_and_preserves_the_cancellation() {
    check_private_intake(false);
    check_private_intake(true);
}

fn check_private_intake(by_mail: bool) {
    let tmp = setup();
    let root = tmp.path();
    let input = example();
    run(root, &input);
    let mut service = Service::start(root, &input);
    let mut db = legalflow_storage::Store::open(&root.join("db")).unwrap();
    let tx = db.case_session().unwrap();
    tx.set_demo_access("недоступно").unwrap();
    tx.finish().unwrap();
    if by_mail {
        cancel_by_mail(root);
    }
    let cards = movement(!by_mail, "2030-01-15T06:00:00Z");
    fs::write(root.join("source"), cards.to_string()).unwrap();
    let hidden = service.at("2030-01-15T12:00:00Z");
    assert!(hidden["cases"].is_null() && hidden["received"].is_null());
    let tx = db.case_session().unwrap();
    assert_eq!(tx.mail_receipts().unwrap().len(), 2);
    tx.finish().unwrap();
    let history = db.load(&super::identity()).unwrap();
    assert_eq!(
        history.hearing().status(),
        legalflow_hearings::Status::Cancelled
    );
    let tx = db.case_session().unwrap();
    tx.set_demo_access(&input["chat"].to_string()).unwrap();
    tx.finish().unwrap();
    let shown = service.at("2030-01-15T12:01:00Z");
    assert_eq!(shown["cases"][0]["mail_success"], "2030-01-15T12:01:00Z");
    assert_eq!(shown["received"].as_array().unwrap().len(), 1);
    assert_eq!(shown["received"][0]["files"], json!([]));
    service.stop();
}

use serde_json::{Value, json};
use std::fs;
use std::path::Path;
use std::process::Command;

#[path = "inbox/links.rs"]
mod links;
#[path = "inbox/pdf.rs"]
mod pdf;
#[path = "common/sample.rs"]
mod sample;
#[path = "inbox/service.rs"]
mod service;
#[path = "inbox/telegram.rs"]
mod telegram;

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
    } else if request["action"] == "schedule" && request["cards"].is_null() {
        cmd.arg("--kad-pages").arg(root.join("mail"));
    } else if request["cards"].is_null() && request["action"] != "documents" {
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
fn a_version_ten_card_can_finish_its_queued_attachment_after_upgrade() {
    use legalflow_storage::Store;

    let tmp = setup();
    let root = tmp.path();
    let archive = root.join("archive").canonicalize().unwrap();
    let mut card: Value =
        serde_json::from_str(include_str!("../../../examples/mail-v10.json")).unwrap();
    assert!(card.get("filings").is_none());
    card["archive"]["directory"] = json!(archive);
    let key = "https://kad.arbitr.ru/Card/romashka11.first.demo";
    {
        let mut db = Store::open(&root.join("db")).unwrap();
        let tx = db.case_session().unwrap();
        tx.put(key, &card.to_string()).unwrap();
        // Так помечается прежний журнал при переходе на версию 16.
        tx.bind_mailbox("demo").unwrap();
        tx.record_mail(2, None).unwrap();
        tx.finish().unwrap();
    }
    let mut retry = inbox();
    retry["action"] = json!("mail_files");
    retry["as_of"] = json!("2030-01-15T11:00:00Z");
    let report = run(root, &retry);
    let case = &report["cases"][0];
    assert_eq!(case["mail_count"], 1);
    assert_eq!(case["filings"], json!([]));
    assert_eq!(case["documents"][0]["uid"], 2);
    assert_eq!(report["received"], json!([]));
    let path = case["documents"][0]["path"].as_str().unwrap();
    assert_eq!(fs::read(archive.join(path)).unwrap(), sample::pdf("move"));
    let repeat = run(root, &retry);
    assert_eq!(repeat["cases"], report["cases"]);
    assert_eq!(repeat["mail_log"], json!([]));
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
        &root.join("mail/2.headers"),
        "guard@arbitr.ru",
        "attacker@example.org",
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
    fs::remove_file(root.join("mail/inbox.json")).unwrap();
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

fn kad_move(root: &Path, cancel: bool) -> Value {
    kad_move_at(root, cancel, "2030-01-15T09:00:00Z")
}

fn kad_move_at(root: &Path, cancel: bool, at: &str) -> Value {
    run(root, &movement(cancel, at))
}

fn movement(cancel: bool, at: &str) -> Value {
    let mut input = example();
    input["action"] = json!("poll");
    input["query"] = json!("https://kad.arbitr.ru/Card/romashka11.first.demo");
    input["as_of"] = json!(at);
    let rows = input["cards"][0]["kad"]["events"].as_array_mut().unwrap();
    let mut moved = rows.last().unwrap().clone();
    moved["id"] = json!("a41");
    moved["date"] = json!("2030-01-14");
    moved["hearing"]["order"] = json!(3);
    moved["hearing"]["decision"]["local"] = json!("2030-01-30T11:00:00");
    rows.push(moved.clone());
    if cancel {
        moved["id"] = json!("a42");
        moved["title"] = json!("Определение об отмене");
        moved["hearing"]["order"] = json!(4);
        moved["hearing"]["decision"] = json!({"kind":"cancelled"});
        rows.push(moved);
    }
    input
}

fn identity() -> legalflow_hearings::Identity {
    serde_json::from_value(json!({
        "case_id":"romashka11","proceeding_id":"first","court_id":"demo",
        "hearing_id":"session","number":"Д-011/2030","court":"Учебный суд Москвы"
    }))
    .unwrap()
}

#[test]
fn late_copy_does_not_reopen_a_cancelled_date_or_replace_a_manual_edit() {
    use legalflow_storage::Store;

    for cancel in [false, true] {
        let tmp = setup();
        let root = tmp.path();
        run(root, &example());
        kad_move(root, cancel);
        let db = root.join("db");
        let id = identity();
        if !cancel {
            let mut store = Store::open(&db).unwrap();
            let edit = serde_json::from_value(json!({
                "act_id":"a41", "edited_at":"2030-01-15T09:30:00Z", "author":"Юрист",
                "action":{"kind":"manual", "local":"2030-01-30T12:30:00"}
            }))
            .unwrap();
            store.record(&id, 1, &edit).unwrap();
        }
        let report = run(root, &inbox());
        assert_eq!(report["cases"][0]["mail_count"], 1);
        let mut store = Store::read_only(&db).unwrap();
        let history = store.load(&id).unwrap();
        let now = "2030-01-15T12:00:00Z".parse().unwrap();
        let file = history.hearing().calendar(now);
        if cancel {
            assert!(file.is_none());
            assert_eq!(report["received"], json!([]));
        } else {
            // Новый источник не видел правки. Сохраняем ручное значение до
            // сверки, как и для остальных новых расхождений по решению 009.
            assert!(file.is_none());
            let chosen = history.hearing().selected().unwrap();
            assert!(chosen.label().contains("30.01.2030 12:30"));
        }
    }
}

#[test]
fn different_bytes_with_the_same_name_are_preserved() {
    let tmp = setup();
    let root = tmp.path();
    run(root, &example());
    replace(&root.join("mail/1.txt"), "move.pdf", "order.pdf");
    let link = root.join("mail/romashka11/a41");
    fs::create_dir_all(&link).unwrap();
    fs::write(link.join("order.pdf"), sample::pdf("marked")).unwrap();
    let first = run(root, &inbox());
    let docs = &first["cases"][0]["documents"];
    assert_ne!(docs[0]["path"], docs[1]["path"]);
    for (i, mark) in ["marked", "move"].iter().enumerate() {
        let file = root.join("archive").join(docs[i]["path"].as_str().unwrap());
        assert_eq!(fs::read(file).unwrap(), sample::pdf(mark));
    }
}

#[test]
fn wrong_court_parties_and_event_links_cannot_change_the_calendar() {
    for (before, after) in [
        ("Учебный суд Москвы", "Другой суд"),
        ("истец", "ответчик"),
        ("romashka11.first.demo", "romashka11.other.demo"),
        ("14.01.2030", "13.01.2030"),
    ] {
        let tmp = setup();
        let root = tmp.path();
        run(root, &example());
        kad_move(root, false);
        for id in [1, 2] {
            replace(&root.join(format!("mail/{id}.txt")), before, after);
        }
        let report = run(root, &inbox());
        assert_eq!(report["review"].as_array().unwrap().len(), 2);
        assert_eq!(report["cases"][0]["mail_count"], 0);
        assert_eq!(report["received"], json!([]));
    }
}

#[test]
fn conflicting_letters_never_choose_the_first_time() {
    for id in [1, 2] {
        let tmp = setup();
        let root = tmp.path();
        run(root, &example());
        replace(&root.join(format!("mail/{id}.txt")), "11:00", "12:00");
        let first = run(root, &inbox());
        assert_eq!(first["received"].as_array().unwrap().len(), 1);
        assert_eq!(first["received"][0]["files"], json!([]));
        let text = first["received"][0]["text"].as_str().unwrap();
        assert!(text.contains("11:00") && text.contains("12:00"), "{text}");
        assert_eq!(run(root, &inbox())["received"], json!([]));
    }
}

#[test]
fn malformed_letter_does_not_hide_a_good_one() {
    let tmp = setup();
    let root = tmp.path();
    run(root, &example());
    replace(&root.join("mail/1.txt"), "зал 7", "");
    let report = run(root, &inbox());
    assert_eq!(report["review"].as_array().unwrap().len(), 1);
    assert_eq!(report["received"].as_array().unwrap().len(), 1);
    assert_eq!(report["cases"][0]["mail_count"], 1);
}

#[test]
fn incomplete_read_keeps_the_move_and_marks_the_gap_until_recovery() {
    let tmp = setup();
    let root = tmp.path();
    run(root, &example());
    let body = root.join("mail/2.txt");
    let text = fs::read(&body).unwrap();
    fs::remove_file(&body).unwrap();
    let first = run(root, &inbox());
    assert_eq!(first["received"].as_array().unwrap().len(), 1);
    assert!(first["cases"][0]["mail_success"].is_null());
    assert!(first["cases"][0]["warning"].is_string());
    fs::write(body, text).unwrap();
    let mut retry = inbox();
    retry["as_of"] = json!("2030-01-15T11:00:00Z");
    let next = run(root, &retry);
    assert_eq!(next["received"], json!([]));
    assert_eq!(next["cases"][0]["mail_success"], retry["as_of"]);
    assert_eq!(next["cases"][0]["documents"].as_array().unwrap().len(), 2);
}

#[test]
fn refused_url_parameters_never_reach_the_review_or_database() {
    let tmp = setup();
    let root = tmp.path();
    run(root, &example());
    replace(
        &root.join("mail/1.txt"),
        "move.pdf",
        "move.pdf?private-example",
    );
    for _ in 0..2 {
        let report = run(root, &inbox());
        assert_eq!(report["review"].as_array().unwrap().len(), 1);
        assert!(!report.to_string().contains("private-example"));
    }
    let bytes = fs::read(root.join("db")).unwrap();
    assert!(!String::from_utf8_lossy(&bytes).contains("private-example"));
}

#[test]
fn mailbox_cannot_be_used_as_the_archive() {
    let tmp = setup();
    let root = tmp.path();
    let request = root.join("input.json");
    fs::write(&request, example().to_string()).unwrap();
    let setup = Command::new(env!("CARGO_BIN_EXE_legalflow"))
        .arg("case")
        .arg(request)
        .arg("--db")
        .arg(root.join("db"))
        .arg("--case-dir")
        .arg(root.join("mail"))
        .output()
        .unwrap();
    assert!(setup.status.success());
    let result = run(root, &inbox());
    assert!(result["warning"].is_string());
    assert!(result["mail_log"].is_null());
    assert!(!root.join("mail/03 Суд").exists());
}

#[test]
fn failed_download_lock_does_not_hide_an_accepted_move() {
    let tmp = setup();
    let root = tmp.path();
    run(root, &example());
    let lock = root.join("db.pdf-lock");
    fs::create_dir(&lock).unwrap();
    let first = run(root, &inbox());
    assert_eq!(first["received"].as_array().unwrap().len(), 1);
    assert!(first["cases"][0]["archive_error"].is_string());
    fs::remove_dir(lock).unwrap();
    assert_eq!(run(root, &inbox())["received"], json!([]));
}

#[test]
fn incomplete_hearing_details_in_mail_cannot_block_a_later_cancellation() {
    let tmp = setup();
    let root = tmp.path();
    run(root, &example());
    for uid in [1, 2] {
        replace(
            &root.join(format!("mail/{uid}.txt")),
            "Заседание: session | 3 | 30.01.2030 11:00 | Europe/Moscow | зал 7\n",
            "",
        );
    }
    run(root, &inbox());
    let result = kad_move(root, true);
    assert_eq!(result["kad_count"], 42);
    assert_eq!(result["received"][0]["files"], json!([]));
}

#[test]
fn another_copy_after_manual_correction_keeps_the_calendar() {
    use legalflow_storage::Store;

    let tmp = setup();
    let root = tmp.path();
    run(root, &example());
    let mut first = inbox();
    first["as_of"] = json!("2030-01-15T09:01:00Z");
    run(root, &first);
    let id = identity();
    let db = root.join("db");
    let mut store = Store::open(&db).unwrap();
    let edit = serde_json::from_value(json!({
        "act_id":"a41", "edited_at":"2030-01-15T09:01:30Z", "author":"Юрист",
        "action":{"kind":"manual", "local":"2030-01-30T12:30:00"}
    }))
    .unwrap();
    store.record(&id, 1, &edit).unwrap();
    drop(store);
    let next = run(root, &inbox());
    assert_eq!(next["received"], json!([]));
    let history = Store::read_only(&db).unwrap().load(&id).unwrap();
    let now = "2030-01-15T12:00:00Z".parse().unwrap();
    let file = history.hearing().calendar(now).unwrap();
    assert!(file.contains("DTSTART:20300130T093000Z"));
}

#[test]
fn one_guard_digest_has_two_cases_and_several_independent_records() {
    let tmp = setup();
    let root = tmp.path();
    run(root, &example());
    let mut second = example();
    let number = json!("Д-012/2030");
    second["query"] = number.clone();
    second["cards"][0]["number"] = number;
    second["cards"][0]["case_id"] = json!("second");
    run(root, &second);
    let mut form = inbox();
    form["as_of"] = json!("2030-01-15T09:01:00Z");
    fs::write(
        root.join("mail/1.headers"),
        "From: guard@arbitr.ru\nSubject: Обновления в картотеке арбитражных дел\nContent-Type: text/html; charset=utf-8\nContent-Transfer-Encoding: 8bit\n",
    )
    .unwrap();
    let body = r#"<html><body>
        <h2>Новая информация по делу <a href="https://kad.arbitr.ru/Card/romashka11.first.demo">Д-011/2030</a></h2>
        <p>Суд: Учебный суд Москвы</p><p>Первая инстанция</p>
        <p>Истцы</p><p>ООО «Ромашка»</p>
        <p>Ответчики</p><p>ООО «Учебный покупатель»</p>
        <p>Определение от 14.01.2030</p>
        <a href="https://kad.arbitr.ru/PdfDocument/romashka11/a41/move.pdf">Об отложении</a>
        <p>Заседание: session | 3 | 30.01.2030 11:00 | Europe/Moscow | зал 7</p>
        <p>Решение от 15.01.2030</p>
        <a href="https://kad.arbitr.ru/PdfDocument/romashka11/a42/decision.pdf">Взыскать долг</a>
        <h2>Новая информация по делу <a href="https://kad.arbitr.ru/Card/second.first.demo">Д-012/2030</a></h2>
        <p>Суд: Учебный суд Москвы</p><p>Первая инстанция</p>
        <p>Истцы</p><p>ООО «Ромашка»</p>
        <p>Ответчики</p><p>ООО «Учебный покупатель»</p>
        <p>Решение от 14.01.2030</p>
        <a href="https://kad.arbitr.ru/PdfDocument/second/a41/decision.pdf">Взыскать долг</a>
        </body></html>"#;
    fs::write(root.join("mail/1.txt"), body).unwrap();
    let report = run(root, &form);
    assert_eq!(report["received"].as_array().unwrap().len(), 3);
    assert_eq!(report["cases"][0]["mail_count"], 2);
    assert_eq!(report["cases"][1]["mail_count"], 1);
    assert_eq!(report["review"], json!([]));
    assert_eq!(run(root, &form)["received"], json!([]));
}

#[test]
fn server_signature_is_required_even_for_a_matching_from_header() {
    let tmp = setup();
    let root = tmp.path();
    run(root, &example());
    replace(
        &root.join("mail/inbox.json"),
        "\"dkim\": \"arbitr.ru\"",
        "\"dkim\": \"other.invalid\"",
    );
    let result = run(root, &inbox());
    assert_eq!(result["review"].as_array().unwrap().len(), 2);
    assert_eq!(result["received"], json!([]));
    assert!(!result.to_string().contains("BODY "));
    assert!(!result.to_string().contains("ATTACHMENT "));
}

#[test]
fn filing_status_from_the_same_address_is_not_a_court_decision() {
    let tmp = setup();
    let root = tmp.path();
    run(root, &example());
    for uid in [1, 2] {
        let headers = "From: Мой арбитр <guard@arbitr.ru>\nSubject: Отправлено Д-011/2030\nContent-Type: text/plain; charset=utf-8\n";
        fs::write(root.join(format!("mail/{uid}.headers")), headers).unwrap();
    }
    let report = run(root, &inbox());
    assert_eq!(report["cases"][0]["mail_count"], 0);
    assert_eq!(report["received"], json!([]));
    assert!(!report.to_string().contains("BODY "));
}

#[test]
fn digest_with_a_query_inside_an_identifier_does_not_store_the_query() {
    let tmp = setup();
    let root = tmp.path();
    run(root, &example());
    let mut form = inbox();
    form["as_of"] = json!("2030-01-15T09:01:00Z");
    fs::write(
        root.join("mail/1.headers"),
        "From: guard@arbitr.ru\nSubject: Обновления в картотеке арбитражных дел\nContent-Type: text/html; charset=utf-8\nContent-Transfer-Encoding: 8bit\n",
    )
    .unwrap();
    fs::write(
        root.join("mail/1.txt"),
        r#"<html><body>
        <h2>Новая информация по делу <a href="https://kad.arbitr.ru/Card/romashka11.first.demo">Д-011/2030</a></h2>
        <p>Суд: Учебный суд Москвы</p><p>Первая инстанция</p>
        <p>Истцы</p><p>ООО «Ромашка»</p>
        <p>Ответчики</p><p>ООО «Учебный покупатель»</p>
        <p>Определение от 14.01.2030</p>
        <a href="https://kad.arbitr.ru/PdfDocument/romashka11/a41?private-example/move.pdf">Об отложении</a>
        </body></html>"#,
    )
    .unwrap();
    for uid in [1, 2] {
        let file = |ext: &str| root.join(format!("mail/{uid}.{ext}"));
        if uid == 2 {
            fs::copy(root.join("mail/1.headers"), file("headers")).unwrap();
            fs::copy(root.join("mail/1.txt"), file("txt")).unwrap();
            replace(
                &file("txt"),
                "romashka11/a41?private-example",
                "romashka11?download=/private-example",
            );
            form["as_of"] = json!("2030-01-15T10:01:00Z");
        }
        let report = run(root, &form);
        assert_eq!(report["review"].as_array().unwrap().len(), uid);
        assert_eq!(report["calls"], json!(["Почта"]));
        assert!(!report.to_string().contains("private-example"));
    }
    let bytes = fs::read(root.join("db")).unwrap();
    assert!(!String::from_utf8_lossy(&bytes).contains("private-example"));
}

#[test]
fn an_act_without_a_date_and_its_full_copy_give_one_message_in_either_order() {
    for uid in [1, 2] {
        let tmp = setup();
        let root = tmp.path();
        run(root, &example());
        replace(
            &root.join(format!("mail/{uid}.txt")),
            "Заседание: session | 3 | 30.01.2030 11:00 | Europe/Moscow | зал 7\n",
            "",
        );
        let report = run(root, &inbox());
        assert_eq!(report["received"].as_array().unwrap().len(), 1);
        assert_eq!(report["received"][0]["files"].as_array().unwrap().len(), 1);
    }
}

#[test]
fn later_cancellation_survives_a_disputed_order_when_mail_arrived_first() {
    let tmp = setup();
    let root = tmp.path();
    run(root, &example());
    for uid in [1, 2] {
        let file = root.join(format!("mail/{uid}.txt"));
        replace(&file, "session | 3", "session | 2");
    }
    run(root, &inbox());
    let next = kad_move(root, true);
    assert_eq!(next["kad_count"], 42);
    let last = next["received"].as_array().unwrap().last().unwrap();
    assert_eq!(last["files"], json!([]));
    assert_eq!(kad_move(root, true)["received"], json!([]));
}

#[test]
fn a_cancellation_or_a_refusal_with_a_new_date_requires_review() {
    let tmp = setup();
    let root = tmp.path();
    run(root, &example());
    replace(
        &root.join("mail/1.txt"),
        "об отложении",
        "об отмене судебного заседания",
    );
    replace(
        &root.join("mail/2.txt"),
        "об отложении",
        "об отказе в отложении",
    );
    let report = run(root, &inbox());
    assert_eq!(report["review"].as_array().unwrap().len(), 2);
    assert_eq!(report["received"], json!([]));
    assert_eq!(report["calls"], json!(["Почта"]));
}

#[test]
fn a_higher_disputed_position_cannot_keep_a_calendar_after_cancellation() {
    let cases = [(true, true), (true, false), (false, true), (false, false)];
    for (mail_first, cancel) in cases {
        let tmp = setup();
        let root = tmp.path();
        run(root, &example());
        for uid in [1, 2] {
            let file = root.join(format!("mail/{uid}.txt"));
            replace(&file, "session | 3", "session | 5");
        }
        let next = if mail_first {
            run(root, &inbox());
            kad_move(root, cancel)
        } else {
            kad_move(root, cancel);
            run(root, &inbox())
        };
        assert_eq!(next["received"].as_array().unwrap().len(), 1);
        let notice = &next["received"][0];
        assert!(notice["text"].as_str().unwrap().contains("сверк"));
        assert_eq!(notice["files"], json!([]));
        assert_eq!(kad_move(root, cancel)["received"], json!([]));
        assert_eq!(run(root, &inbox())["received"], json!([]));
        if !cancel {
            let at = "2030-01-15T12:00:00Z";
            let later = kad_move_at(root, true, at);
            assert_eq!(later["kad_count"], 42);
            for message in later["received"].as_array().unwrap() {
                assert_eq!(message["files"], json!([]));
            }
            assert_eq!(kad_move_at(root, true, at)["received"], json!([]));
        }
        let mut db = legalflow_storage::Store::read_only(&root.join("db")).unwrap();
        let history = db.load(&identity()).unwrap();
        let now = "2030-01-15T12:00:00Z".parse().unwrap();
        assert!(history.hearing().calendar(now).is_none());
    }
}

#[test]
fn partial_read_cannot_hide_a_delayed_cancellation() {
    let tmp = setup();
    let root = tmp.path();
    run(root, &example());
    let file = root.join("mail/2.txt");
    let body = fs::read_to_string(&file)
        .unwrap()
        .replace("a41", "a42")
        .replace("об отложении", "об отмене")
        .replace(
            "3 | 30.01.2030 11:00 | Europe/Moscow | зал 7",
            "4 | отменено",
        );
    fs::remove_file(&file).unwrap();
    run(root, &inbox());
    fs::write(file, body).unwrap();
    let mut retry = inbox();
    retry["as_of"] = json!("2030-01-15T09:45:00Z");
    let late = run(root, &retry);
    retry["as_of"] = json!("2030-01-15T11:00:00Z");
    let last = run(root, &retry);
    let count = |v: &Value| v["received"].as_array().unwrap().len();
    let total = count(&late) + count(&last);
    assert_eq!(total, 1);
    let mut db = legalflow_storage::Store::read_only(&root.join("db")).unwrap();
    let history = db.load(&identity()).unwrap();
    assert_eq!(
        history.hearing().status(),
        legalflow_hearings::Status::Cancelled
    );
}

#[test]
fn missing_folder_rule_does_not_hide_a_known_hearing() {
    let tmp = setup();
    let root = tmp.path();
    let mut input = example();
    input["cards"][0]["stage"] = json!("Обособленный спор");
    run(root, &input);
    for uid in [1, 2] {
        let file = root.join(format!("mail/{uid}.txt"));
        replace(&file, "Первая инстанция", "Обособленный спор");
    }
    let report = run(root, &inbox());
    assert_eq!(report["received"].as_array().unwrap().len(), 1);
    assert!(report["cases"][0]["documents"][0]["error"].is_string());
}

use super::{
    CHANGE, PUBLIC, SNAPSHOT, SOURCE, changed, control, file, pages, request, run, schedule,
};
use serde_json::{Value, json};
use std::fs;
use std::path::Path;

use crate::sample::pdf;

fn linked(html: &str, event: &str, name: &str) -> String {
    let id = SNAPSHOT.trim_end_matches(".html");
    let before = format!(r#"data-id="{event}" "#);
    let (head, rest) = html.split_once(&before).unwrap();
    let link = format!(r#"<a href="/PdfDocument/{id}/{event}/{name}">PDF</a>"#);
    format!(
        "{head}{before}{}",
        rest.replacen("</div>", &format!("{link}</div>"), 1)
    )
}

fn task(link: &Value, action: &str) -> Value {
    let mut query = request();
    query["action"] = json!(action);
    query["query"] = link.clone();
    query["as_of"] = json!("2030-01-15T15:05:00Z");
    query
}

fn saved(dir: &Path, doc: &Value) -> Vec<u8> {
    fs::read(dir.join("Дело").join(doc["path"].as_str().unwrap())).unwrap()
}

fn source(dir: &Path, event: &str, name: &str) -> std::path::PathBuf {
    let target = dir.join(SNAPSHOT.trim_end_matches(".html")).join(event);
    fs::create_dir_all(&target).unwrap();
    target.join(name)
}

#[test]
#[ignore = "Отдельный шаг GitHub Actions с Chromium"]
fn background_archive_recovers_only_gaps_and_never_repeats_the_move() {
    let tmp = pages();
    let dir = tmp.path();
    let acts = dir.join("Дело/03 Суд/03 Первая инстанция повторно/Судебные акты");
    fs::create_dir_all(&acts).unwrap();
    let path = dir.join(SNAPSHOT);
    fs::write(&path, linked(SOURCE, "a40", "initial.pdf")).unwrap();
    let mut preview = request();
    preview["query"] = json!(PUBLIC);
    assert_eq!(run(dir, &preview)["kad_count"], 40);
    assert_eq!(fs::read_dir(&acts).unwrap().count(), 0);
    let initial = control(dir, PUBLIC);
    assert!(file(&initial).contains("DTSTART:20300128T080000Z"));
    let docs = task(&initial["link"], "documents");
    let missing = run(dir, &docs);
    assert!(missing["documents"][0]["error"].is_string());
    // Занята только очередь PDF. До её освобождения должны вернуться
    // и сам перенос, и повторный обход с добавленной ссылкой.
    let busy = fs::File::open(dir.join("db.pdf-lock")).unwrap();
    busy.lock().unwrap();
    let html = linked(&changed(), "a40", "initial.pdf");
    fs::write(&path, &html).unwrap();
    let noon = run(dir, &schedule("2030-01-15T09:00:00Z"));
    assert!(file(&noon).contains("DTSTART:20300130T080000Z"));
    assert!(html.contains(CHANGE));
    let original = source(dir, "a41", "move.pdf");
    fs::write(&original, pdf("move")).unwrap();
    fs::write(&path, linked(&html, "a41", "move.pdf")).unwrap();
    let late = run(dir, &schedule("2030-01-15T15:00:00Z"));
    assert_eq!(late["received"], json!([]));
    assert_eq!(fs::read_dir(&acts).unwrap().count(), 0);
    drop(busy);
    let started = std::time::Instant::now();
    while fs::read_dir(&acts).unwrap().count() == 0 {
        assert!(started.elapsed().as_secs() < 10, "Загрузка не началась");
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    let result = run(dir, &docs);
    let doc = &result["documents"][1];
    assert_eq!(doc["event"], "again:a41");
    assert_eq!(doc["published"], "2030-01-15");
    assert_eq!(doc["original_name"], "move.pdf");
    assert_eq!(doc["sha256"].as_str().unwrap().len(), 64);
    assert_eq!(saved(dir, doc), pdf("move"));
    assert_eq!(fs::read_dir(&acts).unwrap().count(), 1);
    fs::remove_file(&original).unwrap();
    fs::write(source(dir, "a40", "initial.pdf"), pdf("old")).unwrap();
    let retry = run(dir, &docs);
    assert_eq!(retry["documents"][1], *doc);
    assert_eq!(saved(dir, &retry["documents"][0]), pdf("old"));
    assert_eq!(retry["received"], json!([]));
    assert_eq!(retry["confirmed"].as_array().unwrap().len(), 2);
    assert_eq!(fs::read_dir(&acts).unwrap().count(), 2);
    let edited = dir.join("Дело").join(doc["path"].as_str().unwrap());
    fs::write(&edited, pdf("manual")).unwrap();
    fs::write(&original, pdf("replacement")).unwrap();
    let changed = run(dir, &docs);
    let gap = &changed["documents"][1];
    assert!(gap["error"].is_string());
    assert_eq!(gap["sha256"], doc["sha256"]);
    assert_eq!(fs::read(edited).unwrap(), pdf("manual"));
}

#[test]
#[ignore = "Отдельный шаг GitHub Actions с Chromium"]
fn stop_drops_pending_requests_without_erasing_saved_originals() {
    let tmp = pages();
    let dir = tmp.path();
    fs::create_dir(dir.join("Дело")).unwrap();
    let acts = SOURCE.replace(">Документ<", ">Решение<");
    let html = linked(&linked(&acts, "a1", "one.pdf"), "a3", "one.pdf");
    fs::write(dir.join(SNAPSHOT), html).unwrap();
    fs::write(source(dir, "a1", "one.pdf"), pdf("one")).unwrap();
    let link = &control(dir, PUBLIC)["link"];
    let docs = task(link, "documents");
    let first = run(dir, &docs);
    let files = first["documents"].as_array().unwrap();
    let done = files.iter().find(|d| d["path"].is_string()).unwrap();
    assert_eq!(saved(dir, done), pdf("one"));
    assert!(
        done["path"]
            .as_str()
            .unwrap()
            .contains("01 Первая инстанция")
    );
    run(dir, &task(link, "stop"));
    fs::write(source(dir, "a3", "one.pdf"), pdf("two")).unwrap();
    let stopped = run(dir, &docs);
    assert_eq!(stopped["mode"], "mail_only");
    assert_eq!(stopped["calls"], json!([]));
    assert_eq!(saved(dir, done), pdf("one"));
    assert!(!dir.join("Дело/03 Суд/02 Апелляция").exists());
}

#[test]
#[ignore = "Отдельный шаг GitHub Actions с Chromium"]
fn renamed_pdf_keeps_both_sources_and_ignores_filings() {
    let tmp = pages();
    let dir = tmp.path();
    fs::create_dir(dir.join("Дело")).unwrap();
    let name = "first.pdf";
    let html = linked(&linked(SOURCE, "a40", name), "a1", "pleading.pdf");
    let path = dir.join(SNAPSHOT);
    fs::write(&path, &html).unwrap();
    fs::write(source(dir, "a40", name), pdf("one")).unwrap();
    let initial = control(dir, PUBLIC);
    let docs = task(&initial["link"], "documents");
    let first = run(dir, &docs);
    assert_eq!(first["documents"].as_array().unwrap().len(), 1);
    fs::write(source(dir, "a40", "renamed.pdf"), pdf("one")).unwrap();
    fs::write(&path, html.replace(name, "renamed.pdf")).unwrap();
    let noon = run(dir, &schedule("2030-01-15T09:00:00Z"));
    assert_eq!(noon["received"], json!([]));
    let after = run(dir, &docs);
    let records = after["documents"].as_array().unwrap();
    assert_eq!(records.len(), 2);
    assert_ne!(records[0]["source"], records[1]["source"]);
    assert_eq!(records[0]["path"], records[1]["path"]);
    assert_eq!(saved(dir, &records[1]), pdf("one"));
    let file = dir.join("Дело").join(records[1]["path"].as_str().unwrap());
    assert_eq!(fs::read_dir(file.parent().unwrap()).unwrap().count(), 1);
}

#[test]
#[ignore = "Отдельный шаг GitHub Actions с Chromium"]
fn visible_challenge_instead_of_pdf_stops_the_batch_and_another_case() {
    for prompt in [
        "Введите <b>текст</b>\nс картинки",
        "<form action='/challenge'>Проверка</form>",
        "<iframe src='/captcha'></iframe>",
    ] {
        confirm_instead_of_pdf(prompt);
    }
}

fn confirm_instead_of_pdf(prompt: &str) {
    let tmp = pages();
    let dir = tmp.path();
    let acts = SOURCE.replace(">Документ<", ">Решение<");
    let html = linked(&linked(&acts, "a40", "one.pdf"), "a3", "two.pdf");
    fs::write(dir.join(SNAPSHOT), html).unwrap();
    fs::create_dir(dir.join("Дело")).unwrap();
    fs::write(source(dir, "a40", "one.pdf"), pdf("one")).unwrap();
    let reply = source(dir, "a3", "two.pdf");
    fs::write(&reply, format!("<div hidden>{prompt}</div>")).unwrap();
    let case = control(dir, PUBLIC);
    let link = &case["link"];
    let docs = task(link, "documents");
    let started = std::time::Instant::now();
    while !dir.join("db.pdf-lock").exists() {
        assert!(started.elapsed().as_secs() < 10);
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    let first = run(dir, &docs);
    assert!(first["paused_since"].is_null());
    assert_eq!(saved(dir, &first["documents"][0]), pdf("one"));
    let relative = first["documents"][0]["path"].as_str().unwrap();
    let missing = dir.join("Дело").join(relative);
    fs::remove_file(&missing).unwrap();
    fs::write(&reply, format!("<div>{prompt}</div>")).unwrap();
    let paused = run(dir, &docs);
    assert!(paused["paused_since"].is_string());
    assert_eq!(paused["calls"], json!(["PDF"]));
    assert_eq!(paused["received"].as_array().unwrap().len(), 1);
    assert!(!missing.exists());
    let mut preview = request();
    preview["query"] = json!(super::super::OTHER);
    let other = run(dir, &preview);
    assert_eq!(other["calls"], json!([]));
    assert_eq!(other["received"], json!([]));
}

#[test]
#[ignore = "Отдельный шаг GitHub Actions с Chromium"]
fn late_original_of_a_cancelled_hearing_does_not_send_a_new_invitation() {
    let tmp = pages();
    let dir = tmp.path();
    fs::create_dir(dir.join("Дело")).unwrap();
    let path = dir.join(SNAPSHOT);
    fs::write(&path, SOURCE).unwrap();
    let initial = control(dir, PUBLIC);
    assert!(file(&initial).contains("DTSTART:20300128T080000Z"));
    let notice = CHANGE.replace("Об отложении", "Об отмене");
    let cancel = notice.replace(
        "Судебное заседание 30.01.2030 в 11:00, зал 7",
        "Судебное заседание отменено",
    );
    let html = changed().replace(CHANGE, &cancel);
    fs::write(&path, &html).unwrap();
    let noon = run(dir, &schedule("2030-01-15T09:00:00Z"));
    let history = &noon["cases"][0]["confirmed"];
    assert_eq!(noon["received"][0]["files"], json!([]));
    assert_eq!(history.as_array().unwrap().len(), 2);
    fs::write(source(dir, "a40", "old.pdf"), pdf("old")).unwrap();
    fs::write(&path, linked(&html, "a40", "old.pdf")).unwrap();
    let evening = run(dir, &schedule("2030-01-15T15:00:00Z"));
    assert_eq!(evening["received"], json!([]));
    let result = run(dir, &task(&initial["link"], "documents"));
    assert_eq!(saved(dir, &result["documents"][0]), pdf("old"));
    assert_eq!(result["confirmed"], *history);
    assert_eq!(result["received"], json!([]));
}

#[test]
#[ignore = "Отдельный шаг GitHub Actions с Chromium"]
fn mail_and_card_in_either_order_share_the_repeated_instance_and_original() {
    exercise_mail(false);
}

#[test]
#[ignore = "Отдельный шаг GitHub Actions с Chromium"]
fn whole_mail_and_card_use_the_same_hearing_without_private_keys() {
    exercise_mail(true);
}

fn exercise_mail(whole: bool) {
    for mail_first in [false, true] {
        let tmp = pages();
        let dir = tmp.path();
        fs::create_dir(dir.join("Дело")).unwrap();
        let path = dir.join(SNAPSHOT);
        fs::write(&path, SOURCE).unwrap();
        let initial = control(dir, PUBLIC);
        let form: Value =
            serde_json::from_str(include_str!("../../../../../examples/inbox.json")).unwrap();
        let server = dir.join("mail");
        fs::create_dir(&server).unwrap();
        let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
        if whole {
            let raw = fs::read_to_string(examples.join("eml/17.eml")).unwrap();
            let adapted = raw.replace("romashka11", SNAPSHOT.trim_end_matches(".html"));
            fs::write(server.join("17.eml"), adapted).unwrap();
            let index = json!([{
                "uid":17,"from":"guard@arbitr.ru","dkim":"arbitr.ru",
                "received_at":"2030-01-15T09:01:00Z"
            }]);
            fs::write(server.join("inbox.json"), index.to_string()).unwrap();
        } else {
            let mail = examples.join("mail");
            for name in ["inbox.json", "1.headers", "2.headers", "1.txt", "2.txt"] {
                let body = fs::read_to_string(mail.join(name)).unwrap();
                let adapted = body
                    .replace("romashka11", SNAPSHOT.trim_end_matches(".html"))
                    .replace("Акт: a41", "Акт: again:a41")
                    .replace("session | 3", "again_session | 2");
                fs::write(server.join(name), adapted).unwrap();
            }
            fs::write(server.join("2.pdf"), pdf("move")).unwrap();
        }
        fs::write(source(&server, "a41", "move.pdf"), pdf("move")).unwrap();
        fs::write(source(dir, "a41", "from-card.pdf"), pdf("move")).unwrap();
        fs::write(path, linked(&changed(), "a41", "from-card.pdf")).unwrap();
        let at = if mail_first {
            "2030-01-15T15:00:00Z"
        } else {
            "2030-01-15T09:00:00Z"
        };
        let kad = schedule(at);
        let (first, second) = if mail_first {
            (&form, &kad)
        } else {
            (&kad, &form)
        };
        let moved = run(dir, first);
        assert!(file(&moved).contains("DTSTART:20300130T080000Z"));
        assert!(file(&moved).contains("SEQUENCE:2"));
        let uid = file(&initial)
            .lines()
            .find(|s| s.starts_with("UID:"))
            .unwrap();
        assert!(file(&moved).contains(uid));
        let docs = task(&initial["link"], "documents");
        run(dir, &docs);
        assert_eq!(run(dir, second)["received"], json!([]));
        assert_eq!(run(dir, &form)["received"], json!([]));
        let result = run(dir, &docs);
        assert_eq!(result["mail_count"], 1);
        assert_eq!(result["kad_count"], 41);
        let sources = result["mail_events"][0]["sources"].as_array().unwrap();
        assert_eq!(sources.len(), 2);
        let entries = result["documents"].as_array().unwrap();
        assert_eq!(entries.len(), if whole { 2 } else { 3 });
        for entry in entries {
            assert_eq!(entry["event"], "again:a41");
            assert_eq!(entry["folder"], "03 Первая инстанция повторно");
            assert_eq!(entry["path"], entries[0]["path"]);
            assert_eq!(saved(dir, entry), pdf("move"));
        }
        let folder = dir.join("Дело/03 Суд/03 Первая инстанция повторно");
        assert_eq!(fs::read_dir(folder).unwrap().count(), 1);
        assert_eq!(result["confirmed"].as_array().unwrap().len(), 2);
    }
}

#[test]
#[ignore = "Отдельный шаг GitHub Actions с Chromium"]
fn mail_only_uses_the_selected_instance_and_rejects_wrong_session_keys() {
    for (section, session, valid) in [
        ("again", "again_session", true),
        ("old", "again_session", false),
        ("again", "session", false),
    ] {
        let tmp = pages();
        let dir = tmp.path();
        fs::create_dir(dir.join("Дело")).unwrap();
        fs::write(dir.join(SNAPSHOT), SOURCE).unwrap();
        let mut open = request();
        open["query"] = json!(PUBLIC);
        open["client"] = json!("seller");
        open["mode"] = json!("mail_only");
        run(dir, &open);
        let server = dir.join("mail");
        fs::create_dir(&server).unwrap();
        let mail = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/mail");
        for name in ["inbox.json", "1.headers", "2.headers", "1.txt", "2.txt"] {
            let body = fs::read_to_string(mail.join(name)).unwrap();
            let adapted = body
                .replace("romashka11", SNAPSHOT.trim_end_matches(".html"))
                .replace("Акт: a41", &format!("Акт: {section}:a41"))
                .replace("session | 3", &format!("{session} | 2"));
            fs::write(server.join(name), adapted).unwrap();
        }
        fs::write(server.join("2.pdf"), pdf("move")).unwrap();
        let form: Value =
            serde_json::from_str(include_str!("../../../../../examples/inbox.json")).unwrap();
        if valid {
            let reply = source(&server, "a41", "move.pdf");
            fs::write(reply, "<form id='captcha'>Проверка</form>").unwrap();
        }
        let report = run(dir, &form);
        if valid {
            let mut mail = report.clone();
            let messages = mail["received"].as_array_mut().unwrap();
            assert_eq!(messages.len(), 2);
            messages.retain(|m| m["files"] != json!([]));
            assert!(file(&mail).contains("DTSTART:20300130T080000Z"));
            let doc = &report["cases"][0]["documents"][1];
            assert_eq!(doc["folder"], "03 Первая инстанция повторно");
            assert_eq!(saved(dir, doc), pdf("move"));
            assert_eq!(report["calls"], json!(["Почта", "PDF"]));
            let mut retry = schedule("2030-01-15T16:00:00Z");
            retry["restore"] = report["cases"][0]["paused_since"].clone();
            fs::write(source(dir, "a41", "move.pdf"), pdf("move")).unwrap();
            let done = run(dir, &retry);
            assert_eq!(done["calls"], json!(["PDF"]));
            assert!(done["paused_since"].is_null());
            assert_eq!(done["cases"], json!([]));
            assert_eq!(done["received"], json!([]));
        } else {
            assert_eq!(report["received"], json!([]));
            assert_eq!(report["review"].as_array().unwrap().len(), 2);
        }
    }
}

#[test]
#[ignore = "Отдельный шаг GitHub Actions с Chromium"]
fn only_the_order_for_the_selected_repeated_instance_corrects_its_card() {
    let tmp = pages();
    let dir = tmp.path();
    fs::create_dir(dir.join("Дело")).unwrap();
    let path = dir.join(SNAPSHOT);
    let card = changed().replace("30.01.2030 в 11:00", "30.01.2030 в 10:00");
    fs::write(&path, linked(&card, "a41", "move.pdf")).unwrap();
    let pdf = include_bytes!("../../../../../examples/pdf-study/romashka.pdf");
    fs::write(source(dir, "a41", "move.pdf"), pdf).unwrap();
    let initial = control(dir, PUBLIC);
    assert!(file(&initial).contains("DTSTART:20300130T070000Z"));
    let docs = task(&initial["link"], "documents");
    let result = run(dir, &docs);
    let document = &result["documents"][0];
    assert_eq!(saved(dir, document), pdf);
    assert_eq!(document["event"], "again:a41");
    assert_eq!(document["pdf"]["hearing"], "again_session");
    assert_eq!(document["pdf"]["findings"][0]["page"], 2);
    assert_eq!(result["plan"][0]["start"], "2030-01-30T08:00:00Z");
    assert!(file(&result).contains("DTSTART:20300130T080000Z"));
    assert_eq!(run(dir, &docs)["received"], json!([]));
    assert_eq!(control(dir, PUBLIC)["plan"], result["plan"]);
}

#[test]
#[ignore = "Отдельный шаг GitHub Actions с Chromium"]
fn a_returned_archive_copy_cannot_prove_access_to_kad() {
    let tmp = pages();
    let dir = tmp.path();
    fs::create_dir(dir.join("Дело")).unwrap();
    let html = linked(SOURCE, "a40", "one.pdf");
    fs::write(dir.join(SNAPSHOT), html).unwrap();
    let source = source(dir, "a40", "one.pdf");
    fs::write(&source, pdf("one")).unwrap();
    let link = &control(dir, PUBLIC)["link"];
    let docs = task(link, "documents");
    let saved = run(dir, &docs);
    let path = saved["documents"][0]["path"].as_str().unwrap();
    let path = dir.join("Дело").join(path);
    fs::remove_file(&path).unwrap();
    fs::write(&source, "<form id='captcha'>Проверка</form>").unwrap();
    let pause = run(dir, &docs);
    assert!(pause["paused_since"].is_string());
    fs::write(&path, pdf("one")).unwrap();
    assert_eq!(run(dir, &docs)["calls"], json!([]));
    let mut check = schedule("2030-01-15T15:06:00Z");
    check["restore"] = pause["paused_since"].clone();
    let denied = run(dir, &check);
    assert_eq!(denied["calls"], json!(["PDF"]));
    assert_eq!(denied["paused_since"], pause["paused_since"]);
    fs::write(&source, pdf("one")).unwrap();
    check["as_of"] = json!("2030-01-15T15:07:00Z");
    let done = run(dir, &check);
    assert_eq!(done["calls"], json!(["PDF", link]));
    assert!(done["paused_since"].is_null());
    assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
}

#[test]
#[ignore = "Отдельный шаг GitHub Actions с Chromium"]
fn stopped_case_allows_one_manual_pdf_probe_without_archiving_or_resuming_control() {
    let tmp = pages();
    let dir = tmp.path();
    let other = &control(dir, super::super::FIRST)["link"];
    fs::create_dir(dir.join("Дело")).unwrap();
    fs::write(dir.join(SNAPSHOT), linked(SOURCE, "a40", "one.pdf")).unwrap();
    let reply = source(dir, "a40", "one.pdf");
    fs::write(&reply, "<form id='captcha'>Проверка</form>").unwrap();
    let link = &control(dir, PUBLIC)["link"];
    let docs = task(link, "documents");
    let pause = run(dir, &docs);
    assert!(pause["paused_since"].is_string());
    let stopped = run(dir, &task(link, "stop"));
    assert_eq!(stopped["mode"], "mail_only");

    let mut check = schedule("2030-01-15T15:06:00Z");
    assert_eq!(run(dir, &check)["calls"], json!([]));
    check["restore"] = json!("2030-01-15T03:29:00Z");
    assert_eq!(run(dir, &check)["calls"], json!([]));
    check["restore"] = pause["paused_since"].clone();
    check["query"] = other.clone();
    let denied = run(dir, &check);
    assert_eq!(denied["calls"], json!(["PDF"]));
    assert_eq!(denied["paused_since"], pause["paused_since"]);
    assert_eq!(denied["received"], json!([]));

    fs::write(&reply, b"%PDF-1.4\n").unwrap();
    check["as_of"] = json!("2030-01-15T15:06:30Z");
    let incomplete = run(dir, &check);
    assert_eq!(incomplete["calls"], json!(["PDF"]));
    assert_eq!(incomplete["paused_since"], pause["paused_since"]);
    fs::write(&reply, pdf("one")).unwrap();
    let next = schedule("2030-01-15T15:07:00Z");
    assert_eq!(run(dir, &next)["calls"], json!([]));
    check["as_of"] = next["as_of"].clone();
    let done = run(dir, &check);
    assert_eq!(done["calls"], json!(["PDF", other]));
    assert!(done["paused_since"].is_null());
    assert_eq!(done["received"], json!([]));
    assert_eq!(run(dir, &check)["calls"], json!([]));
    let mut inspect = docs;
    inspect["as_of"] = json!("2030-01-15T15:08:00Z");
    let after = run(dir, &inspect);
    assert_eq!(after["mode"], "mail_only");
    assert_eq!(after["calls"], json!([]));
    assert_eq!(after["documents"], stopped["documents"]);
    assert_eq!(after["kad_success"], stopped["kad_success"]);
    assert_eq!(after["confirmed"], stopped["confirmed"]);
    assert!(!dir.join("Дело/03 Суд").exists());
}

#[test]
#[ignore = "Отдельный шаг GitHub Actions с Chromium"]
fn service_retries_mail_pdf_before_checking_cards() {
    use std::io::Write;
    use std::process::{Command, Stdio};

    let tmp = pages();
    let dir = tmp.path();
    fs::create_dir(dir.join("Дело")).unwrap();
    let server = dir.join("mail");
    fs::create_dir(&server).unwrap();
    let mail = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/mail");
    for name in ["inbox.json", "1.headers", "2.headers", "1.txt", "2.txt"] {
        fs::copy(mail.join(name), server.join(name)).unwrap();
    }
    fs::write(server.join("2.pdf"), pdf("move")).unwrap();
    let path = server.join("romashka11/a41");
    fs::create_dir_all(&path).unwrap();
    let original = path.join("move.pdf");
    fs::write(&original, "<form id='captcha'>Проверка</form>").unwrap();
    let data = include_str!("../../../../../examples/case.json");
    run(dir, &serde_json::from_str(data).unwrap());
    fs::write(dir.join("source"), data).unwrap();
    let mut other: Value = serde_json::from_str(data).unwrap();
    other["mode"] = json!("mail_only");
    other["cards"][0]["proceeding_id"] = json!("second");
    fs::write(dir.join("other"), other.to_string()).unwrap();
    fs::create_dir(dir.join("archive")).unwrap();
    let opened = Command::new(env!("CARGO_BIN_EXE_legalflow"))
        .current_dir(dir)
        .args(["case", "other", "--db", "db"])
        .args(["--case-dir", "archive"])
        .output()
        .unwrap();
    let card: Value = serde_json::from_slice(&opened.stdout).unwrap();
    assert_eq!(card["archive_bound"], true);
    let start = |time: &str, root: &str| {
        let mut child = Command::new(env!("CARGO_BIN_EXE_legalflow"))
            .current_dir(dir)
            .args([
                "service",
                "source",
                "--db",
                "db",
                "--mail-dir",
                root,
                "--clock-stdin",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let sent = writeln!(child.stdin.take().unwrap(), "{time}");
        let output = child.wait_with_output().unwrap();
        if output.status.success() {
            sent.unwrap();
        }
        output
    };
    let tick = |time: &str| {
        let output = start(time, "mail");
        assert!(output.status.success(), "{output:?}");
        serde_json::from_slice::<Value>(&output.stdout).unwrap()
    };
    let pause = tick("2030-01-15T12:00:00Z");
    assert_eq!(pause["recovery"]["stage"], "PDF");
    let foreign = dir.join("archive/romashka11/a41");
    fs::create_dir_all(&foreign).unwrap();
    fs::write(foreign.join("move.pdf"), pdf("marked")).unwrap();
    let early = "2030-01-15T12:05:00Z restore 2030-01-15T12:00:00Z";
    // Указали папку другого дела вместо ящика. Служба отказывает ещё до
    // проверки паузы. С безопасным ящиком сверяем, что запрет сохранился.
    let rejected = start(early, "archive");
    assert!(!rejected.status.success() && rejected.stdout.is_empty());
    assert!(String::from_utf8_lossy(&rejected.stderr).contains("Не удалось запустить"));
    let denied = tick("2030-01-15T12:05:00Z");
    assert_eq!(denied["calls"], json!([]));
    assert_eq!(denied["paused_since"], pause["paused_since"]);
    assert!(denied["cases"][0]["documents"][0]["path"].is_null());
    fs::write(original, pdf("move")).unwrap();
    let evening = "2030-01-15T15:00:00Z restore 2030-01-15T12:00:00Z";
    let done = tick(evening);
    assert_eq!(done["calls"][0], "PDF");
    assert_eq!(done["calls"].as_array().unwrap().len(), 2);
    assert!(done["paused_since"].is_null());
    assert_eq!(done["received"], json!([]));
}

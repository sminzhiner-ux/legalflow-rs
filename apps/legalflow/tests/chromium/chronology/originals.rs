use super::{
    CHANGE, PUBLIC, SNAPSHOT, SOURCE, changed, control, file, pages, request, run, schedule,
};
use serde_json::{Value, json};
use std::fs;
use std::path::Path;

fn pdf(mark: &str) -> Vec<u8> {
    let mut text = format!("%PDF-1.4\n%{mark}\n");
    let mut table = String::from("xref\n0 4\n0000000000 65535 f \n");
    for (index, entry) in [
        "/Type /Catalog /Pages 2 0 R",
        "/Type /Pages /Count 1 /Kids [3 0 R]",
        "/Type /Page /Parent 2 0 R /MediaBox [0 0 100 100]",
    ]
    .iter()
    .enumerate()
    {
        table.push_str(&format!("{:010} 00000 n \n", text.len()));
        text.push_str(&format!("{} 0 obj\n<<{entry}>>\nendobj\n", index + 1));
    }
    let xref = text.len();
    format!("{text}{table}trailer\n<< /Size 4 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n")
        .into_bytes()
}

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

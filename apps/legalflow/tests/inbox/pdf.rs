//! Те же дело, письмо и определение. В уведомлениях оставляем только реквизиты.
use super::{example, identity, inbox, run, setup};
use legalflow_hearings::{Source, Status};
use legalflow_storage::Store;
use serde_json::{Value, json};
use std::fs;
use std::path::Path;

pub(super) const PDF: &[u8] = include_bytes!("../../../../examples/pdf-study/romashka.pdf");

fn attachment(root: &Path) {
    for n in [1, 2] {
        let path = root.join(format!("mail/{n}.txt"));
        let message = fs::read_to_string(&path).unwrap();
        let lines: Vec<_> = message
            .lines()
            .filter(|line| !line.starts_with("Заседание:"))
            .collect();
        fs::write(path, lines.join("\n")).unwrap();
    }
    fs::write(root.join("mail/2.pdf"), PDF).unwrap();
}

fn previous(root: &Path, time: &str) -> Value {
    run(root, &with_move(time))
}

pub(super) fn with_move(time: &str) -> Value {
    let mut input = example();
    let rows = input["cards"][0]["kad"]["events"].as_array_mut().unwrap();
    let mut moved = rows.last().unwrap().clone();
    moved["id"] = json!("a41");
    moved["date"] = json!("2030-01-14");
    moved["hearing"]["order"] = json!(3);
    moved["hearing"]["decision"]["local"] = json!(time);
    rows.push(moved);
    input
}

fn field<'a>(ics: &'a str, name: &str) -> &'a str {
    ics.lines().find_map(|s| s.strip_prefix(name)).unwrap()
}

fn export(root: &Path) -> Option<String> {
    let query = root.join("request.json");
    let request = json!({
        "as_of":"2030-01-15T12:00:00Z", "hearing":identity(), "reports":[]
    });
    fs::write(&query, request.to_string()).unwrap();
    let result = std::process::Command::new(env!("CARGO_BIN_EXE_legalflow"))
        .arg("calendar")
        .arg(query)
        .arg("--db")
        .arg(root.join("db"))
        .output()
        .unwrap();
    if result.status.success() {
        Some(String::from_utf8(result.stdout).unwrap())
    } else {
        assert!(result.stdout.is_empty());
        assert!(String::from_utf8_lossy(&result.stderr).contains("Файл не сформирован"));
        None
    }
}

#[test]
fn stored_order_corrects_kad_once_and_survives_restart() {
    let tmp = setup();
    let root = tmp.path();
    attachment(root);
    let first = previous(root, "2030-01-30T10:00:00");
    let old = first["received"][0]["files"][0].as_str().unwrap();
    assert_eq!(field(old, "DTSTART:"), "20300130T070000Z");
    assert_eq!(
        field(&export(root).unwrap(), "DTSTART:"),
        "20300130T070000Z"
    );
    let report = run(root, &inbox());
    let case = &report["cases"][0];
    let doc = &case["documents"][1];
    let path = root.join("archive").join(doc["path"].as_str().unwrap());
    assert_eq!(fs::read(path).unwrap(), PDF);
    assert_eq!(report["received"].as_array().unwrap().len(), 1);
    let message = &report["received"][0];
    let text = message["text"].as_str().unwrap();
    for part in ["10:00", "11:00", "по тексту определения", "стр. 2"] {
        assert!(text.contains(part), "{text}");
    }
    let new = message["files"][0].as_str().unwrap();
    assert_eq!(field(new, "UID:"), field(old, "UID:"));
    assert_eq!(field(new, "DTSTART:"), "20300130T080000Z");
    assert_eq!(field(new, "SEQUENCE:"), "4");
    let downloaded = export(root).unwrap();
    for key in ["DTSTART:", "UID:", "SEQUENCE:"] {
        assert_eq!(field(&downloaded, key), field(new, key));
    }
    let plan = case["plan"].as_array().unwrap();
    assert_eq!(plan.len(), 1);
    assert!(
        plan[0]["time"]
            .as_str()
            .unwrap()
            .contains("30.01.2030 11:00")
    );
    let fact = &doc["pdf"]["findings"][0];
    assert_eq!(fact["page"], 2);
    assert!(fact["quote"].as_str().unwrap().contains("Перенести"));
    assert_eq!(plan[0]["evidence"][0]["findings"][0], *fact);
    assert_eq!(plan[0]["evidence"][0]["path"], doc["path"]);
    let reopened = previous(root, "2030-01-30T10:00:00");
    assert_eq!(reopened["plan"], case["plan"]);
    assert_eq!(reopened["received"], json!([]));
    let repeat = run(root, &inbox());
    assert_eq!(repeat["received"], json!([]));
    assert_eq!(repeat["cases"][0]["plan"], case["plan"]);
}

#[test]
fn known_kad_time_remains_available_before_the_attachment_arrives() {
    let tmp = setup();
    let root = tmp.path();
    attachment(root);
    previous(root, "2030-01-30T10:00:00");
    let lock = fs::File::create(root.join("db.pdf-lock")).unwrap();
    lock.lock().unwrap();
    let view = run(root, &inbox());
    assert_eq!(view["received"], json!([]));
    assert_eq!(view["cases"][0]["plan"][0]["calendar"], true);
    let file = export(root).unwrap();
    assert_eq!(field(&file, "DTSTART:"), "20300130T070000Z");
    drop(lock);
    let updated = run(root, &inbox());
    assert_eq!(updated["received"].as_array().unwrap().len(), 1);
    let final_file = export(root).unwrap();
    assert_eq!(field(&final_file, "DTSTART:"), "20300130T080000Z");
}

#[test]
fn a_backdated_first_summary_cannot_offer_a_past_hearing() {
    let tmp = setup();
    let root = tmp.path();
    attachment(root);
    let mut input = example();
    input["mode"] = json!("mail_only");
    let opened = run(root, &input);
    let mut mail = inbox();
    mail["as_of"] = json!("2030-01-31T10:00:00Z");
    let accepted = run(root, &mail);
    let mut first = with_move("2030-01-30T10:00:00");
    first["action"] = json!("monitor");
    first["query"] = opened["link"].clone();
    first["as_of"] = json!("2030-01-29T10:00:00Z");
    let early = run(root, &first);
    assert_eq!(early["received"], json!([]));
    assert_eq!(early["confirmed"], accepted["cases"][0]["confirmed"]);
    assert!(early["warning"].as_str().unwrap().contains("более новые"));
    first["as_of"] = json!("2030-01-31T11:00:00Z");
    let current = run(root, &first);
    assert_eq!(current["plan"], json!([]));
    assert_eq!(current["received"][0]["files"], json!([]));
}

#[test]
fn same_time_keeps_quote_without_another_invitation() {
    let tmp = setup();
    let root = tmp.path();
    attachment(root);
    previous(root, "2030-01-30T11:00:00");
    let report = run(root, &inbox());
    assert_eq!(report["received"], json!([]));
    let case = &report["cases"][0];
    assert_eq!(case["documents"][1]["pdf"]["findings"][0]["page"], 2);
    assert_eq!(case["plan"].as_array().unwrap().len(), 1);
    assert_eq!(case["confirmed"].as_array().unwrap().len(), 1);
}

#[test]
fn continuation_comes_from_page_two_with_an_explicit_offset() {
    use legalflow_matching::pdf::Kind;

    let data = include_bytes!("../../../../examples/pdf-study/recess.pdf");
    let text = legalflow_pdf::read(data).unwrap();
    let [finding] = text.findings.as_slice() else {
        panic!("Нужно одно продолжение");
    };
    assert_eq!(finding.kind, Kind::Break);
    assert_eq!(finding.page, 2);
    assert_eq!(finding.day.unwrap().to_string(), "2030-01-30");
    assert_eq!(finding.at.unwrap().to_string(), "16:00:00");
    assert_eq!(finding.zone.as_deref(), Some("МСК+1"));
    assert_eq!(finding.room.as_deref(), Some("3.02"));
    let quote = finding
        .quote
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    assert_eq!(
        quote,
        concat!(
            "Объявить перерыв в судебном заседании. ",
            "Судебное заседание будет продолжено 30 января 2030 года в 16:00 (МСК+1) в зале 3.02."
        )
    );

    let tmp = setup();
    let root = tmp.path();
    attachment(root);
    fs::write(root.join("mail/2.pdf"), data).unwrap();
    let mut card = with_move("2030-01-30T10:00:00");
    let source = &mut card["cards"][0]["kad"]["events"][40]["hearing"]["decision"];
    source["zone"] = json!("Europe/Samara");
    source["room"] = Value::Null;
    run(root, &card);
    let result = run(root, &inbox());
    assert_eq!(result["cases"][0]["plan"].as_array().unwrap().len(), 1);
    let plan = &result["cases"][0]["plan"][0];
    assert_eq!(plan["start"], "2030-01-30T12:00:00Z");
    let facts = &plan["evidence"][0]["findings"];
    assert_eq!(facts.as_array().unwrap().len(), 1);
    assert_eq!(facts[0]["kind"], "break");
    assert_eq!(facts[0]["page"], 2);
    assert_eq!(facts[0]["quote"], finding.quote);
    assert_eq!(facts[0]["zone"], "МСК+1");
    assert_eq!(result["received"].as_array().unwrap().len(), 1);
    let message = &result["received"][0];
    let label = plan["time"].as_str().unwrap();
    for part in ["30.01.2030 16:00", "UTC+04:00", "15:00 МСК", "зал 3.02"] {
        assert!(label.contains(part), "{label}");
    }
    let text = message["text"].as_str().unwrap();
    assert!(text.contains(label) && text.contains("стр. 2"), "{text}");
    assert_eq!(message["files"].as_array().unwrap().len(), 1);
    let file = message["files"][0].as_str().unwrap();
    assert_eq!(field(file, "DTSTART:"), "20300130T120000Z");
    assert!(field(file, "LOCATION:").contains("зал 3.02"));
    let downloaded = export(root).unwrap();
    for key in ["DTSTART:", "LOCATION:", "UID:", "SEQUENCE:"] {
        assert_eq!(field(&downloaded, key), field(file, key));
    }
    assert_eq!(run(root, &inbox())["received"], json!([]));
}

#[test]
fn unreadable_attachment_points_to_the_preserved_original() {
    let tmp = setup();
    let root = tmp.path();
    previous(root, "2030-01-30T11:00:00");
    let report = run(root, &inbox());
    let doc = &report["cases"][0]["documents"][1];
    assert!(doc["path"].is_string());
    assert!(
        doc["pdf"]["warning"]
            .as_str()
            .unwrap()
            .contains("без текста")
    );
    assert!(doc["pdf"]["findings"].as_array().unwrap().is_empty());
    assert_eq!(report["received"], json!([]));
}

#[test]
fn delayed_pdf_cannot_revive_the_old_time() {
    let tmp = setup();
    let root = tmp.path();
    attachment(root);
    run(root, &example());
    super::kad_move(root, true);
    let report = run(root, &inbox());
    assert_eq!(report["received"], json!([]));
    let case = &report["cases"][0];
    assert_eq!(case["plan"], json!([]));
    assert_eq!(case["documents"][1]["pdf"]["hearing"], "session");
    let mut db = Store::read_only(&root.join("db")).unwrap();
    let history = db.load(&identity()).unwrap();
    let now = "2030-01-15T12:00:00Z".parse().unwrap();
    assert!(history.hearing().calendar(now).is_none());
    assert_eq!(history.hearing().status(), Status::Cancelled);
    assert!(export(root).is_none());
}

#[test]
fn second_session_on_the_same_day_is_not_moved_by_the_pdf() {
    let tmp = setup();
    let root = tmp.path();
    attachment(root);
    let mut input = with_move("2030-01-30T10:00:00");
    let other = &mut input["cards"][0]["kad"]["events"][38]["hearing"];
    other["id"] = json!("second");
    other["decision"]["local"] = json!("2030-01-30T10:00:00");
    let start = run(root, &input);
    assert_eq!(start["received"][0]["files"].as_array().unwrap().len(), 2);
    let result = run(root, &inbox());
    assert_eq!(result["received"].as_array().unwrap().len(), 1);
    let plan = result["cases"][0]["plan"].as_array().unwrap();
    assert_eq!(plan.len(), 2);
    assert_eq!(plan[0]["hearing"], "second");
    assert_eq!(plan[0]["start"], "2030-01-30T07:00:00Z");
    assert_eq!(plan[1]["hearing"], "session");
    assert_eq!(plan[1]["start"], "2030-01-30T08:00:00Z");
}

#[test]
fn a_new_pdf_cannot_overwrite_the_lawyers_time() {
    let tmp = setup();
    let root = tmp.path();
    attachment(root);
    previous(root, "2030-01-30T10:00:00");
    let edit = serde_json::from_value(json!({
        "act_id":"a41", "edited_at":"2030-01-15T09:30:00Z", "author":"Юрист",
        "action":{"kind":"manual", "local":"2030-01-30T12:30:00"}
    }))
    .unwrap();
    let path = root.join("db");
    Store::open(&path)
        .unwrap()
        .record(&identity(), 1, &edit)
        .unwrap();
    let result = run(root, &inbox());
    let review = &result["cases"][0]["hearing_review"][0];
    assert_eq!(review["calendar"], false);
    assert_eq!(review["evidence"][0]["findings"][0]["page"], 2);
    assert!(export(root).is_none());
    let history = Store::read_only(&path).unwrap().load(&identity()).unwrap();
    let slot = history.hearing().selected().unwrap();
    assert!(slot.label().contains("30.01.2030 12:30"));
}

#[test]
fn a_repeated_file_after_a_manual_edit_is_not_another_source_of_time() {
    let tmp = setup();
    let root = tmp.path();
    attachment(root);
    previous(root, "2030-01-30T10:00:00");
    let first = run(root, &inbox());
    assert_eq!(first["received"].as_array().unwrap().len(), 1);
    let db = root.join("db");
    let edit = serde_json::from_value(json!({
        "act_id":"a41", "edited_at":"2030-01-15T10:30:00Z", "author":"Юрист",
        "action":{"kind":"manual", "local":"2030-01-30T12:30:00"}
    }))
    .unwrap();
    Store::open(&db)
        .unwrap()
        .record(&identity(), 1, &edit)
        .unwrap();
    let link = root.join("mail/romashka11/a41");
    fs::create_dir_all(&link).unwrap();
    fs::write(link.join("move.pdf"), PDF).unwrap();
    let mut retry = inbox();
    retry["action"] = json!("mail_files");
    retry["as_of"] = json!("2030-01-15T11:00:00Z");
    let repeat = run(root, &retry);
    assert_eq!(repeat["received"], json!([]));
    let case = &repeat["cases"][0];
    let docs = &case["documents"];
    assert_eq!(docs[0]["path"], docs[1]["path"]);
    assert_eq!(docs[0]["pdf"]["hearing"], "session");
    assert_eq!(case["plan"][0]["start"], "2030-01-30T09:30:00Z");
    let mut db = Store::read_only(&db).unwrap();
    let history = db.load(&identity()).unwrap();
    let texts = history
        .records()
        .filter(|(r, _)| r.source == Source::ActText);
    assert_eq!(texts.count(), 1);
    assert_eq!(history.hearing().revisions().len(), 1);
    let now = "2030-01-15T12:00:00Z".parse().unwrap();
    let file = history.hearing().calendar(now).unwrap();
    assert_eq!(field(&file, "DTSTART:"), "20300130T093000Z");
}

#[test]
fn no_order_until_the_saved_act_is_linked_to_a_hearing() {
    let tmp = setup();
    let root = tmp.path();
    attachment(root);
    run(root, &example());
    let unlinked = run(root, &inbox());
    let case = &unlinked["cases"][0];
    assert!(case["documents"][1]["pdf"]["review"].is_string());
    assert_eq!(case["plan"], json!([]));
    assert_eq!(case["hearing_review"][0]["calendar"], false);
    assert_eq!(case["hearing_review"][0]["evidence"][0]["index"], 1);
    assert!(export(root).is_none());
    assert_eq!(unlinked["received"].as_array().unwrap().len(), 1);
    let warning = &unlinked["received"][0];
    assert_eq!(warning["files"], json!([]));
    assert!(warning["text"].as_str().unwrap().contains("28.01.2030"));
    assert_eq!(run(root, &inbox())["received"], json!([]));
    let mut next = with_move("2030-01-30T10:00:00");
    next["action"] = json!("poll");
    next["query"] = case["link"].clone();
    next["as_of"] = json!("2030-01-15T11:00:00Z");
    let kad = run(root, &next);
    assert_eq!(kad["received"].as_array().unwrap().len(), 1);
    let file = kad["received"][0]["files"][0].as_str().unwrap();
    assert_eq!(field(file, "DTSTART:"), "20300130T080000Z");
    assert_eq!(kad["documents"][1]["pdf"]["hearing"], "session");
    assert!(kad["documents"][1]["pdf"]["review"].is_null());
    assert_eq!(run(root, &next)["received"], json!([]));
}

#[test]
fn inconsistent_texts_do_not_issue_even_a_temporary_file() {
    let tmp = setup();
    let root = tmp.path();
    attachment(root);
    previous(root, "2030-01-30T10:00:00");
    let link = root.join("mail/romashka11/a41");
    fs::create_dir_all(&link).unwrap();
    let other = include_bytes!("../../../../examples/pdf-study/recess.pdf");
    fs::write(link.join("move.pdf"), other).unwrap();
    let result = run(root, &inbox());
    assert_eq!(result["received"].as_array().unwrap().len(), 1);
    let warning = &result["received"][0];
    assert_eq!(warning["files"], json!([]));
    assert!(warning["text"].as_str().unwrap().contains("часовой пояс"));
    let case = &result["cases"][0];
    assert_eq!(case["plan"], json!([]));
    assert_eq!(case["hearing_review"][0]["calendar"], false);
    assert_eq!(run(root, &inbox())["received"], json!([]));
    let history = Store::read_only(&root.join("db"))
        .unwrap()
        .load(&identity())
        .unwrap();
    let now = "2030-01-15T12:00:00Z".parse().unwrap();
    assert!(history.hearing().calendar(now).is_none());
    assert!(export(root).is_none());
}

#[test]
fn muted_mail_updates_the_plan_without_catch_up_delivery() {
    let tmp = setup();
    let root = tmp.path();
    attachment(root);
    let initial = previous(root, "2030-01-30T10:00:00");
    let mut muted = inbox();
    muted["chat"]["subscribed"] = json!(false);
    let result = run(root, &muted);
    assert_eq!(result["received"], json!([]));
    let current = &result["cases"][0];
    assert_eq!(current["plan"][0]["start"], "2030-01-30T08:00:00Z");
    assert_eq!(current["confirmed"], initial["confirmed"]);
    let mut next = inbox();
    next["action"] = json!("mail_files");
    next["as_of"] = json!("2030-01-15T11:00:00Z");
    assert_eq!(run(root, &next)["received"], json!([]));
    let mut db = Store::open(&root.join("db")).unwrap();
    let tx = db.case_session().unwrap();
    assert!(tx.pending(&identity()).unwrap().is_empty());
}

#[test]
fn mail_and_pdf_disagree_but_the_calendar_already_has_the_right_time() {
    let tmp = setup();
    let root = tmp.path();
    previous(root, "2030-01-30T11:00:00");
    fs::write(root.join("mail/2.pdf"), PDF).unwrap();
    for n in [1, 2] {
        super::replace(
            &root.join(format!("mail/{n}.txt")),
            "30.01.2030 11:00",
            "30.01.2030 10:00",
        );
    }
    let result = run(root, &inbox());
    assert_eq!(result["received"].as_array().unwrap().len(), 1);
    let message = &result["received"][0];
    assert_eq!(message["files"], json!([]));
    assert!(message["text"].as_str().unwrap().contains("10:00"));
    let case = &result["cases"][0];
    assert_eq!(case["plan"][0]["start"], "2030-01-30T08:00:00Z");
    assert_eq!(run(root, &inbox())["received"], json!([]));
}

#[test]
fn archived_attachment_is_recovered_and_read_without_mail_or_a_card_request() {
    let tmp = setup();
    let root = tmp.path();
    attachment(root);
    let first = previous(root, "2030-01-30T10:00:00");
    let key = first["link"].as_str().unwrap();
    let lock = fs::File::create(root.join("db.pdf-lock")).unwrap();
    lock.lock().unwrap();
    let accepted = run(root, &inbox());
    assert_eq!(accepted["received"], json!([]));
    let archive = root.join("archive").canonicalize().unwrap();
    let stored = {
        let mut db = Store::open(&root.join("db")).unwrap();
        let tx = db.case_session().unwrap();
        let data = tx.load(key).unwrap().unwrap();
        let mut card: Value = serde_json::from_str(&data).unwrap();
        let doc = &mut card["archive"]["entries"][1];
        let plan = legalflow_archive::prepare(
            &archive,
            doc["folder"].as_str().unwrap(),
            doc["title"].as_str().unwrap(),
            PDF,
        )
        .unwrap();
        doc["file"] = json!(plan.file);
        doc["received_at"] = inbox()["as_of"].clone();
        doc["error"] = Value::Null;
        assert!(doc.get("pdf").is_none());
        let path = archive.join(&plan.file.path);
        plan.publish().unwrap();
        tx.save(key, &card.to_string()).unwrap();
        path
    };
    drop(lock);
    let renamed = stored.with_file_name("romashka.pdf");
    fs::rename(&stored, &renamed).unwrap();
    let mut docs = inbox();
    docs["query"] = json!(key);
    docs["action"] = json!("documents");
    docs["as_of"] = json!("2030-01-15T09:00:00Z");
    let earlier = run(root, &docs);
    assert_eq!(earlier["received"], json!([]));
    assert_eq!(earlier["calls"], json!([]));
    let mut poll = with_move("2030-01-30T10:00:00");
    poll["action"] = json!("poll");
    poll["query"] = json!(key);
    poll["as_of"] = json!("2030-01-15T09:30:00Z");
    assert_eq!(run(root, &poll)["received"], json!([]));
    docs["as_of"] = json!("2030-01-15T12:00:00Z");
    let result = run(root, &docs);
    assert_eq!(result["calls"], json!([]));
    assert_eq!(result["received"].as_array().unwrap().len(), 1);
    assert_eq!(result["plan"][0]["start"], "2030-01-30T08:00:00Z");
    let doc = &result["documents"][1];
    assert_eq!(doc["pdf"]["findings"][0]["page"], 2);
    assert_eq!(archive.join(doc["path"].as_str().unwrap()), renamed);
    assert_eq!(fs::read(&renamed).unwrap(), PDF);
    assert_eq!(run(root, &docs)["received"], json!([]));
}

#[test]
fn legacy_pause_accepts_the_link_after_an_attachment_was_selected_by_mistake() {
    let tmp = setup();
    let root = tmp.path();
    let mut open = example();
    open["as_of"] = json!("2030-01-15T09:00:00Z");
    let case = run(root, &open);
    let start = "2030-01-15T09:01:00Z";
    {
        let mut store = Store::open(&root.join("db")).unwrap();
        let tx = store.case_session().unwrap();
        tx.pause(start, "Пауза").unwrap();
        tx.finish().unwrap();
    }
    let mail = run(root, &inbox());
    let docs = &mail["cases"][0]["documents"];
    assert_eq!(docs[1]["uid"], 2);
    assert!(docs[0]["path"].is_null());
    let dir = root.join("mail/romashka11/a41");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("move.pdf"), super::sample::pdf("move")).unwrap();
    let mut tick = inbox();
    tick["action"] = json!("schedule");
    tick["query"] = case["link"].clone();
    tick["restore"] = json!(start);
    tick["restore_pdf"] = json!(1);
    let waiting = run(root, &tick);
    assert_eq!(waiting["paused_since"], start);
    assert_eq!(waiting["calls"], json!([]));
    assert!(waiting["recovery"].is_null());
    tick["restore_pdf"] = json!(0);
    tick["as_of"] = json!("2030-01-15T10:01:00Z");
    let done = run(root, &tick);
    assert_eq!(done["calls"], json!(["PDF"]));
    assert!(done["paused_since"].is_null());
    assert!(done["cases"][0]["documents"][0]["path"].is_string());
    assert_eq!(done["received"], json!([]));
}

#[test]
fn expired_time_without_a_previous_file_preserves_the_mail_notice() {
    let tmp = setup();
    let root = tmp.path();
    attachment(root);
    let mut input = example();
    input["mode"] = json!("mail_only");
    run(root, &input);
    let mut mail = inbox();
    mail["as_of"] = json!("2030-01-31T10:00:00Z");
    let result = run(root, &mail);
    assert_eq!(result["cases"][0]["plan"], json!([]));
    let messages = result["received"].as_array().unwrap();
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0]["files"], json!([]));
    assert!(messages[0]["text"].as_str().unwrap().contains("Почта"));
    assert_eq!(run(root, &mail)["received"], json!([]));
}

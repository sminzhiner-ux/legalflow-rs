use super::{Practice, Value, archive, fs, json};

pub(super) fn package(p: &Practice) -> Value {
    let form: Value = serde_json::from_slice(include_bytes!(
        "../../../../../examples/archive/with-attachments.json"
    ))
    .unwrap();
    for (name, bytes) in [
        ("Скан 17.pdf", "main"),
        ("17.sig", "sig1"),
        ("17.xml", "xml"),
        ("Объём.pdf", "attachment"),
        ("Объём.sig", "sig2"),
    ] {
        fs::write(p.index.with_file_name(name), bytes).unwrap();
    }
    form
}

#[test]
fn one_document_and_two_separate_sets_of_signatures() {
    let p = Practice::office();
    let mut form = package(&p);
    let first = p.accepted(&form, "recorded");
    let files = &first["related"];
    assert_eq!(files.as_array().unwrap().len(), 4);
    assert_eq!(files[0]["description"]["for"], "Скан 17.pdf");
    assert_eq!(files[3]["description"]["for"], "Объём.pdf");
    let first_sig = p
        .vault()
        .join(files[0]["original"]["path"].as_str().unwrap());
    for (i, expected) in ["sig1", "xml", "attachment", "sig2"].iter().enumerate() {
        let path = files[i]["current"].as_str().unwrap();
        let original = files[i]["original"]["path"].as_str().unwrap();
        assert_eq!(fs::read(p.root.join(path)).unwrap(), expected.as_bytes());
        assert_eq!(
            fs::read(p.vault().join(original)).unwrap(),
            expected.as_bytes()
        );
    }
    assert_eq!(p.accepted(&form, "already_recorded")["related"], *files);
    fs::write(p.index.with_file_name("17.sig"), b"new").unwrap();
    p.stopped(&form);
    form["id"] = json!("П-1703");
    form["source"] = json!("Копия у клиента");
    form["related"].as_array_mut().unwrap().truncate(1);
    let second = p.accepted(&form, "recorded");
    assert_eq!(first["receipt"]["document"], second["receipt"]["document"]);
    assert_ne!(files[0]["document"], second["related"][0]["document"]);
    assert_eq!(second["related"].as_array().unwrap().len(), 1);
    let history = p.success("sync", None);
    let receipts = &history["receipts"];
    assert_eq!(receipts.as_array().unwrap().len(), 2);
    assert_eq!(receipts[0]["parts"].as_array().unwrap().len(), 4);
    assert_eq!(receipts[1]["parts"].as_array().unwrap().len(), 1);
    assert_eq!(history["cases"][1]["files"].as_array().unwrap().len(), 6);
    assert_eq!(fs::read(first_sig).unwrap(), b"sig1");
}

#[test]
fn validate_the_entire_list_before_the_intent_and_first_publication() {
    let p = Practice::office();
    let form = package(&p);
    let initial = fs::read(&p.index).unwrap();
    for (i, name, value) in [
        (0, "for", "Неизвестное.pdf"),
        (0, "role", "проверено"),
        (0, "file", "../17.sig"),
        (1, "file", "17.SIG"),
        (2, "for", "Объём.sig"),
        (3, "for", "17.sig"),
        (1, "role", "подпись"),
    ] {
        let mut bad = form.clone();
        bad["related"][i][name] = json!(value);
        p.stopped(&bad);
    }
    fs::remove_file(p.index.with_file_name("Объём.sig")).unwrap();
    p.stopped(&form);
    assert_eq!(fs::read(&p.index).unwrap(), initial);
    assert_eq!(fs::read_dir(p.vault()).unwrap().count(), 0);
    let result = p.success("sync", None);
    assert_eq!(result["cases"][1]["files"], json!([]));
}

#[test]
fn the_previous_single_document_layout_round_trips_without_new_keys() {
    let p = Practice::office();
    package(&p);
    let first = p.accepted(&super::example(), "recorded");
    assert!(first["receipt"].get("parts").is_none());
    assert!(first["receipt"]["form"].get("related").is_none());
    let old = archive::load(&p.index).unwrap();
    assert!(!old.state.contains("\"parts\":"));
    assert!(!old.state.contains("\"main\":"));
    let current = p.success("sync", None);
    assert_eq!(current["receipts"][0], first["receipt"]);
}

#[test]
fn retry_on_the_last_signature_preserves_all_files_and_only_one_group() {
    use sha2::{Digest, Sha256};

    let p = Practice::office();
    fs::write(p.index.with_file_name("Скан 17.pdf"), b"previous").unwrap();
    let first = p.accepted(&super::example(), "recorded");
    let form = package(&p);
    let folder = p
        .vault()
        .join(format!("Дело {}", first["receipt"]["case_id"]));
    let blocker = folder.join(format!("{:x}", Sha256::digest(b"sig2")));
    fs::write(&blocker, b"unrelated").unwrap();
    p.stopped(&form);
    assert_eq!(fs::read(&blocker).unwrap(), b"unrelated");
    let reserved = archive::load(&p.index).unwrap();
    assert_eq!(p.success("status", None)["receipts_pending"], 1);
    let old = p.root.join(first["current"].as_str().unwrap());
    let working = old.parent().unwrap();
    assert_eq!(fs::read_dir(working).unwrap().count(), 1);
    fs::remove_file(blocker).unwrap();
    let complete = p.accepted(&form, "recorded");
    assert_eq!(fs::read_dir(working).unwrap().count(), 6);

    // На диске уже все файлы, в индексе осталось исходное намерение.
    let saved = archive::load(&p.index).unwrap();
    archive::replace(&p.index, &saved, &reserved.state).unwrap();
    let retry = p.accepted(&form, "recorded");
    assert_eq!(retry["receipt"], complete["receipt"]);
    assert_eq!(retry["related"], complete["related"]);
    assert_eq!(p.success("status", None)["receipts_pending"], 0);
    assert_eq!(
        p.success("sync", None)["receipts"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(fs::read_dir(working).unwrap().count(), 6);
    assert_eq!(fs::read_dir(folder).unwrap().count(), 6);
}

#[test]
fn equal_bytes_keep_both_source_names_and_the_order_but_only_one_working_file() {
    let p = Practice::office();
    let mut form = package(&p);
    let mut second = form["related"][2].clone();
    second["file"] = json!("Копия.pdf");
    fs::write(p.index.with_file_name("Копия.pdf"), b"attachment").unwrap();
    form["related"].as_array_mut().unwrap().push(second);
    let first = p.accepted(&form, "recorded");
    let entries = &first["related"];
    assert_eq!(entries[4]["description"]["file"], "Копия.pdf");
    assert_eq!(entries[2]["description"]["file"], "Объём.pdf");
    assert_eq!(entries[2]["document"], entries[4]["document"]);
    assert_eq!(entries[2]["current"], entries[4]["current"]);
    let report = p.success("sync", None);
    assert_eq!(report["cases"][1]["files"].as_array().unwrap().len(), 5);
    let altered = p.root.join(entries[0]["current"].as_str().unwrap());
    fs::write(&altered, b"manual").unwrap();
    let after = p.accepted(&form, "recorded_file_changed");
    assert!(after["related"][0]["current"].is_null());
    assert_eq!(fs::read(altered).unwrap(), b"manual");
}

#[test]
fn a_signature_before_its_attachment_keeps_the_original_order_but_cycles_are_refused() {
    let p = Practice::office();
    let mut form = package(&p);
    let mut cycle = form.clone();
    cycle["related"][1]["for"] = json!("Объём.pdf");
    cycle["related"][2]["for"] = json!("17.xml");
    p.stopped(&cycle);
    cycle["related"][2]["for"] = json!("Объём.pdf");
    p.stopped(&cycle);
    assert_eq!(fs::read_dir(p.vault()).unwrap().count(), 0);
    form["related"].as_array_mut().unwrap().swap(2, 3);
    let accepted = p.accepted(&form, "recorded");
    let files = &accepted["related"];
    assert_eq!(files[2]["description"]["file"], "Объём.sig");
    assert_eq!(
        files[2]["description"]["for"],
        files[3]["description"]["file"]
    );
    let again = p.accepted(&form, "already_recorded");
    assert_eq!(again["related"], *files);
}

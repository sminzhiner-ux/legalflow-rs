use super::{Practice, archive, fs};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::process::{Command, Output};

#[path = "receive/bundle.rs"]
mod bundle;
#[path = "receive/cards.rs"]
mod cards;
#[path = "receive/folders.rs"]
mod folders;
#[path = "receive/inbox.rs"]
mod inbox;
#[path = "receive/links.rs"]
mod links;
#[path = "receive/opening.rs"]
mod opening;
#[path = "receive/recovery.rs"]
mod recovery;

fn example() -> Value {
    serde_json::from_slice(include_bytes!("../../../../examples/archive/receipt.json")).unwrap()
}

impl Practice {
    fn office() -> Self {
        let p = Self::new();
        let token = p.preview();
        p.success("create", Some(&token));
        fs::create_dir(p.vault()).unwrap();
        p
    }

    fn vault(&self) -> PathBuf {
        self.index.with_file_name("Оригиналы")
    }

    fn receive(&self, form: &Value) -> Output {
        let path = self.index.with_file_name("receipt.json");
        fs::write(&path, form.to_string()).unwrap();
        Command::new(env!("CARGO_BIN_EXE_legalflow"))
            .args(["archive", "receive"])
            .arg(&self.root)
            .arg(&self.source)
            .arg("--db")
            .arg(&self.index)
            .arg("--originals")
            .arg(self.vault())
            .arg(path)
            .output()
            .unwrap()
    }

    fn accepted(&self, form: &Value, expected: &str) -> Value {
        let output = self.receive(form);
        assert!(output.status.success(), "{:?}", output.stderr);
        assert!(output.stderr.is_empty());
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["state"], expected);
        report
    }

    fn stopped(&self, form: &Value) {
        let output = self.receive(form);
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        assert!(
            !String::from_utf8(output.stderr)
                .unwrap()
                .contains("Скан 17")
        );
    }
}

#[test]
fn two_sources_one_working_file_and_a_new_edition_without_overwriting() {
    let p = Practice::office();
    let input = p.index.with_file_name("Скан 17.pdf");
    fs::write(&input, b"one").unwrap();
    let mut form = example();
    let first = p.accepted(&form, "recorded");
    let item = &first["receipt"];
    let relative = item["placed"]["path"].as_str().unwrap();
    let file = p.root.join(relative);
    let original = p.vault().join(first["original"]["path"].as_str().unwrap());
    assert!(
        relative
            .ends_with("/01 Материалы дела/2025-03-14 Договор поставки № 17 - Северный причал.pdf")
    );
    assert_eq!(fs::read(&original).unwrap(), b"one");
    assert_eq!(fs::read(&file).unwrap(), b"one");
    assert_eq!(fs::read(&input).unwrap(), b"one");
    assert_eq!(p.accepted(&form, "already_recorded")["receipt"], *item);
    form["source"] = json!("Копия от контрагента");
    p.stopped(&form);
    form["id"] = json!("П-1702");
    let second = p.accepted(&form, "recorded");
    assert_eq!(second["receipt"]["document"], item["document"]);
    assert_eq!(second["receipt"]["reused"], true);
    assert_eq!(second["original"], first["original"]);
    fs::write(&input, b"two").unwrap();
    p.stopped(&form);
    form["id"] = json!("П-1703");
    let third = p.accepted(&form, "recorded");
    let path = third["receipt"]["placed"]["path"].as_str().unwrap();
    assert!(path.ends_with(" - 2.pdf"));
    assert_eq!(fs::read(p.root.join(path)).unwrap(), b"two");
    assert_ne!(third["receipt"]["document"], item["document"]);
    assert_eq!(fs::read_dir(file.parent().unwrap()).unwrap().count(), 2);
    let current = p.success("sync", None);
    assert_eq!(current["receipts"].as_array().unwrap().len(), 3);
    assert_eq!(current["cases"][0]["files"], json!([]));
    assert_eq!(current["cases"][1]["files"].as_array().unwrap().len(), 2);
    fs::write(&file, b"manual").unwrap();
    fs::write(&input, b"one").unwrap();
    p.accepted(&example(), "recorded_file_changed");
    assert_eq!(fs::read(file).unwrap(), b"manual");
    assert_eq!(fs::read(original).unwrap(), b"one");
}

#[test]
fn a_copy_from_a_package_or_another_client_is_not_reused() {
    let p = Practice::office();
    let folder = p.root.join("Маяк/Дела/Д-001 Претензия по аренде");
    let bundle = folder.join("03 Суд/01 Первая инстанция/Комплекты отправлений");
    fs::create_dir_all(&bundle).unwrap();
    fs::write(bundle.join("00 Отзыв.pdf"), b"one").unwrap();
    let claim = bundle.with_file_name("Иск - Для подачи в суд");
    fs::create_dir(&claim).unwrap();
    fs::write(claim.join("01 Договор.pdf"), b"one").unwrap();
    let mut form = example();
    fs::write(p.index.with_file_name("Скан 17.pdf"), b"one").unwrap();
    let first = p.accepted(&form, "recorded");
    form["client"] = json!("Маяк");
    form["id"] = json!("П-9001");
    form["section"] = json!("Первая инстанция");
    form["date"] = Value::Null;
    form["title"] = json!("Отзыв");
    let second = p.accepted(&form, "recorded");
    assert_eq!(second["receipt"]["reused"], false);
    assert_ne!(second["original"]["path"], first["original"]["path"]);
    assert_ne!(second["receipt"]["document"], first["receipt"]["document"]);
    let target = folder.join("03 Суд/01 Первая инстанция/Без даты Отзыв.pdf");
    assert_eq!(fs::read(&target).unwrap(), b"one");
    let renamed = target.with_file_name("Отзыв истца.pdf");
    fs::rename(&target, &renamed).unwrap();
    let again = p.accepted(&form, "already_recorded");
    assert_eq!(p.root.join(again["current"].as_str().unwrap()), renamed);
    form["id"] = json!("П-9002");
    form["source"] = json!("Отправитель");
    let third = p.accepted(&form, "recorded");
    assert_eq!(third["receipt"]["document"], second["receipt"]["document"]);
    let report = p.success("sync", None);
    assert_eq!(report["cases"][0]["files"].as_array().unwrap().len(), 3);
    assert_eq!(fs::read(claim.join("01 Договор.pdf")).unwrap(), b"one");
    assert_eq!(fs::read(bundle.join("00 Отзыв.pdf")).unwrap(), b"one");
}

#[test]
fn retry_on_both_sides_of_publication_reuses_the_reserved_receipt() {
    let p = Practice::office();
    let mut form = example();
    fs::write(p.index.with_file_name("Скан 17.pdf"), b"one").unwrap();
    p.accepted(&form, "recorded");
    let current = p.success("sync", None);
    let other = &current["cases"][0];
    let obstacle = p.vault().join(format!("Дело {}", other["id"]));
    fs::write(&obstacle, b"mine").unwrap();
    form["client"] = json!("Маяк");
    form["id"] = json!("П-9001");
    p.stopped(&form);
    assert_eq!(fs::read(&obstacle).unwrap(), b"mine");
    assert_eq!(p.success("status", None)["receipts_pending"], 1);
    let case = p.root.join(other["path"].as_str().unwrap());
    assert!(!case.join("01 Материалы дела").exists());
    fs::remove_file(obstacle).unwrap();
    let folder = case.join("01 Материалы дела");
    fs::create_dir(&folder).unwrap();
    let collision = folder.join("2025-03-14 Договор поставки № 17 - Северный причал.PDF");
    fs::write(&collision, b"private").unwrap();
    p.stopped(&form);
    assert_eq!(fs::read_dir(&folder).unwrap().count(), 1);
    assert_eq!(fs::read(&collision).unwrap(), b"private");
    fs::remove_file(collision).unwrap();
    let reserved = archive::load(&p.index).unwrap();
    let report = p.accepted(&form, "recorded");
    let id = &report["receipt"]["document"];

    // Состояние после записи двух экземпляров до подтверждения в индексе.
    let saved = archive::load(&p.index).unwrap();
    assert_ne!(saved.state, reserved.state);
    archive::replace(&p.index, &saved, &reserved.state).unwrap();
    let retry = p.accepted(&form, "recorded");
    assert_eq!(retry["receipt"]["document"], *id);
    assert_eq!(p.success("status", None)["receipts_pending"], 0);
    let materials = case.join("01 Материалы дела");
    assert_eq!(fs::read_dir(materials).unwrap().count(), 1);
    assert_eq!(
        p.success("sync", None)["receipts"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
}

#[test]
fn no_placement_in_an_attached_archive_or_from_a_link_or_wrong_form() {
    let mut p = Practice::office();
    let name = p.index.with_file_name("Скан 17.pdf");
    fs::write(&name, b"one").unwrap();
    let alias = name.with_file_name("Копия");
    fs::hard_link(&name, &alias).unwrap();
    p.stopped(&example());
    fs::remove_file(alias).unwrap();
    for (field, bad) in [
        ("file", "../Скан 17.pdf"),
        ("file", "Скан 17.exe"),
        ("section", "../../Другое"),
        ("case", "Д-003"),
        ("client", "Нет такого клиента"),
        ("date", "2025-02-29"),
    ] {
        let mut form = example();
        form[field] = json!(bad);
        p.stopped(&form);
    }
    assert_eq!(fs::read_dir(p.vault()).unwrap().count(), 0);
    let plan = p.success("plan", None);
    fs::write(&p.source, plan["scope"].to_string()).unwrap();
    p.index = p.index.with_file_name("other.lfidx");
    p.success("attach", None);
    let previous = fs::read(&p.index).unwrap();
    p.stopped(&example());
    assert_eq!(fs::read(&p.index).unwrap(), previous);
    assert_eq!(fs::read_dir(p.vault()).unwrap().count(), 0);
}

#[test]
fn keep_the_existing_contract_folder_and_manual_names() {
    let p = Practice::office();
    let first = &p.success("sync", None)["cases"][1];
    let case = p.root.join(first["path"].as_str().unwrap());
    let renamed = case.join("01 Основания и требования");
    fs::create_dir(&renamed).unwrap();
    fs::write(p.index.with_file_name("Скан 17.pdf"), b"one").unwrap();
    p.stopped(&example());
    let materials = case.join("01 Материалы дела");
    assert!(!materials.exists());
    fs::rename(&renamed, &materials).unwrap();
    let contracts = materials.join("Договоры");
    fs::create_dir(&contracts).unwrap();
    let first = p.accepted(&example(), "recorded");
    let path = p.root.join(first["current"].as_str().unwrap());
    assert_eq!(path.parent(), Some(contracts.as_path()));
    let new = contracts.join("Подписан.pdf");
    fs::rename(path, &new).unwrap();
    let again = p.accepted(&example(), "already_recorded");
    assert_eq!(p.root.join(again["current"].as_str().unwrap()), new);
    assert_eq!(fs::read_dir(&contracts).unwrap().count(), 1);
}

#[test]
fn a_backup_index_and_a_candidate_case_do_not_authorize_placement() {
    let mut p = Practice::office();
    fs::write(p.index.with_file_name("Скан 17.pdf"), b"one").unwrap();
    let original = p.index.clone();
    p.index = p.index.with_file_name("backup.lfidx");
    fs::copy(&original, &p.index).unwrap();
    assert_eq!(p.success("status", None)["present_cases"], 3);
    p.stopped(&example());
    assert_eq!(fs::read(&p.index).unwrap(), fs::read(&original).unwrap());
    p.index = original;
    let first = p.success("sync", None);
    let case = p.root.join(first["cases"][1]["path"].as_str().unwrap());
    let nested = case.join("Д-999 Приложения");
    fs::create_dir(&nested).unwrap();
    let mut form = example();
    form["case"] = json!("Д-999");
    p.stopped(&form);
    p.success("sync", None);
    p.stopped(&form);
    assert_eq!(fs::read_dir(nested).unwrap().count(), 0);
    assert_eq!(fs::read_dir(p.vault()).unwrap().count(), 0);
}

#[test]
fn name_of_a_missing_document_stays_reserved_after_a_case_rename() {
    let p = Practice::office();
    let input = p.index.with_file_name("Скан 17.pdf");
    fs::write(&input, b"first").unwrap();
    let before = p.accepted(&example(), "recorded");
    let original = p.root.join(before["current"].as_str().unwrap());
    let folder = original.parent().unwrap().parent().unwrap();
    fs::write(folder.join("Акт.pdf"), b"act").unwrap();
    fs::remove_file(&original).unwrap();
    p.success("sync", None);
    fs::rename(folder, folder.with_file_name("Д-001 Долг")).unwrap();
    p.success("sync", None);
    fs::write(input, b"second").unwrap();
    let mut form = example();
    form["id"] = json!("П-1702");
    let after = p.accepted(&form, "recorded");
    assert_ne!(before["receipt"]["document"], after["receipt"]["document"]);
    assert!(after["current"].as_str().unwrap().ends_with(" - 2.pdf"));
    assert_eq!(p.success("status", None)["missing_files"], 1);
}

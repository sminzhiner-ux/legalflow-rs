use super::bundle::package;
use super::{Command, Output, Practice, Value, fs, json};
use std::path::Path;

fn call(db: &Path, vault: &Path, extra: &[&str]) -> Output {
    let action = if extra.is_empty() {
        "verify"
    } else {
        "recover"
    };
    Command::new(env!("CARGO_BIN_EXE_legalflow"))
        .args(["archive", action, "--db"])
        .arg(db)
        .arg("--originals")
        .arg(vault)
        .args(extra)
        .output()
        .unwrap()
}

fn report(out: Output, ok: bool) -> Value {
    assert_eq!(out.status.success(), ok, "{:?}", out.stderr);
    assert_eq!(out.stderr.is_empty(), ok);
    serde_json::from_slice(&out.stdout).unwrap()
}

fn stopped(out: Output) {
    assert!(!out.status.success());
    assert!(out.stdout.is_empty());
    let message = String::from_utf8(out.stderr).unwrap();
    assert!(!message.contains("Скан 17"));
    assert!(!message.contains("Северная"));
}

const FULL: &[&str] = &["--receipt", "П-1702", "--into", "Возврат", "--all"];
const ONE: &[&str] = &[
    "--receipt",
    "П-1702",
    "--into",
    "Возврат",
    "--file",
    "Скан 17.pdf",
];

#[test]
fn recover_after_changes_from_an_isolated_copy_without_source_or_working_tree() {
    let p = Practice::office();
    let mut form = package(&p);
    let receipt = p.accepted(&form, "recorded");
    form["id"] = json!("П-1703");
    form["source"] = json!("Повтор клиента");
    p.accepted(&form, "recorded");
    let work = p.root.join(receipt["current"].as_str().unwrap());
    fs::write(&work, b"manual").unwrap();
    p.success("sync", None);
    assert_eq!(
        report(call(&p.index, &p.vault(), &[]), true)["registered_location"],
        true
    );

    let copy = tempfile::tempdir().unwrap();
    let index = copy.path().join("Индекс");
    let vault = copy.path().join("Исходники");
    let dest = copy.path().join("Возврат");
    fs::create_dir(&dest).unwrap();
    fs::create_dir_all(vault.join("Дело 2")).unwrap();
    fs::copy(&p.index, &index).unwrap();
    for file in fs::read_dir(p.vault().join("Дело 2")).unwrap() {
        let file = file.unwrap();
        fs::copy(file.path(), vault.join("Дело 2").join(file.file_name())).unwrap();
    }
    assert_eq!(fs::read(&work).unwrap(), b"manual");
    drop(p);
    let before = fs::read(&index).unwrap();
    let check = report(call(&index, &vault, &[]), true);
    assert_eq!(check["registered_location"], false);
    assert_eq!(check["unique_files"], 5);
    assert_eq!(check["valid_files"], 5);
    let single = report(call(&index, &vault, ONE), true);
    assert_eq!(single["created"], 1);
    assert_eq!(single["whole_receipt"], false);
    assert_eq!(fs::read(dest.join("Скан 17.pdf")).unwrap(), b"main");
    // Прерывание до переименования следующего временного файла.
    let orphan = copy.path().join(".tmp-unfinished");
    fs::write(&orphan, b"partial").unwrap();
    let all = report(call(&index, &vault, FULL), true);
    assert_eq!(fs::read(orphan).unwrap(), b"partial");
    assert_eq!(all["created"], 4);
    assert_eq!(all["matched"], 1);
    assert_eq!(all["whole_receipt"], true);
    assert_eq!(all["files"][4]["related"]["for"], "Объём.pdf");
    assert_eq!(fs::read(dest.join("Объём.sig")).unwrap(), b"sig2");
    assert_eq!(fs::read(dest.join("17.sig")).unwrap(), b"sig1");
    assert_eq!(fs::read(dest.join("Объём.pdf")).unwrap(), b"attachment");
    assert_eq!(fs::read(dest.join("17.xml")).unwrap(), b"xml");
    let again = report(call(&index, &vault, FULL), true);
    assert_eq!(again["created"], 0);
    assert_eq!(again["matched"], 5);
    assert_eq!(fs::read_dir(dest).unwrap().count(), 5);
    assert_eq!(fs::read(index).unwrap(), before);
}

#[test]
fn a_damaged_last_signature_stops_the_group_before_publication() {
    let p = Practice::office();
    let first = p.accepted(&package(&p), "recorded");
    let vault = p.vault();
    let dest = p.index.with_file_name("Возврат");
    fs::create_dir(&dest).unwrap();
    let sig = vault.join(first["related"][3]["original"]["path"].as_str().unwrap());
    fs::write(&sig, b"bad!").unwrap();
    let before = fs::read(&p.index).unwrap();
    let bad = report(call(&p.index, &vault, &[]), false);
    assert_eq!(bad["ok"], false);
    assert_eq!(bad["valid_files"], 4);
    assert_eq!(
        bad["problems"],
        json!([{"receipt":"П-1702","file":"Объём.sig"}])
    );
    stopped(call(&p.index, &vault, FULL));
    assert_eq!(fs::read_dir(&dest).unwrap().count(), 0);
    report(call(&p.index, &vault, ONE), true);
    assert_eq!(fs::read(dest.join("Скан 17.pdf")).unwrap(), b"main");
    assert_eq!(fs::read(sig).unwrap(), b"bad!");
    assert_eq!(fs::read(&p.index).unwrap(), before);
}

#[test]
fn keep_an_unrelated_file_and_refuse_linked_bytes_or_an_unsafe_destination() {
    let p = Practice::office();
    let first = p.accepted(&package(&p), "recorded");
    let vault = p.vault();
    let dest = p.index.with_file_name("Возврат");
    fs::create_dir(&dest).unwrap();
    let collision = dest.join("Объём.sig");
    fs::write(&collision, b"other").unwrap();
    let full = || call(&p.index, &vault, FULL);
    stopped(full());
    assert_eq!(fs::read_dir(&dest).unwrap().count(), 1);
    assert_eq!(fs::read(&collision).unwrap(), b"other");
    fs::remove_file(collision).unwrap();
    let original = vault.join(first["original"]["path"].as_str().unwrap());
    let alias = p.index.with_file_name("Повтор");
    fs::hard_link(&original, &alias).unwrap();
    report(call(&p.index, &vault, &[]), false);
    stopped(full());
    fs::remove_file(alias).unwrap();
    report(call(&p.index, &vault, &[]), true);
    for into in [
        "Оригиналы",
        "../Возврат",
        "Работа",
        "Работа/Северная линия",
        "Нет",
    ] {
        let mut args = FULL.to_vec();
        args[3] = into;
        stopped(call(&p.index, &vault, &args));
    }
    let mut args = ONE.to_vec();
    args[5] = "../Скан 17.pdf";
    stopped(call(&p.index, &vault, &args));
    assert_eq!(fs::read_dir(&dest).unwrap().count(), 0);
    assert_eq!(fs::read(original).unwrap(), b"main");
}

#[test]
fn an_unfinished_receipt_cannot_be_reported_as_verified() {
    use sha2::{Digest, Sha256};

    let p = Practice::office();
    fs::write(p.index.with_file_name("Скан 17.pdf"), b"earlier").unwrap();
    p.accepted(&super::example(), "recorded");
    let vault = p.vault();
    let form = package(&p);
    let last = vault
        .join("Дело 2")
        .join(format!("{:x}", Sha256::digest(b"sig2")));
    fs::write(&last, b"block").unwrap();
    p.stopped(&form);
    let report_before = report(call(&p.index, &vault, &[]), false);
    assert_eq!(report_before["valid_files"], 1);
    assert_eq!(report_before["problems"], json!([]));
    assert_eq!(report_before["pending"], json!(["П-1702"]));
    fs::create_dir(p.index.with_file_name("Возврат")).unwrap();
    stopped(call(&p.index, &vault, ONE));
    fs::remove_file(last).unwrap();
    p.accepted(&form, "recorded");
    let verified = report(call(&p.index, &vault, &[]), true);
    assert_eq!(verified["unique_files"], 6);
    assert_eq!(verified["pending"], json!([]));
}

#[test]
fn empty_registered_roots_and_their_subfolders_are_not_extraction_spaces() {
    let p = Practice::office();
    p.accepted(&package(&p), "recorded");
    let vault = p.vault();
    let db = p.root.join("Копия индекса");
    fs::copy(&p.index, &db).unwrap();
    let mut args = FULL.to_vec();
    args[3] = "00 Входящие";
    stopped(call(&db, &vault, &args));
    assert_eq!(fs::read_dir(p.root.join(args[3])).unwrap().count(), 0);

    let elsewhere = p.index.with_file_name("Сохранённые папки");
    fs::create_dir(&elsewhere).unwrap();
    for entry in fs::read_dir(&p.root).unwrap() {
        let entry = entry.unwrap();
        fs::rename(entry.path(), elsewhere.join(entry.file_name())).unwrap();
    }
    let copy = p.index.with_file_name("Копия исходников");
    fs::create_dir(&copy).unwrap();
    fs::rename(vault.join("Дело 2"), copy.join("Дело 2")).unwrap();
    report(call(&p.index, &copy, &[]), true);
    for name in ["Работа", "Оригиналы"] {
        args[3] = name;
        let folder = p.index.with_file_name(name);
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 0);
        stopped(call(&p.index, &copy, &args));
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 0);
    }
}

#[test]
fn do_not_label_the_contract_with_another_case_code_from_a_damaged_receipt() {
    let p = Practice::office();
    p.accepted(&package(&p), "recorded");
    let old = super::archive::load(&p.index).unwrap();
    let state = old.state.replace(r#""case":"Д-001""#, r#""case":"Д-002""#);
    assert_ne!(old.state, state);
    super::archive::replace(&p.index, &old, &state).unwrap();
    fs::create_dir(p.index.with_file_name("Возврат")).unwrap();
    stopped(call(&p.index, &p.vault(), FULL));
    assert_eq!(
        fs::read_dir(p.index.with_file_name("Возврат"))
            .unwrap()
            .count(),
        0
    );
}

#[test]
fn an_empty_case_moved_beside_the_index_cannot_receive_another_clients_files() {
    let p = Practice::office();
    p.accepted(&package(&p), "recorded");
    let other = p.root.join("Маяк/Дела/Д-001 Претензия по аренде");
    let moved = p.index.with_file_name("Возврат");
    fs::remove_dir(other.join("00 Входящие")).unwrap();
    fs::rename(&other, &moved).unwrap();
    let before = fs::read(&p.index).unwrap();
    stopped(call(&p.index, &p.vault(), FULL));
    assert_eq!(fs::read_dir(&moved).unwrap().count(), 0);
    let nested = moved.join("Возврат");
    fs::create_dir(&nested).unwrap();
    let copy = moved.join("Копия индекса");
    fs::copy(&p.index, &copy).unwrap();
    stopped(call(&copy, &p.vault(), ONE));
    assert_eq!(fs::read_dir(nested).unwrap().count(), 0);
    assert_eq!(fs::read(&p.index).unwrap(), before);
}

#[test]
fn partial_folder_bindings_never_allow_recovery_into_a_moved_case() {
    let p = Practice::office();
    p.accepted(&package(&p), "recorded");
    let other = p.root.join("Маяк/Дела/Д-001 Претензия по аренде");
    let moved = p.index.with_file_name("Возврат");
    fs::remove_dir(other.join("00 Входящие")).unwrap();
    fs::rename(&other, &moved).unwrap();
    let old = super::archive::load(&p.index).unwrap();
    let catalog: Value = serde_json::from_str(&old.state).unwrap();
    let cases = &catalog["managed"]["folders"]["cases"];
    let binding = format!(r#""1":{},"#, cases["1"]);
    for replacement in [
        String::new(),
        format!(r#""0":"{}","#, "e".repeat(64)),
        format!(r#""1":{},"#, cases["2"]),
        r#""1":"ab","#.to_owned(),
    ] {
        let snapshot = super::archive::load(&p.index).unwrap();
        let state = old.state.replacen(&binding, &replacement, 1);
        assert_ne!(state, old.state);
        super::archive::replace(&p.index, &snapshot, &state).unwrap();
        let before = fs::read(&p.index).unwrap();
        report(call(&p.index, &p.vault(), &[]), true);
        stopped(call(&p.index, &p.vault(), FULL));
        stopped(call(&p.index, &p.vault(), ONE));
        assert_eq!(fs::read_dir(&moved).unwrap().count(), 0);
        assert_eq!(fs::read(&p.index).unwrap(), before);
    }
}

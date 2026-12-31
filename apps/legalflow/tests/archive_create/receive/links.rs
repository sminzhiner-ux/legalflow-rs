use super::{Command, Output, Practice, Value, example, fs, json};

fn call(p: &Practice, decision: Option<&Value>) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_legalflow"));
    cmd.args(["archive", "links"])
        .arg(&p.root)
        .arg(&p.source)
        .arg("--db")
        .arg(&p.index);
    if let Some(decision) = decision {
        let path = p.index.with_file_name("link.json");
        fs::write(&path, decision.to_string()).unwrap();
        cmd.arg("--apply").arg(path);
    }
    cmd.output().unwrap()
}

fn checked(p: &Practice, decision: Option<&Value>) -> Value {
    let output = call(p, decision);
    assert!(output.status.success(), "{:?}", output.stderr);
    assert!(output.stderr.is_empty());
    serde_json::from_slice(&output.stdout).unwrap()
}

fn template() -> Value {
    serde_json::from_slice(include_bytes!("../../../../../examples/archive/link.json")).unwrap()
}

fn setup() -> (Practice, Value) {
    let p = Practice::office();
    let mut form = example();
    form["title"] = json!("Решение");
    form["section"] = json!("Первая инстанция");
    fs::write(p.index.with_file_name("Скан 17.pdf"), b"abc").unwrap();
    let receipt = p.accepted(&form, "recorded");
    let doc = &receipt["receipt"]["document"];
    assert_eq!(*doc, template()["document"]);
    (p, receipt)
}

#[test]
fn one_edition_three_links_and_a_replayed_old_decision() {
    let (p, report) = setup();
    let direct = template();
    let mut other = template();
    other["request"] = json!("С-1702");
    other["target_case"] = json!(2);
    other["proceeding"] = json!("Кассация");
    let mut last = other.clone();
    last["request"] = json!("С-1703");
    last["proceeding"] = json!("Исполнение");
    checked(&p, Some(&direct));
    checked(&p, Some(&other));
    let saved = checked(&p, Some(&last));
    assert_eq!(saved["links"].as_array().unwrap().len(), 3);
    for link in saved["links"].as_array().unwrap() {
        assert_eq!(link["current"]["path"], report["current"]);
        assert_eq!(link["state"], "available");
    }
    let path = p.root.join(report["current"].as_str().unwrap());
    let edited = path.with_file_name("Решение от 14.03.2025.pdf");
    fs::rename(&path, &edited).unwrap();
    let renamed = checked(&p, None);
    for link in renamed["links"].as_array().unwrap() {
        assert_eq!(
            p.root.join(link["current"]["path"].as_str().unwrap()),
            edited
        );
    }
    let mut remove = direct.clone();
    remove["request"] = json!("С-1704");
    remove["action"] = json!("unlink");
    let result = checked(&p, Some(&remove));
    assert_eq!(result["links"].as_array().unwrap().len(), 2);
    let before = fs::read(&p.index).unwrap();
    let replay = checked(&p, Some(&direct));
    assert_eq!(replay["state"], "already_recorded");
    assert_eq!(replay["links"], result["links"]);
    assert_eq!(replay["history"].as_array().unwrap().len(), 4);
    assert_eq!(checked(&p, Some(&remove))["links"], result["links"]);
    assert_eq!(fs::read(&p.index).unwrap(), before);
    assert_eq!(fs::read(edited).unwrap(), b"abc");
}

#[test]
fn replacement_or_disappearance_never_redirects_a_link_to_another_version_or_package() {
    let (p, report) = setup();
    let file = p.root.join(report["current"].as_str().unwrap());
    let bundle = file.parent().unwrap().join("Комплекты отправлений");
    fs::create_dir(&bundle).unwrap();
    let copy = bundle.join("00 Решение.pdf");
    fs::copy(&file, &copy).unwrap();
    let mut decision = template();
    checked(&p, Some(&decision));
    fs::write(&file, b"xyz").unwrap();
    let changed = checked(&p, None);
    assert_eq!(changed["links"][0]["state"], "other_version");
    assert!(changed["links"][0]["current"].is_null());
    fs::remove_file(&file).unwrap();
    let missing = checked(&p, None);
    assert_eq!(missing["links"][0]["state"], "file_missing");
    assert!(missing["links"][0]["current"].is_null());
    decision["request"] = json!("С-1702");
    decision["action"] = json!("unlink");
    let after = checked(&p, Some(&decision));
    assert_eq!(after["links"], json!([]));
    assert_eq!(fs::read(&copy).unwrap(), b"abc");
    let at = p.vault().join(report["original"]["path"].as_str().unwrap());
    assert_eq!(fs::read(at).unwrap(), b"abc");
    assert!(!file.exists());
}

#[test]
fn request_identity_a_known_case_and_exact_bytes_are_required() {
    let (p, _) = setup();
    let start = template();
    checked(&p, Some(&start));
    let before = fs::read(&p.index).unwrap();
    for (field, value) in [
        ("client", json!("Маяк")),
        ("source_case", json!(1)),
        ("target_case", json!(1)),
        ("target_case", json!(100)),
        ("document", json!(77)),
        ("sha256", json!("другая редакция")),
        ("proceeding", json!("Взыскание  судебных расходов")),
    ] {
        let mut bad = start.clone();
        bad["request"] = json!("новый запрос");
        bad[field] = value;
        let output = call(&p, Some(&bad));
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        assert!(!String::from_utf8(output.stderr).unwrap().contains("Маяк"));
    }
    let mut reused = start;
    reused["action"] = json!("unlink");
    assert!(!call(&p, Some(&reused)).status.success());
    assert_eq!(fs::read(&p.index).unwrap(), before);
    assert_eq!(checked(&p, None)["history"].as_array().unwrap().len(), 1);
}

#[test]
fn a_rename_cannot_confirm_an_interrupted_receipt() {
    use sha2::{Digest, Sha256};

    let (p, _) = setup();
    let mut form = example();
    form["id"] = json!("П-1702");
    fs::write(p.index.with_file_name("Скан 17.pdf"), b"xyz").unwrap();
    let sha = format!("{:x}", Sha256::digest(b"xyz"));
    let blocker = p.vault().join("Дело 2").join(&sha);
    fs::write(&blocker, b"unrelated").unwrap();
    p.stopped(&form);
    let reserved = super::archive::load(&p.index).unwrap();
    fs::remove_file(&blocker).unwrap();
    let complete = p.accepted(&form, "recorded");
    let saved = super::archive::load(&p.index).unwrap();
    super::archive::replace(&p.index, &saved, &reserved.state).unwrap();

    p.success("sync", None);
    let file = p.root.join(complete["current"].as_str().unwrap());
    let renamed = file.with_file_name("Договор с правками.pdf");
    fs::rename(&file, &renamed).unwrap();
    p.success("sync", None);
    let mut decision = template();
    decision["document"] = complete["receipt"]["document"].clone();
    decision["sha256"] = json!(sha);
    let before = fs::read(&p.index).unwrap();
    assert!(!call(&p, Some(&decision)).status.success());
    assert_eq!(checked(&p, None)["history"], json!([]));
    assert_eq!(fs::read(&p.index).unwrap(), before);
    assert_eq!(p.success("status", None)["receipts_pending"], 1);

    fs::rename(&renamed, &file).unwrap();
    let restored = p.success("sync", None);
    let files = restored["cases"][1]["files"].as_array().unwrap();
    assert!(
        files.iter().any(|d| d["id"] == decision["document"]
            && d["current"]["file"]["path"] == complete["current"])
    );
    let before = fs::read(&p.index).unwrap();
    fs::write(&file, b"edited").unwrap();
    let mut edited = decision.clone();
    edited["sha256"] = json!(format!("{:x}", Sha256::digest(b"edited")));
    assert!(!call(&p, Some(&edited)).status.success());
    assert_eq!(fs::read(&p.index).unwrap(), before);
    fs::write(&file, b"xyz").unwrap();
    p.accepted(&form, "recorded");
    assert_eq!(
        checked(&p, Some(&decision))["links"][0]["state"],
        "available"
    );
}

use legalflow_storage::archive;
use serde_json::{Value, json};
use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};
use tempfile::{TempDir, tempdir};

#[path = "archive_create/receive.rs"]
mod receive;

struct Practice {
    root: PathBuf,
    source: PathBuf,
    index: PathBuf,
    _dir: TempDir,
}

impl Practice {
    fn new() -> Self {
        let dir = tempdir().unwrap();
        let root = dir.path().join("Работа");
        let source = dir.path().join("new.json");
        fs::create_dir(&root).unwrap();
        fs::write(
            &source,
            include_bytes!("../../../examples/archive/new.json"),
        )
        .unwrap();
        Self {
            root,
            source,
            index: dir.path().join("owner.lfidx"),
            _dir: dir,
        }
    }

    fn call(&self, action: &str, token: Option<&str>) -> Output {
        let mut command = Command::new(env!("CARGO_BIN_EXE_legalflow"));
        command.args(["archive", action]);
        if action != "status" {
            command.arg(&self.root).arg(&self.source);
        }
        if action != "scan" {
            command.arg("--db").arg(&self.index);
        }
        if let Some(token) = token {
            command.args(["--approve", token]);
        }
        command.output().unwrap()
    }

    fn success(&self, action: &str, token: Option<&str>) -> Value {
        let output = self.call(action, token);
        assert!(output.status.success(), "{:?}", output.stderr);
        assert!(output.stderr.is_empty());
        serde_json::from_slice(&output.stdout).unwrap()
    }

    fn refused(&self, action: &str, token: Option<&str>) {
        let output = self.call(action, token);
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        let message = String::from_utf8(output.stderr).unwrap();
        assert!(!message.contains("Скрыто"));
        assert!(!message.contains("owner.lfidx"));
    }

    fn preview(&self) -> String {
        let plan = self.success("plan", None);
        assert_eq!(plan["state"], "new");
        assert_eq!(plan["scope"]["clients"][1]["cases"], "Маяк/Дела");
        assert!(!self.index.exists());
        assert_eq!(fs::read_dir(&self.root).unwrap().count(), 0);
        plan["approve"].as_str().unwrap().to_owned()
    }
}

#[test]
fn preview_before_creating_two_clients_and_three_distinct_cases() {
    let p = Practice::new();
    let token = p.preview();
    p.refused("create", None);
    p.refused("create", Some("old"));
    assert_eq!(p.preview(), token);
    let plan = p.success("plan", None);
    assert_eq!(p.success("create", Some(&token))["state"], "created");
    for path in plan["folders"].as_array().unwrap() {
        assert!(p.root.join(path.as_str().unwrap()).is_dir());
    }
    assert_eq!(p.success("status", None)["present_cases"], 3);
    let first = "Северная линия/Дела/Д-001 Северный причал - Долг по поставке - Договор № 17";
    let second = "Северная линия/Дела/Д-002 Северный причал - Долг по поставке - Договор № 42";
    for case in [first, second, "Маяк/Дела/Д-001 Претензия по аренде"] {
        assert!(p.root.join(case).join("00 Входящие").is_dir());
    }
    let notes = p.root.join(first).join("Записки юриста.txt");
    fs::write(&notes, b"manual").unwrap();
    let before = fs::read(&p.index).unwrap();
    let repeated = p.success("create", Some(&token));
    assert_eq!(repeated["state"], "already_created");
    assert_eq!(fs::read(&p.index).unwrap(), before);
    assert_eq!(fs::read(notes).unwrap(), b"manual");
    let report = p.success("sync", None);
    assert_eq!(report["cases"].as_array().unwrap().len(), 3);
    let known = &report["managed"]["confirmed"];
    assert_eq!(known.as_array().unwrap().len(), 3);
    assert_eq!(known[1], report["cases"][1]["id"]);
    fs::create_dir(p.root.join(first).join("Д-099 Другое")).unwrap();
    let changed = p.success("sync", None);
    assert_eq!(changed["cases"].as_array().unwrap().len(), 4);
    assert_eq!(changed["managed"]["confirmed"], *known);
    assert_eq!(report["cases"][1]["files"][0]["current"]["file"]["size"], 6);
    let mut change: Value = serde_json::from_slice(&fs::read(&p.source).unwrap()).unwrap();
    change["clients"][0]["cases"][0] = json!("Другое название");
    fs::write(&p.source, change.to_string()).unwrap();
    p.refused("sync", None);
    assert_eq!(p.success("status", None)["revision"], changed["revision"]);
}

#[test]
fn resume_after_a_partial_directory_creation_but_leave_unexpected_materials_alone() {
    let p = Practice::new();
    let token = p.preview();
    archive::create(&p.index, &json!({"creating":token}).to_string()).unwrap();
    fs::create_dir(p.root.join("00 Входящие")).unwrap();
    fs::create_dir(p.root.join("Маяк")).unwrap();
    p.refused("sync", None);
    p.refused("status", None);
    assert_eq!(p.success("plan", None)["state"], "unfinished");
    let outsider = p.root.join("Маяк/Скрыто.pdf");
    fs::write(&outsider, b"other").unwrap();
    let saved = fs::read(&p.index).unwrap();
    p.refused("create", Some(&token));
    assert!(!p.root.join("Северная линия").exists());
    assert_eq!(fs::read(&p.index).unwrap(), saved);
    assert_eq!(fs::read(&outsider).unwrap(), b"other");
    fs::remove_file(outsider).unwrap();
    assert_eq!(p.success("create", Some(&token))["state"], "created");
    assert_eq!(p.success("status", None)["present_cases"], 3);
}

#[test]
fn approval_is_bound_to_the_plan_directory_and_unoccupied_index() {
    let p = Practice::new();
    let token = p.preview();
    let original = fs::read(&p.source).unwrap();
    let mut change: Value = serde_json::from_slice(&original).unwrap();
    change["clients"][1]["cases"][0] = json!("Новый договор");
    fs::write(&p.source, change.to_string()).unwrap();
    p.refused("create", Some(&token));
    fs::write(&p.source, original).unwrap();
    let old = p.root.with_file_name("Раньше");
    fs::rename(&p.root, &old).unwrap();
    fs::create_dir(&p.root).unwrap();
    p.refused("create", Some(&token));
    let token = p.preview();
    let extra = p.root.join("Скрыто");
    fs::create_dir(&extra).unwrap();
    p.refused("create", Some(&token));
    assert!(!p.index.exists());
    fs::remove_dir(extra).unwrap();
    fs::write(&p.index, b"mine").unwrap();
    p.refused("create", Some(&token));
    assert_eq!(fs::read(&p.index).unwrap(), b"mine");
    assert_eq!(fs::read_dir(p.root).unwrap().count(), 0);
}

#[test]
fn refuse_ambiguous_unsafe_or_nonportable_names_before_any_write() {
    let p = Practice::new();
    let original: Value = serde_json::from_slice(&fs::read(&p.source).unwrap()).unwrap();
    for invalid in [
        "СЕВЕРНАЯ ЛИНИЯ",
        "Северная\u{00a0}линия",
        "00 Входящие",
        "Узел ",
        "Маяк\u{00a0}",
        "AUX.doc",
        "COM¹",
        "Маяк.",
        "Скрыто/Дела",
        "Скрыто?",
        "Договоры и расчёты-2026",
        "Подачи",
        "Е\u{308}лка",
        "..",
    ] {
        let mut plan = original.clone();
        plan["clients"][1]["name"] = json!(invalid);
        fs::write(&p.source, plan.to_string()).unwrap();
        p.refused("plan", None);
    }
    let mut plan = original.clone();
    for cases in [
        json!(["Д-009 Скрыто"]),
        json!(["Претензия", "ПРЕТЕНЗИЯ"]),
        json!(["Спор о долге", "Спор  о долге"]),
        json!(["Я".repeat(100)]),
        json!(["界".repeat(84)]),
    ] {
        plan["clients"][0]["cases"] = cases;
        fs::write(&p.source, plan.to_string()).unwrap();
        p.refused("plan", None);
    }
    assert_eq!(fs::read_dir(p.root).unwrap().count(), 0);
    assert!(!p.index.exists());
}

#[cfg(unix)]
#[test]
fn resume_does_not_follow_links_even_with_the_right_folder_name() {
    use std::os::unix::fs::symlink;
    let p = Practice::new();
    let token = p.preview();
    let outside = p.root.with_file_name("Скрыто");
    fs::create_dir(&outside).unwrap();
    archive::create(&p.index, &json!({"creating":token}).to_string()).unwrap();
    symlink(&outside, p.root.join("Маяк")).unwrap();
    p.refused("create", Some(&token));
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
    assert_eq!(fs::read_dir(&p.root).unwrap().count(), 1);
}

#[test]
fn the_example_for_new_cases_does_not_authorize_reading_an_existing_archive() {
    let p = Practice::new();
    let withheld = p.root.join("Северная линия/Дела/Отложено");
    fs::create_dir_all(&withheld).unwrap();
    fs::write(withheld.join("Скрыто.pdf"), b"private").unwrap();
    fs::create_dir_all(p.root.join("Маяк/Дела")).unwrap();
    let old_plan = fs::read(&p.source).unwrap();
    p.refused("scan", None);
    p.refused("attach", None);
    assert!(!p.index.exists());
    let config = include_bytes!("../../../examples/archive/scope.json");
    fs::write(&p.source, config).unwrap();
    let report = p.success("scan", None);
    assert!(!report.to_string().contains("Скрыто"));
    fs::rename(&withheld, p.root.with_file_name("Отложено")).unwrap();
    let mut scope: Value = serde_json::from_slice(config).unwrap();
    scope["exclude"] = json!([]);
    fs::write(&p.source, scope.to_string()).unwrap();
    p.success("attach", None);
    fs::write(&p.source, &old_plan).unwrap();
    p.refused("sync", None);
    assert_eq!(p.success("status", None)["revision"], 1);
}

#[test]
fn unresolved_journal_preserves_the_initial_intent_and_every_folder() {
    let p = Practice::new();
    let code = p.preview();
    archive::create(&p.index, &json!({"creating":code}).to_string()).unwrap();
    let intent = fs::read(&p.index).unwrap();
    let journal = p.index.with_file_name("owner.lfidx-journal");
    fs::write(&journal, b"not verified").unwrap();
    let first = p.root.join("Маяк");
    fs::create_dir(&first).unwrap();
    p.refused("create", Some(&code));
    p.refused("plan", None);
    assert!(first.is_dir());
    assert_eq!(fs::read_dir(&p.root).unwrap().count(), 1);
    assert_eq!(fs::read(&p.index).unwrap(), intent);
    assert_eq!(fs::read(journal).unwrap(), b"not verified");
}

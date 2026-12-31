use super::{Command, Output, Practice, Value, archive, example, fs, json};
use std::path::PathBuf;

const CASE: [&str; 2] = ["--case", "2"];
const CLIENT: [&str; 2] = ["--client", "Северная линия"];

fn cmd(p: &Practice, choice: [&str; 2], publish: bool) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_legalflow"));
    command.args(["archive", "card"]).arg(&p.root).arg(&p.source)
        .arg("--db").arg(&p.index).args(choice);
    if publish {
        command.arg("--publish");
    }
    command.output().unwrap()
}

fn card(p: &Practice, choice: [&str; 2], publish: bool) -> PathBuf {
    let out = cmd(p, choice, publish);
    assert!(out.status.success(), "{:?}", out.stderr);
    let result: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(result["state"], if publish { "published" } else { "preview" });
    p.root.join(result["path"].as_str().unwrap())
}

fn stopped(p: &Practice, choice: [&str; 2]) {
    let before = fs::read(&p.index).unwrap();
    let output = cmd(p, choice, true);
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    assert_eq!(fs::read(&p.index).unwrap(), before);
}

#[test]
fn page_contains_only_its_own_scope_and_is_not_a_document() {
    let p = Practice::office();
    fs::write(p.index.with_file_name("Скан 17.pdf"), b"abc").unwrap();
    p.accepted(&example(), "recorded");
    let before = fs::read(&p.index).unwrap();
    let path = card(&p, CASE, false);
    assert!(!path.exists());
    assert_eq!(fs::read(&p.index).unwrap(), before);
    assert_eq!(card(&p, CASE, true), path);
    assert!(path.ends_with("Карточка дела.html"));
    let overview = card(&p, CLIENT, true);
    assert!(overview.ends_with("Северная линия/Обзор клиента.html"));
    let html = fs::read_to_string(&path).unwrap();
    let client = fs::read_to_string(&overview).unwrap();
    for page in [&html, &client] {
        assert!(page.contains("Скан 17.pdf"));
        assert!(!page.contains("Маяк"));
        assert!(!page.contains("Претензия по аренде"));
        assert!(!page.contains("owner.lfidx"));
        assert!(!page.contains(&p.root.to_string_lossy().replace('\\', "\\\\")));
    }
    assert!(!html.contains("Договор № 42"));
    assert!(client.contains("Договор № 42"));
    let after = p.success("sync", None);
    assert_eq!(after["cases"][1]["files"].as_array().unwrap().len(), 1);
    assert_eq!(after["pages"].as_array().unwrap().len(), 2);
    assert_eq!(p.success("status", None)["pages_pending"], 0);
    assert_eq!(card(&p, CASE, true), path);
    let old = path.parent().unwrap();
    let new = old.with_file_name("Д-001 Новое название");
    fs::rename(old, &new).unwrap();
    let renamed = card(&p, CASE, true);
    assert_eq!(renamed, new.join("Карточка дела.html"));
    let view = p.success("sync", None);
    assert_eq!(view["cases"][1]["id"], 2);
    assert_eq!(view["cases"][1]["files"].as_array().unwrap().len(), 1);
}

#[test]
fn never_replace_a_manual_page_or_publish_in_a_read_only_or_unplanned_case() {
    let mut p = Practice::office();
    let case = card(&p, CASE, false);
    fs::write(&case, b"handwritten").unwrap();
    stopped(&p, CASE);
    assert_eq!(fs::read(&case).unwrap(), b"handwritten");
    let client = card(&p, CLIENT, true);
    fs::write(&client, b"notes").unwrap();
    stopped(&p, CLIENT);
    assert_eq!(fs::read(&client).unwrap(), b"notes");
    let extra = case.parent().unwrap().join("Д-099 Расходы");
    fs::create_dir(&extra).unwrap();
    let list = p.success("sync", None);
    let found = list["cases"].as_array().unwrap().iter().find(|c| c["code"] == "Д-099").unwrap();
    stopped(&p, ["--case", &found["id"].to_string()]);
    assert_eq!(fs::read_dir(&extra).unwrap().count(), 0);

    p.index = p.index.with_file_name("read-only");
    let selection = json!({"clients":[{"name":"Маяк","cases":"Маяк/Дела"}],"exclude":[]});
    fs::write(&p.source, selection.to_string()).unwrap();
    p.success("attach", None);
    stopped(&p, ["--case", "1"]);
    stopped(&p, ["--client", "Маяк"]);
    assert!(!p.root.join("Маяк/Обзор клиента.html").exists());
}

#[test]
fn interrupted_confirmation_accepts_only_the_prepared_page() {
    let p = Practice::office();
    let page = card(&p, CASE, true);
    let resume = || {
        let saved = archive::load(&p.index).unwrap();
        let state: Value = serde_json::from_str(&saved.state).unwrap();
        let sha = state["pages"][0]["current"].as_str().unwrap();
        let original = format!(r#""current":"{sha}","preparing":null"#);
        let pending = format!(r#""current":null,"preparing":"{sha}""#);
        let interrupted = saved.state.replace(&original, &pending);
        assert_ne!(interrupted, saved.state);
        archive::replace(&p.index, &saved, &interrupted).unwrap();
        assert_eq!(p.success("status", None)["pages_pending"], 1);
    };
    resume();
    assert_eq!(card(&p, CASE, true), page);
    assert_eq!(p.success("status", None)["pages_pending"], 0);
    assert_eq!(p.success("sync", None)["cases"][1]["files"], json!([]));
    resume();
    fs::write(&page, b"reviewed").unwrap();
    stopped(&p, CASE);
    assert_eq!(fs::read(page).unwrap(), b"reviewed");
}

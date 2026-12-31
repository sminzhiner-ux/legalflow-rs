use super::{Command, Output, Practice, Value, archive, example, fs, json};

fn order() -> Value {
    serde_json::from_slice(include_bytes!("../../../../../examples/archive/open.json")).unwrap()
}

fn call(p: &Practice, form: &Value, preview: Option<&Value>) -> Output {
    let input = p.index.with_file_name("open.json");
    fs::write(&input, form.to_string()).unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_legalflow"));
    command
        .args(["archive", "open"])
        .arg(&p.root)
        .arg(&p.source)
        .arg("--db")
        .arg(&p.index)
        .arg(&input);
    if let Some(plan) = preview {
        command.args(["--approve", plan["approve"].as_str().unwrap()]);
    }
    command.output().unwrap()
}

fn open(p: &Practice, form: &Value, preview: Option<&Value>, state: &str) -> Value {
    let out = call(p, form, preview);
    assert!(out.status.success(), "{:?}", out.stderr);
    assert!(out.stderr.is_empty());
    let value: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(value["state"], state);
    value
}

fn refuse(p: &Practice, form: &Value, preview: Option<&Value>) {
    let before = fs::read(&p.index).unwrap();
    let out = call(p, form, preview);
    assert!(!out.status.success());
    assert!(out.stdout.is_empty());
    assert!(!String::from_utf8(out.stderr).unwrap().contains("Неустойка"));
    assert_eq!(fs::read(&p.index).unwrap(), before);
}

#[test]
fn missing_codes_stay_taken_and_the_new_case_can_receive_an_original() {
    let p = Practice::office();
    let catalog = p.success("sync", None);
    let prior = p.root.join(catalog["cases"][2]["path"].as_str().unwrap());
    fs::rename(&prior, p.index.with_file_name("Недоступно")).unwrap();
    let initial = fs::read(&p.index).unwrap();
    let request = order();
    let preview = open(&p, &request, None, "preview");
    assert_eq!(preview["code"], "Д-003");
    let path = p.root.join(preview["path"].as_str().unwrap());
    assert!(!path.exists());
    assert_eq!(fs::read(&p.index).unwrap(), initial);
    let done = open(&p, &request, Some(&preview), "opened");
    assert!(path.join("00 Входящие").is_dir());
    let id = done["case_id"].as_u64().unwrap();
    let mut receipt = example();
    receipt["case"] = json!("Д-003");
    fs::write(p.index.with_file_name("Скан 17.pdf"), b"two").unwrap();
    assert_eq!(p.accepted(&receipt, "recorded")["receipt"]["case_id"], id);
    let page = Command::new(env!("CARGO_BIN_EXE_legalflow"))
        .args(["archive", "card"])
        .arg(&p.root)
        .arg(&p.source)
        .arg("--db")
        .arg(&p.index)
        .args(["--case", &id.to_string(), "--publish"])
        .output()
        .unwrap();
    assert!(page.status.success());
    assert!(path.join("Карточка дела.html").is_file());
    fs::write(path.join("План.txt"), b"edited").unwrap();
    let repeated = open(&p, &request, Some(&preview), "already_open");
    assert_eq!(repeated["case_id"], id);
    let alias = path.with_file_name("д-3 Чужое");
    fs::create_dir(&alias).unwrap();
    open(&p, &request, Some(&preview), "check_existing");
    fs::remove_dir(&alias).unwrap();
    assert_eq!(fs::read(path.join("План.txt")).unwrap(), b"edited");
    assert!(!prior.exists());

    let mut second = request.clone();
    second["request"] = json!("Поручение-44");
    second["client"] = json!("Маяк");
    let plan = open(&p, &second, None, "preview");
    assert_eq!(plan["code"], "Д-002");
    let other = open(&p, &second, Some(&plan), "opened");
    assert_ne!(other["case_id"], id);
    fs::rename(&path, p.index.with_file_name("Временное")).unwrap();
    open(&p, &request, Some(&preview), "check_existing");
    assert!(!path.exists());
}

#[test]
fn two_plans_competing_for_the_same_code_require_a_fresh_decision() {
    let p = Practice::office();
    let a = order();
    let b = json!({"request": "Поручение-44", "client": a["client"], "title": "Спор об аренде"});
    let first = open(&p, &a, None, "preview");
    let second = open(&p, &b, None, "preview");
    assert_eq!(first["code"], second["code"]);
    assert_ne!(first["approve"], second["approve"]);
    refuse(&p, &a, Some(&second));
    open(&p, &a, Some(&first), "opened");
    refuse(&p, &b, Some(&second));
    assert!(!p.root.join(second["path"].as_str().unwrap()).exists());
    let renewed = open(&p, &b, None, "preview");
    assert_eq!(renewed["code"], "Д-004");
    open(&p, &b, Some(&renewed), "opened");
    assert_eq!(p.success("status", None)["present_cases"], 5);
}

#[test]
fn an_existing_request_cannot_change_case_or_client() {
    let p = Practice::office();
    let a = order();
    let first = open(&p, &a, None, "preview");
    open(&p, &a, Some(&first), "opened");
    for (field, value) in [("title", "Иное дело"), ("client", "Маяк")] {
        let mut b = a.clone();
        b[field] = json!(value);
        refuse(&p, &b, None);
    }
    let mut b = a.clone();
    b["request"] = json!("Поручение-45");
    for title in [
        "Северный  причал - НЕУСТОЙКА - Договор № 17",
        "Д-002 Мой вариант",
        "NUL",
        "../Чужая папка",
        "Дело.",
    ] {
        b["title"] = json!(title);
        refuse(&p, &b, None);
    }
    b["title"] = json!("Третье дело");
    b["client"] = json!("Другой клиент");
    refuse(&p, &b, None);
}

fn pending(p: &Practice) -> (Value, Value) {
    let a = order();
    let first = open(p, &a, None, "preview");
    let initial = archive::load(&p.index).unwrap();
    let done = open(p, &a, Some(&first), "opened");
    assert_eq!(done["case_id"], 4);
    // Берём прежнюю опись с проверенными папками и только поручение без подтверждения.
    let prev = archive::load(&p.index).unwrap();
    let (_, rest) = prev.state.split_once("\"openings\":").unwrap();
    let (orders, _) = rest.split_once(",\"next\":").unwrap();
    let pending = orders.replace("\"case_id\":4", "\"case_id\":null");
    let state =
        initial
            .state
            .replacen("\"next\":", &format!("\"openings\":{pending},\"next\":"), 1);
    archive::replace(&p.index, &prev, &state).unwrap();
    (first, done)
}

#[test]
fn resume_when_sync_already_saw_the_directory_but_never_adopt_other_contents() {
    let p = Practice::office();
    let a = order();
    let (first, done) = pending(&p);
    let folder = p.root.join(done["path"].as_str().unwrap());
    // Сверка до повтора замечает папку, но не разрешает запись документов.
    let list = p.success("sync", None);
    assert_eq!(list["managed"]["confirmed"], json!([1, 2, 3]));
    assert_eq!(list["cases"][3]["id"], 4);
    assert_eq!(p.success("status", None)["openings_pending"], 1);
    let inbox = folder.join("00 Входящие");
    fs::remove_dir(&inbox).unwrap();
    let b = json!({"request": "Поручение-44", "client": a["client"], "title": "Спор об аренде"});
    assert_eq!(open(&p, &b, None, "preview")["code"], "Д-004");
    let alias = folder.with_file_name("д-3 Чужое");
    fs::create_dir(&alias).unwrap();
    refuse(&p, &a, Some(&first));
    fs::remove_dir(alias).unwrap();
    let same = folder.with_file_name(format!("Д-004 {}", a["title"].as_str().unwrap()));
    fs::create_dir(&same).unwrap();
    refuse(&p, &a, Some(&first));
    fs::remove_dir(same).unwrap();
    let extra = folder.join("Письмо.txt");
    fs::write(&extra, b"manual").unwrap();
    refuse(&p, &a, Some(&first));
    assert_eq!(fs::read(&extra).unwrap(), b"manual");
    assert!(!inbox.exists());
    fs::remove_file(extra).unwrap();
    let resuming = open(&p, &a, None, "resume");
    assert_eq!(resuming["approve"], first["approve"]);
    assert_eq!(open(&p, &a, Some(&first), "opened"), done);
    assert!(inbox.is_dir());
    assert_eq!(p.success("status", None)["openings_pending"], 0);
    assert_eq!(
        p.success("sync", None)["managed"]["confirmed"],
        json!([1, 2, 3, 4])
    );
}

#[test]
fn resume_cannot_reuse_a_moved_folder_bound_to_another_client() {
    for (use_as_inbox, keep_inbox) in [(false, false), (false, true), (true, false)] {
        let p = Practice::office();
        let (plan, done) = pending(&p);
        let folder = p.root.join(done["path"].as_str().unwrap());
        let other = p.root.join("Маяк/Дела/Д-001 Претензия по аренде");
        let target = if use_as_inbox {
            folder.join("00 Входящие")
        } else {
            folder.clone()
        };
        fs::rename(&target, p.index.with_file_name("Прежнее место")).unwrap();
        if !keep_inbox {
            fs::remove_dir(other.join("00 Входящие")).unwrap();
        }
        fs::rename(&other, &target).unwrap();
        let catalog = p.success("sync", None);
        assert!(catalog["cases"][0]["missing_since"].is_string());
        refuse(&p, &order(), Some(&plan));
        assert_eq!(p.success("status", None)["openings_pending"], 1);
        assert_eq!(target.join("00 Входящие").exists(), keep_inbox);
        assert_eq!(
            fs::read_dir(&target).unwrap().count(),
            usize::from(keep_inbox)
        );
    }
}

#[test]
fn a_repeat_returns_the_current_spelling_of_the_code_for_intake() {
    let p = Practice::office();
    let a = order();
    let preview = open(&p, &a, None, "preview");
    let done = open(&p, &a, Some(&preview), "opened");
    let folder = p.root.join(done["path"].as_str().unwrap());
    fs::write(folder.join("Моя правка.txt"), b"note").unwrap();
    p.success("sync", None);
    fs::rename(&folder, folder.with_file_name("д-003 Уточнённое поручение")).unwrap();
    let result = open(&p, &a, Some(&preview), "already_open");
    assert_eq!(result["case_id"], done["case_id"]);
    assert_eq!(result["code"], "д-003");
    let mut receipt = example();
    receipt["case"] = result["code"].clone();
    fs::write(p.index.with_file_name("Скан 17.pdf"), b"sample").unwrap();
    assert_eq!(
        p.accepted(&receipt, "recorded")["receipt"]["case_id"],
        done["case_id"]
    );
}

#[test]
fn a_new_case_keeps_its_own_folder_identity_after_confirmation() {
    for replace_parent in [false, true] {
        let p = Practice::office();
        let a = order();
        let preview = open(&p, &a, None, "preview");
        let done = open(&p, &a, Some(&preview), "opened");
        let new_case = p.root.join(done["path"].as_str().unwrap());
        let before = fs::read(&p.index).unwrap();
        let target = if replace_parent {
            new_case.parent().unwrap()
        } else {
            new_case.as_path()
        };
        let real = p.index.with_file_name("Сохранено");
        fs::rename(target, &real).unwrap();
        fs::create_dir_all(new_case.join("00 Входящие")).unwrap();
        refuse(&p, &a, Some(&preview));
        p.refused("sync", None);
        let mut receipt = example();
        receipt["case"] = done["code"].clone();
        fs::write(p.index.with_file_name("Скан 17.pdf"), b"sample").unwrap();
        p.stopped(&receipt);
        assert_eq!(fs::read(&p.index).unwrap(), before);
        assert_eq!(fs::read_dir(&new_case).unwrap().count(), 1);
        assert_eq!(fs::read_dir(p.vault()).unwrap().count(), 0);
    }
}

#[test]
fn the_same_tree_attached_for_reading_does_not_allow_opening_cases() {
    let mut p = Practice::office();
    let preview = open(&p, &order(), None, "preview");
    let scope = p.success("plan", None)["scope"].clone();
    p.index = p.index.with_file_name("another.lfidx");
    p.source = p.source.with_file_name("scope.json");
    fs::write(&p.source, scope.to_string()).unwrap();
    p.success("attach", None);
    refuse(&p, &order(), None);
    refuse(&p, &order(), Some(&preview));
    assert!(!p.root.join(preview["path"].as_str().unwrap()).exists());
}

#[test]
fn leading_unicode_whitespace_in_a_manual_name_preserves_the_number() {
    let p = Practice::office();
    let extra = p.root.join("Северная линия/Дела/\u{2003}Д-3 Чужое");
    fs::create_dir(&extra).unwrap();
    let preview = open(&p, &order(), None, "preview");
    assert_eq!(preview["code"], "Д-004");
    let mut other = order();
    other["title"] = json!("Чужое");
    refuse(&p, &other, None);
}

#[test]
fn replacing_the_parent_directory_even_with_the_same_names_invalidates_approval() {
    let p = Practice::office();
    let a = order();
    let plan = open(&p, &a, None, "preview");
    let parent = p.root.join("Северная линия/Дела");
    let old = p.index.with_file_name("Прежние дела");
    fs::rename(&parent, &old).unwrap();
    fs::create_dir(&parent).unwrap();
    for item in fs::read_dir(&old).unwrap() {
        fs::create_dir(parent.join(item.unwrap().file_name())).unwrap();
    }
    refuse(&p, &a, Some(&plan));
    assert!(!p.root.join(plan["path"].as_str().unwrap()).exists());
}

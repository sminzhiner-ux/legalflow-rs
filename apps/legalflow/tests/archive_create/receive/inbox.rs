use super::{Command, Output, Practice, Value, fs};

fn call(p: &Practice, args: &[&str]) -> Output {
    let previous = fs::read(&p.index).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_legalflow"))
        .args(["archive", "inbox"])
        .arg(&p.root)
        .arg(&p.source)
        .arg("--db")
        .arg(&p.index)
        .args(args)
        .output()
        .unwrap();
    assert_eq!(fs::read(&p.index).unwrap(), previous);
    out
}

fn report(p: &Practice, args: &[&str], complete: bool) -> Value {
    let out = call(p, args);
    assert_eq!(out.status.success(), complete, "{:?}", out.stderr);
    let result: Value = serde_json::from_slice(&out.stdout).unwrap();
    if complete {
        assert!(out.stderr.is_empty());
    } else {
        assert!(String::from_utf8(out.stderr).unwrap().contains("Входящие"));
        assert!(!result["warnings"].as_array().unwrap().is_empty());
    }
    assert_eq!(result["complete"], complete);
    assert_eq!(
        result["items"].as_array().unwrap().len() as u64,
        result["matched"].as_u64().unwrap()
    );
    result
}

fn refused(p: &Practice, args: &[&str]) {
    let out = call(p, args);
    assert!(!out.status.success());
    assert!(out.stdout.is_empty());
    let message = String::from_utf8(out.stderr).unwrap();
    assert!(!message.contains("Северная линия"));
    assert!(!message.contains("Письмо.pdf"));
}

#[test]
fn three_levels_preserve_separate_paths_and_exclude_other_clients() {
    let p = Practice::office();
    let cases = &p.success("sync", None)["cases"];
    let first = p.root.join(cases[1]["path"].as_str().unwrap());
    let other = p.root.join(cases[0]["path"].as_str().unwrap());
    let paths = [
        p.root.join("00 Входящие/Скан.pdf"),
        p.root.join("Северная линия/00 Входящие/Письмо.pdf"),
        first.join("00 Входящие/Выписка.pdf"),
        other.join("00 Входящие/Договор.pdf"),
    ];
    for path in &paths {
        fs::write(path, b"same").unwrap();
    }
    fs::write(first.join("Мимо.pdf"), b"private").unwrap();
    fs::create_dir(p.root.join("00 Входящие/Закрыто")).unwrap();
    fs::write(p.root.join("00 Входящие/Закрыто/Мимо.pdf"), b"secret").unwrap();
    let all = report(&p, &[], true);
    assert_eq!(all["total"], 4);
    assert_eq!(all["inspected"], 6);
    assert_eq!(all["items"][0]["level"], "general");
    assert!(all["items"][0]["client"].is_null());
    assert!(!all.to_string().contains("Мимо"));
    for item in all["items"].as_array().unwrap() {
        assert!(paths.contains(&p.root.join(item["path"].as_str().unwrap())));
        assert_eq!(item["sha256"], all["items"][0]["sha256"]);
        assert_eq!(item["size"], 4);
    }
    let client = report(&p, &["--client", "Северная линия"], true);
    assert_eq!(client["inspected"], 3);
    assert_eq!(client["total"], 2);
    assert!(!client.to_string().contains("Маяк"));
    assert!(!client.to_string().contains("Скан.pdf"));
    let one = report(&p, &["--case", "2"], true);
    assert_eq!(one["total"], 1);
    assert_eq!(one["items"][0]["case_id"], 2);
    assert_eq!(one["items"][0]["level"], "case");
    assert!(!one.to_string().contains("Письмо"));
    let found = report(
        &p,
        &["--client", "Северная линия", "--find", "ВЫПИСКА № 17"],
        true,
    );
    assert_eq!(found["total"], 2);
    assert_eq!(found["matched"], 1);
    assert_eq!(found["items"], one["items"]);
    assert_eq!(
        report(&p, &["--case", "1", "--find", "Выписка"], true)["matched"],
        0
    );
    for path in &paths {
        assert_eq!(fs::read(path).unwrap(), b"same");
    }
}

#[test]
fn unavailable_places_do_not_disappear_behind_an_empty_search() {
    let p = Practice::office();
    let cases = &p.success("sync", None)["cases"];
    let first = p.root.join(cases[1]["path"].as_str().unwrap());
    let second = p.root.join(cases[2]["path"].as_str().unwrap());
    fs::remove_dir(p.root.join("00 Входящие")).unwrap();
    fs::remove_dir(first.join("00 Входящие")).unwrap();
    fs::rename(second, p.index.with_file_name("Недоступно")).unwrap();
    let all = report(&p, &["--find", "Скан"], false);
    assert_eq!(all["warnings"].as_array().unwrap().len(), 3);
    assert_eq!(all["matched"], 0);
    assert_eq!(all["inspected"], 3);
    let selected = report(&p, &["--case", "2"], false);
    assert_eq!(selected["warnings"].as_array().unwrap().len(), 1);
    assert_eq!(selected["warnings"][0]["case_id"], 2);
    assert_eq!(report(&p, &["--client", "Маяк"], true)["inspected"], 2);
    assert_eq!(p.success("status", None)["missing_cases"], 0);
}

#[test]
fn a_nested_case_is_reported_but_not_merged_into_the_parent() {
    let p = Practice::office();
    let path = &p.success("sync", None)["cases"][1]["path"];
    let inbox = p.root.join(path.as_str().unwrap()).join("00 Входящие");
    let nested = inbox.join("Д-008 Отдельный спор");
    fs::create_dir(&nested).unwrap();
    fs::write(nested.join("Иное.pdf"), b"other").unwrap();
    fs::create_dir(inbox.join("Загрузка")).unwrap();
    fs::write(inbox.join("Загрузка/Осмотр.zip"), b"no unzip").unwrap();
    let one = report(&p, &["--case", "2"], false);
    assert_eq!(one["total"], 1);
    assert!(one.to_string().contains("Осмотр.zip"));
    assert!(!one.to_string().contains("Иное"));
    assert_eq!(p.success("status", None)["present_cases"], 3);
}

#[test]
fn only_approved_places_and_explicit_filters_can_be_chosen() {
    let mut p = Practice::office();
    for args in [
        &["--client", "Ошибка"][..],
        &["--case", "Д-001"],
        &["--case", "44"],
        &["--client", "Маяк", "--case", "2"],
        &["--find", " "],
    ] {
        refused(&p, args);
    }
    let input = p.root.join("00 Входящие/Письмо.pdf");
    fs::write(&input, b"sample").unwrap();
    fs::hard_link(&input, p.index.with_file_name("Другое имя")).unwrap();
    refused(&p, &[]);
    report(&p, &["--client", "Маяк"], true);
    let scope = p.success("plan", None)["scope"].clone();
    p.index = p.index.with_file_name("reader.lfidx");
    p.source = p.source.with_file_name("scope.json");
    fs::write(&p.source, scope.to_string()).unwrap();
    p.success("attach", None);
    refused(&p, &["--client", "Маяк"]);
}

#[test]
fn a_duplicate_code_keeps_the_approved_inbox_separate_and_warns_the_owner() {
    let p = Practice::office();
    let path = &p.success("sync", None)["cases"][1]["path"];
    let known = p.root.join(path.as_str().unwrap());
    let extra = known.with_file_name("Д-001 Другое");
    fs::write(known.join("00 Входящие/Акт.pdf"), b"act").unwrap();
    let nested = extra.join("00 Входящие");
    fs::create_dir_all(&nested).unwrap();
    fs::write(nested.join("Иное.pdf"), b"other").unwrap();
    let rows = report(&p, &["--case", "2"], false);
    assert_eq!(rows["total"], 1);
    assert!(rows.to_string().contains("Акт.pdf"));
    assert!(!rows.to_string().contains("Иное.pdf"));
    let sync = p.success("sync", None);
    let candidate = sync["cases"].as_array().unwrap().last().unwrap();
    refused(&p, &["--case", &candidate["id"].to_string()]);
}

#[test]
fn a_broken_archive_scope_stops_before_the_filter_is_applied() {
    let p = Practice::office();
    let missing = p.root.join("Северная линия/Дела");
    fs::rename(&missing, p.index.with_file_name("Временное")).unwrap();
    refused(&p, &["--client", "Маяк"]);
}

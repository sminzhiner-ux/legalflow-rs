use serde_json::{Value, json};
use std::fs;
use std::path::Path;
use std::process::{Command, Output};

fn scan(root: &Path, config: &Value, args: &[&str]) -> Output {
    let settings = root.with_file_name("scope.json");
    fs::write(&settings, config.to_string()).unwrap();
    Command::new(env!("CARGO_BIN_EXE_legalflow"))
        .args(["archive", "scan"])
        .arg(root)
        .arg(settings)
        .args(args)
        .output()
        .unwrap()
}

fn result(output: Output) -> Value {
    assert!(output.status.success(), "{:?}", output.stderr);
    assert!(output.stderr.is_empty());
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(!text.contains("Скрыто"));
    serde_json::from_str(&text).unwrap()
}

fn scope() -> Value {
    json!({
        "clients": [
            {"name":"Северная линия","cases":"Линия/Дела"},
            {"name":"Маяк","cases":"Маяк/Дела"}
        ],
        "exclude":[]
    })
}

fn restricted() -> Value {
    let mut config = scope();
    config["exclude"] = json!(["Линия/Дела/Отложено"]);
    config
}

fn put(root: &Path, path: &str) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, b"abc").unwrap();
}

#[test]
fn two_contracts_and_nested_dispute_are_visible_without_moving_files() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("Работа");
    let case = "Линия/Дела/Д-001 Северный причал - Долг по поставке - Договор № 17";
    let second = "Линия/Дела/Д-002 Северный причал - Долг по поставке - Договор № 42";
    let file = format!("{case}/01 Материалы дела/Договор.pdf");
    put(&root, &file);
    put(&root, &format!("{case}/Д-003 Расходы/Счёт.pdf"));
    put(&root, &format!("{second}/Карточка дела.md"));
    put(
        &root,
        &format!("{second}/Комплекты отправлений/Д-005 Иск/00 Иск.pdf"),
    );
    put(&root, "Линия/Дела/Д-001 Другой спор/Отзыв.docx");
    put(&root, "Линия/Дела/Без кода/Опись.xlsx");
    put(&root, "Линия/Дела/Проверить.pdf");
    put(&root, "Маяк/Дела/Д-001 Претензия/Ответ.pdf");
    put(&root, "Линия/Дела/Отложено/Скрыто.pdf");
    put(&root, "Линия/Дела/Договоры и расчеты/Скрыто.pdf");
    put(&root, "Линия/Дела/Договоры и расчёты-2026/Скрыто.pdf");
    put(&root, "Линия/Вне раздела/Скрыто.pdf");
    put(&root, &format!("{case}/Договоры и расчёты/Скрыто.pdf"));

    let full = result(scan(&root, &restricted(), &[]));
    assert_eq!(full["case_folders"], 6);
    assert_eq!(full["client_codes"], 4);
    assert_eq!(full["unassigned"].as_array().unwrap().len(), 1);
    let cases = full["cases"].as_array().unwrap();
    assert_eq!(cases.len(), 6);
    let get = |path: &str| cases.iter().find(|c| c["path"] == path).unwrap();
    assert_eq!(get(case)["duplicate_code"], true);
    assert_eq!(get("Линия/Дела/Д-001 Другой спор")["duplicate_code"], true);
    assert_eq!(get("Маяк/Дела/Д-001 Претензия")["duplicate_code"], false);
    assert!(get("Линия/Дела/Без кода")["code"].is_null());
    assert_eq!(get(case)["files"].as_array().unwrap().len(), 1);
    let contract = &get(case)["files"][0];
    assert_eq!(contract["path"], file);
    assert_eq!(contract["size"], 3);
    assert_eq!(
        contract["sha256"],
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    assert_eq!(get(second)["files"].as_array().unwrap().len(), 2);
    assert_eq!(get(&format!("{case}/Д-003 Расходы"))["code"], "Д-003");
    let query = ["--find", "ПРИЧАЛ долг поставке Северный"];
    let found = result(scan(&root, &restricted(), &query));
    assert_eq!(found["cases"].as_array().unwrap().len(), 2);
    assert_eq!(found["unassigned"], json!([]));
    let query = ["--find", "Северная линия Проверить"];
    let loose = result(scan(&root, &restricted(), &query));
    assert_eq!(loose["unassigned"][0]["client"], "Северная линия");
    assert_eq!(result(scan(&root, &restricted(), &[])), full);
    assert_eq!(fs::read(root.join(file)).unwrap(), b"abc");
    assert_eq!(fs::read_dir(root.join(case)).unwrap().count(), 3);
}

fn refused(output: Output) {
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    assert!(!String::from_utf8(output.stderr).unwrap().contains("Скрыто"));
}

#[test]
fn partial_or_ambiguous_scope_cannot_produce_an_inventory() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("Работа");
    put(&root, "Линия/Дела/Д-001 Скрыто/Оригинал.txt");
    refused(scan(&root, &scope(), &[]));
    put(&root, "Маяк/Дела/Д-001 Претензия/Ответ.pdf");
    for path in [
        "",
        ".",
        "../Линия",
        "/Линия",
        "Линия",
        "Линия/Дела",
        "Линия\\Дела",
    ] {
        let mut config = scope();
        config["clients"][1]["cases"] = json!(path);
        refused(scan(&root, &config, &[]));
    }
    let mut config = scope();
    config["exceptions"] = json!(["Линия/Дела"]);
    refused(scan(&root, &config, &[]));
}

#[test]
fn an_attachment_is_not_a_closed_directory_or_a_new_dispute() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("Работа");
    let section = "Линия/Дела/Д-001 Проверка/04 Комплекты отправлений";
    let attachment = format!("{section}/Д-002 Ответ/01 Договоры и расчёты по поставке.pdf");
    put(&root, &attachment);
    put(&root, &format!("{section}/Договоры и расчёты/Скрыто.pdf"));
    let inspection = "Линия/Дела/Д-001 Проверка/2025-04-10 Осмотр объекта";
    put(&root, &format!("{inspection}/Д-002 Фото/Снимок.jpg"));
    let nested = "Линия/Дела/Д-001 Проверка/Е\u{308}-003 Другое";
    put(&root, &format!("{nested}/Страница.jpg"));
    let package = "Маяк/Дела/Комплекты отправлений/Д-005 Иск/00 Иск.pdf";
    put(&root, package);
    let empty = "Маяк/Дела/Комплекты отправлений/Д-006 Пусто";
    fs::create_dir_all(root.join(empty)).unwrap();
    let full = result(scan(&root, &scope(), &[]));
    assert_eq!(full["case_folders"], 2);
    assert_eq!(full["unassigned"][0]["path"], package);
    let area = &full["areas"][1];
    assert_eq!(area["path"], "Маяк/Дела");
    assert_eq!(area["folders"][0], "Маяк/Дела/Комплекты отправлений");
    assert_eq!(area["folders"][2], empty);
    let found = result(scan(&root, &scope(), &["--find", "Маяк Пусто"]));
    assert_eq!(found["areas"][0]["folders"], json!([empty]));
    let cases = &full["cases"];
    assert_eq!(cases[0]["files"].as_array().unwrap().len(), 2);
    assert_eq!(cases[0]["files"][0]["path"], attachment);
    assert_eq!(cases[1]["path"], nested);
}

#[test]
fn the_root_does_not_bypass_a_closed_section() {
    let temp = tempfile::tempdir().unwrap();
    for parent in ["Договоры и расчёты-2026", "Личные/Старые", "Подачи"]
    {
        let root = temp.path().join(parent);
        put(&root, "Линия/Дела/Д-001/Скрыто.pdf");
        fs::create_dir_all(root.join("Маяк/Дела")).unwrap();
        refused(scan(&root, &scope(), &[]));
    }
}

#[test]
fn refuse_nested_exclusions_even_when_all_folders_are_readable() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("Работа");
    let parent = "Линия/Дела/Отложено";
    let inner = "Линия/Дела/Отложено/Старое";
    let closed = "Линия/Дела/Договоры и расчёты/Счета";
    fs::create_dir_all(root.join(inner)).unwrap();
    fs::create_dir_all(root.join(closed)).unwrap();
    fs::create_dir_all(root.join("Маяк/Дела")).unwrap();
    let mut config = scope();
    for paths in [
        json!([inner, parent]),
        json!([parent, inner]),
        json!([closed]),
    ] {
        config["exclude"] = paths;
        refused(scan(&root, &config, &[]));
    }
}

#[test]
fn verify_exclusions_before_reading_and_refuse_hard_links() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("Работа");
    put(&root, "Линия/Дела/Отложено 2/Скрыто.pdf");
    put(&root, "Маяк/Дела/Д-002/Отзыв.pdf");
    refused(scan(&root, &restricted(), &[]));
    let old = root.join("Линия/Дела/Отложено");
    fs::rename(root.join("Линия/Дела/Отложено 2"), &old).unwrap();
    result(scan(&root, &restricted(), &[]));
    fs::hard_link(old.join("Скрыто.pdf"), root.join("Маяк/Дела/Копия.pdf")).unwrap();
    refused(scan(&root, &restricted(), &[]));
}

#[cfg(unix)]
#[test]
fn exclusion_matches_one_exact_folder_not_every_similar_name() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("Работа");
    put(&root, "Линия/Дела/Д-001 Спор/Акт.pdf");
    put(&root, "Линия/Дела/д-001 спор/Скрыто.pdf");
    put(&root, "Линия/Дела/Д-001 Другое/Иск.pdf");
    fs::create_dir_all(root.join("Маяк/Дела")).unwrap();
    let mut config = scope();
    config["exclude"] = json!(["Линия/Дела/д-001 спор"]);
    let full = result(scan(&root, &config, &[]));
    assert_eq!(full["case_folders"], 2);
    assert_eq!(full["cases"][0]["duplicate_code"], true);
    assert_eq!(full["cases"][1]["duplicate_code"], true);
}

#[cfg(unix)]
#[test]
fn links_and_special_files_do_not_expand_the_selected_scope() {
    use std::os::unix::fs::symlink;
    use std::os::unix::net::UnixListener;

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("A");
    put(&root, "Линия/Дела/Д-001/Оригинал.txt");
    put(&root, "Маяк/Дела/Д-002/Отзыв.pdf");
    let alias = root.join("Маяк/Дела/Скрыто");
    symlink(temp.path(), &alias).unwrap();
    refused(scan(&root, &scope(), &[]));
    fs::remove_file(&alias).unwrap();
    fs::hard_link(root.join("Маяк/Дела/Д-002/Отзыв.pdf"), &alias).unwrap();
    refused(scan(&root, &scope(), &[]));
    fs::remove_file(&alias).unwrap();
    let _socket = UnixListener::bind(&alias).unwrap();
    refused(scan(&root, &scope(), &[]));
}

fn update(root: &Path, config: &Value, action: &str, db: &Path) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_legalflow"));
    cmd.args(["archive", action]);
    if action != "status" {
        let source = root.with_file_name("scope.json");
        fs::write(&source, config.to_string()).unwrap();
        cmd.arg(root).arg(source);
    }
    cmd.arg("--db").arg(db).output().unwrap()
}

#[test]
fn a_rename_keeps_the_same_record_in_only_one_case() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("Работа");
    let db = temp.path().join("Индекс");
    let case = "Линия/Дела/Д-001 Иск";
    let path = format!("{case}/Отзыв.pdf");
    put(&root, &path);
    put(&root, "Маяк/Дела/Д-001 Иск/Отзыв.pdf");
    let run = |action| result(update(&root, &scope(), action, &db));
    let original = run("attach");
    let first = &original["cases"][0];
    let file = &first["files"][0];
    assert_ne!(file["id"], original["cases"][1]["files"][0]["id"]);
    let revised = format!("{case}/Отзыв ответчика.pdf");
    fs::rename(root.join(&path), root.join(&revised)).unwrap();
    let moved = run("sync");
    let doc = &moved["cases"][0]["files"][0];
    assert_eq!(file["id"], doc["id"]);
    assert_eq!(doc["history"][0]["file"]["path"], path);
    assert_eq!(doc["current"]["kind"], "moved");
    assert_eq!(doc["current"]["file"]["path"], revised);
    assert_eq!(moved["cases"][1], original["cases"][1]);
    assert_eq!(run("sync")["cases"], moved["cases"]);

    fs::write(root.join(&revised), b"xyz").unwrap();
    let changed = run("sync");
    let doc = &changed["cases"][0]["files"][0];
    assert_eq!(doc["current"]["kind"], "changed");
    assert_eq!(doc["history"][1], moved["cases"][0]["files"][0]["current"]);
    let hash = &doc["current"]["file"]["sha256"];
    assert_ne!(hash, &doc["history"][1]["file"]["sha256"]);

    let new = "Линия/Дела/Д-001 Взыскание";
    fs::rename(root.join(case), root.join(new)).unwrap();
    let renamed = run("sync");
    let current = &renamed["cases"][0];
    assert_eq!(current["path"], new);
    assert_eq!(current["previous_paths"], json!([case]));
    assert_eq!(current["id"], first["id"]);
    assert_eq!(current["files"][0]["id"], file["id"]);
    assert_eq!(run("sync")["cases"], renamed["cases"]);
    assert_eq!(
        fs::read(root.join(new).join("Отзыв ответчика.pdf")).unwrap(),
        b"xyz"
    );
}

#[test]
fn ambiguous_moves_or_a_copy_over_another_original_do_not_transfer_the_record() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("Работа");
    let db = temp.path().join("index");
    let folder = root.join("Линия/Дела/Д-001");
    put(&folder, "1.pdf");
    put(&folder, "2.pdf");
    fs::write(folder.join("2.pdf"), b"def").unwrap();
    put(&root, "Маяк/Дела/Д-001/1.pdf");
    let run = |action| result(update(&root, &scope(), action, &db));
    let before = run("attach");
    fs::remove_file(folder.join("1.pdf")).unwrap();
    fs::write(folder.join("2.pdf"), b"abc").unwrap();
    let changed = run("sync");
    let pair = &changed["cases"][0]["files"];
    assert_eq!(pair[0]["current"]["kind"], "missing");
    assert_eq!(pair[1]["current"]["kind"], "changed");
    assert_eq!(pair[1]["id"], before["cases"][0]["files"][1]["id"]);

    put(&folder, "3.pdf");
    put(&folder, "4.pdf");
    fs::remove_file(folder.join("2.pdf")).unwrap();
    let after = run("sync");
    let files = &after["cases"][0]["files"];
    assert_eq!(files.as_array().unwrap().len(), 4);
    for i in 0..2 {
        assert_eq!(files[i]["current"]["kind"], "missing");
        assert_eq!(files[i]["verify"].as_array().unwrap().len(), 2);
    }
    assert_eq!(run("sync")["cases"], after["cases"]);
    put(&folder, "1.pdf");
    let returned = run("sync");
    assert_eq!(
        returned["cases"][0]["files"][0]["current"]["kind"],
        "returned"
    );
}

#[test]
fn status_stays_available_after_an_interruption_or_a_wrong_choice_of_source() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("Работа");
    let db = temp.path().join("owner");
    put(&root, "Линия/Дела/Д-001/1.pdf");
    put(&root, "Маяк/Дела/Д-001/2.pdf");
    let call = |action| update(&root, &scope(), action, &db);
    refused(update(&root, &scope(), "attach", &root.join("db")));
    let side = temp.path().join("service-WAL");
    refused(update(&root, &scope(), "attach", &side));
    assert!(!side.exists());
    refused(call("sync"));
    let before = result(call("attach"));
    refused(call("attach"));
    let status = result(call("status"));
    assert_eq!(status["checked"], before["checked"]);
    assert_eq!(status["revision"], 1);
    assert!(!status.to_string().contains("Маяк"));
    let other = temp.path().join("Другое");
    fs::rename(root.join("Маяк"), &other).unwrap();
    let reason = |output: Output| {
        let message = String::from_utf8(output.stderr.clone()).unwrap();
        assert!(!message.contains("Маяк"));
        assert!(!message.contains("owner"));
        refused(output);
        message
    };
    assert!(reason(call("sync")).contains("Обход"));
    assert_eq!(result(call("status")), status);
    fs::rename(&other, root.join("Маяк")).unwrap();
    fs::rename(&root, &other).unwrap();
    refused(update(&other, &scope(), "sync", &db));
    refused(call("sync"));
    assert_eq!(result(call("status")), status);
    fs::rename(&other, &root).unwrap();
    let mut wrong = scope();
    wrong["clients"][0]["name"] = json!("Новый клиент");
    assert!(reason(update(&root, &wrong, "sync", &db)).contains("список разделов"));
    let journal = temp.path().join("owner-journal");
    fs::write(&journal, b"unrelated").unwrap();
    assert!(reason(call("sync")).contains("журналов"));
    assert_eq!(fs::read(&journal).unwrap(), b"unrelated");
    fs::remove_file(journal).unwrap();
    assert_eq!(result(call("status")), status);
    let current = result(call("sync"));
    assert_eq!(current["revision"], 2);
    assert_eq!(current["cases"], before["cases"]);
    fs::rename(root.join("Маяк/Дела/Д-001"), &other).unwrap();
    result(call("sync"));
    let warning = result(call("status"));
    assert_eq!(warning["missing_cases"], 1);
    assert_eq!(warning["missing_files"], 1);
}

#[test]
fn a_similar_client_name_and_equal_files_do_not_transfer_a_case_between_sections() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("Работа");
    let db = temp.path().join("index");
    let mut selection = scope();
    selection["clients"][0]["name"] = json!("МАЯК");
    let place = "Линия/Дела/Д-001";
    put(&root.join(place), "Шаблон.pdf");
    fs::create_dir_all(root.join("Маяк/Дела")).unwrap();
    let before = result(update(&root, &selection, "attach", &db));
    fs::rename(root.join(place), root.join("Маяк/Дела/Д-001")).unwrap();
    let current = result(update(&root, &selection, "sync", &db));
    let cases = &current["cases"];
    assert_eq!(cases.as_array().unwrap().len(), 2);
    assert_eq!(cases[0]["id"], before["cases"][0]["id"]);
    assert!(cases[0]["missing_since"].is_string());
    assert_ne!(cases[0]["files"][0]["id"], cases[1]["files"][0]["id"]);
    assert_eq!(cases[1]["client"], "Маяк");
    assert_eq!(cases[1]["previous_paths"], json!([]));
}

#[test]
fn renaming_a_case_keeps_last_known_path_for_a_previously_missing_file() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("Работа");
    let db = temp.path().join("index");
    let old = root.join("Линия/Дела/Д-001 Спор");
    let new = old.with_file_name("Д-001 Иск");
    put(&old, "a");
    fs::write(old.join("b"), b"other").unwrap();
    fs::create_dir_all(root.join("Маяк/Дела")).unwrap();
    let run = |action| result(update(&root, &scope(), action, &db));
    let original = run("attach");
    fs::remove_file(old.join("b")).unwrap();
    let lost = run("sync");
    fs::rename(&old, &new).unwrap();
    let seen = run("sync");
    assert_eq!(seen["cases"].as_array().unwrap().len(), 1);
    let files = &seen["cases"][0]["files"];
    assert_eq!(files[0]["id"], original["cases"][0]["files"][0]["id"]);
    assert_eq!(files[0]["current"]["kind"], "moved");
    assert_eq!(files[1], lost["cases"][0]["files"][1]);
    assert_eq!(run("sync")["cases"], seen["cases"]);
    fs::write(new.join("b"), b"other").unwrap();
    let back = run("sync");
    let found = &back["cases"][0]["files"][1];
    assert_eq!(found["id"], files[1]["id"]);
    assert_eq!(found["current"]["kind"], "returned");
}

#[test]
fn sync_must_not_silently_discard_metadata_from_a_newer_version() {
    use legalflow_storage::archive;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("Работа");
    let db = temp.path().join("index");
    put(&root, "Линия/Дела/Д-001/1.pdf");
    fs::create_dir_all(root.join("Маяк/Дела")).unwrap();
    result(update(&root, &scope(), "attach", &db));
    let saved = archive::load(&db).unwrap();
    for name in ["next", "folders", "sha256"] {
        let field = format!("\"{name}\":");
        let extra = format!("\"extra\":2,{field}");
        let changed = saved.state.replacen(&field, &extra, 1);
        assert_ne!(changed, saved.state);
        archive::replace(&db, &archive::load(&db).unwrap(), &changed).unwrap();
        refused(update(&root, &scope(), "sync", &db));
        refused(update(&root, &scope(), "status", &db));
        assert_eq!(archive::load(&db).unwrap().state, changed);
    }
}

#[test]
fn personal_overview_refreshes_without_changing_the_index_or_originals() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("Работа");
    let db = temp.path().join("Индекс");
    let first = root.join("Линия/Дела/Д-001 Иск/Отзыв.pdf");
    let second = first.with_file_name("Пояснения № 1.pdf");
    put(&root, "Линия/Дела/Д-001 Иск/Отзыв.pdf");
    put(&root, "Линия/Дела/Договоры и расчёты/Скрыто.pdf");
    put(&root, "Линия/Дела/Отложено/Скрыто.pdf");
    put(&root, "Маяк/Дела/Д-001 Иск/Мнение.pdf");
    put(&root, "Маяк/Дела/Заметки.txt");
    let mut config = restricted();
    config["clients"][1]["name"] = json!("Маяк </script><img src=x>");
    result(update(&root, &config, "attach", &db));
    let before = fs::read(&db).unwrap();
    fs::rename(&first, &second).unwrap();
    let overview = |name: &str| {
        Command::new(env!("CARGO_BIN_EXE_legalflow"))
            .args(["archive", "overview"])
            .arg(&root)
            .arg(root.with_file_name("scope.json"))
            .arg("--db")
            .arg(&db)
            .args(["--out", name])
            .output()
            .unwrap()
    };

    let page = "Опись.html";
    assert_eq!(result(overview(page))["report"], page);
    let html = fs::read_to_string(temp.path().join(page)).unwrap();
    for title in [
        "Пояснения № 1.pdf",
        "Отзыв.pdf",
        "Мнение.pdf",
        "Заметки.txt",
    ] {
        assert!(html.contains(title));
    }
    assert!(html.contains(r"\u003c/script>"));
    assert!(!html.contains("<img"));
    assert!(!html.contains("Скрыто"));
    assert!(!html.contains("{{snapshot}}"));
    for name in [
        page,
        "опись.html",
        "Опись.txt",
        "../Вне.html",
        "Работа/Внутри.html",
    ] {
        refused(overview(name));
    }
    assert_eq!(fs::read_to_string(temp.path().join(page)).unwrap(), html);
    assert_eq!(fs::read(&second).unwrap(), b"abc");
    assert!(!first.exists());
    assert!(!root.join("Внутри.html").exists());
    fs::rename(root.join("Маяк"), root.join("Отключено")).unwrap();
    refused(overview("Новый.html"));
    assert!(!temp.path().join("Новый.html").exists());
    assert_eq!(fs::read(db).unwrap(), before);
}

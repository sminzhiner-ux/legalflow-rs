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

use super::{Practice, archive, example, fs};
use std::path::Path;

fn stopped(p: &Practice, occupied: &Path) {
    let before = fs::read(&p.index).unwrap();
    let previous = p.success("status", None);
    fs::write(p.index.with_file_name("Скан 17.pdf"), b"new").unwrap();
    let marker = occupied.join("Ручное.txt");
    fs::write(&marker, b"other").unwrap();
    p.refused("sync", None);
    p.stopped(&example());
    assert_eq!(fs::read(&p.index).unwrap(), before);
    assert_eq!(p.success("status", None), previous);
    assert_eq!(fs::read(&marker).unwrap(), b"other");
    assert!(!occupied.join("01 Материалы дела").exists());
    assert_eq!(fs::read_dir(p.vault()).unwrap().count(), 0);
}

#[test]
fn a_new_directory_under_the_same_case_name_cannot_receive_the_clients_document() {
    let p = Practice::office();
    let path = &p.success("sync", None)["cases"][1]["path"];
    let case = p.root.join(path.as_str().unwrap());
    let original = p.index.with_file_name("Прежняя папка");
    fs::rename(&case, &original).unwrap();
    fs::create_dir(&case).unwrap();
    stopped(&p, &case);
    assert_eq!(fs::read_dir(&original).unwrap().count(), 1);
    fs::rename(&case, p.index.with_file_name("Чужая папка")).unwrap();
    assert_eq!(p.success("sync", None)["cases"][1]["path"], *path);
    assert_eq!(p.success("status", None)["missing_cases"], 1);
    fs::rename(&original, &case).unwrap();
    assert_eq!(p.success("sync", None)["cases"][1]["id"], 2);
    assert_eq!(p.success("status", None)["missing_cases"], 0);
    p.accepted(&example(), "recorded");
}

#[test]
fn changing_an_ancestor_but_keeping_the_original_cases_is_detected() {
    for relative in ["Северная линия", "Северная линия/Дела"] {
        let p = Practice::office();
        let path = &p.success("sync", None)["cases"][1]["path"];
        let folder = p.root.join(relative);
        let original = p.index.with_file_name("Прежний каталог");
        fs::rename(&folder, &original).unwrap();
        fs::create_dir(&folder).unwrap();
        for entry in fs::read_dir(&original).unwrap() {
            let item = entry.unwrap();
            fs::rename(item.path(), folder.join(item.file_name())).unwrap();
        }
        stopped(&p, &p.root.join(path.as_str().unwrap()));
    }
}

#[test]
fn a_matching_copy_does_not_prove_the_case_was_renamed() {
    let p = Practice::office();
    let first = &p.success("sync", None)["cases"][1];
    let case = p.root.join(first["path"].as_str().unwrap());
    let doc = "Позиция.txt";
    fs::write(case.join(doc), b"draft").unwrap();
    p.success("sync", None);
    let kept = p.index.with_file_name("Прежняя папка");
    fs::rename(&case, &kept).unwrap();
    let renamed = case.with_file_name("Д-001 Поставка");
    fs::create_dir(&renamed).unwrap();
    fs::copy(kept.join(doc), renamed.join(doc)).unwrap();
    let previous = fs::read(&p.index).unwrap();
    p.refused("sync", None);
    assert_eq!(fs::read(&p.index).unwrap(), previous);
    fs::rename(&renamed, p.index.with_file_name("Проверить")).unwrap();
    fs::rename(&kept, &renamed).unwrap();
    let result = p.success("sync", None);
    assert_eq!(result["cases"][1]["id"], first["id"]);
    let path = result["cases"][1]["path"].as_str().unwrap();
    assert!(path.ends_with("Д-001 Поставка"));
    assert_eq!(fs::read(renamed.join(doc)).unwrap(), b"draft");
}

#[test]
fn an_old_managed_catalog_remains_readable_but_cannot_vouch_for_todays_folders() {
    let p = Practice::office();
    assert_eq!(p.success("status", None)["folder_bindings"], "recorded");
    let case = &p.success("sync", None)["cases"][1]["path"];
    let saved = archive::load(&p.index).unwrap();
    let mut old = saved.state.clone();
    let start = old.find(",\"folders\":{\"sections\":").unwrap();
    let end = start + old[start..].find("}}").unwrap() + 2;
    old.replace_range(start..end, "");
    archive::replace(&p.index, &saved, &old).unwrap();
    assert_eq!(p.success("status", None)["present_cases"], 3);
    assert_eq!(p.success("status", None)["folder_bindings"], "legacy");
    stopped(&p, &p.root.join(case.as_str().unwrap()));
}

#[test]
fn a_manual_name_in_decomposed_unicode_keeps_the_same_case_and_file() {
    let p = Practice::office();
    let case = &p.success("sync", None)["cases"][2];
    let old = p.root.join(case["path"].as_str().unwrap());
    fs::write(old.join("Акт.txt"), b"decision").unwrap();
    let file = &p.success("sync", None)["cases"][2]["files"][0]["id"];
    let renamed = old.with_file_name("Д-002 Маи\u{0306}");
    fs::rename(&old, &renamed).unwrap();
    let found = &p.success("sync", None)["cases"][2];
    assert_eq!(found["id"], case["id"]);
    assert_eq!(found["files"][0]["id"], *file);
    assert_eq!(p.root.join(found["path"].as_str().unwrap()), renamed);
    fs::write(p.index.with_file_name("Скан 17.pdf"), b"incoming").unwrap();
    p.accepted(&example(), "recorded");
}

#[test]
fn replacement_on_a_known_path_stops_before_examining_the_incoming_tree() {
    let p = Practice::office();
    let case = &p.success("sync", None)["cases"][1]["path"];
    let old = p.root.join(case.as_str().unwrap());
    fs::rename(&old, p.index.with_file_name("Прежняя")).unwrap();
    fs::create_dir(&old).unwrap();
    let private = p.index.with_file_name("Иной документ.txt");
    fs::write(&private, b"private").unwrap();
    fs::hard_link(&private, old.join("Ссылка.txt")).unwrap();
    let out = p.call("sync", None);
    assert!(!out.status.success());
    assert!(out.stdout.is_empty());
    let message = String::from_utf8(out.stderr).unwrap();
    assert!(message.contains("Не подтверждены прежние папки"));
    assert!(!message.contains("Ссылка"));
}

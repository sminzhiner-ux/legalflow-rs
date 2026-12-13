use std::process::Command;

#[test]
fn acts_with_identical_titles_move_once_and_keep_unmatched_mail() {
    check_conflict("m4", "2030-01-10");
}

#[test]
fn corrected_mail_with_the_same_record_id_still_blocks_export() {
    check_conflict("m2", "2030-01-10");
}

#[test]
fn inconsistent_act_date_cannot_hide_a_disputed_hearing_time() {
    check_conflict("m4", "2030-01-11");
}

fn check_conflict(record_id: &str, date: &str) {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("acts.sqlite");
    let input = dir.path().join("input.json");
    let run = |command: &str| {
        Command::new(env!("CARGO_BIN_EXE_legalflow"))
            .arg(command)
            .arg(&input)
            .arg("--db")
            .arg(&db)
            .output()
            .unwrap()
    };
    let mut data: serde_json::Value =
        serde_json::from_str(include_str!("../../../examples/acts.json")).unwrap();
    std::fs::write(&input, data.to_string()).unwrap();
    let first = run("replay");
    assert!(first.status.success(), "{:?}", first);
    let history = String::from_utf8(first.stdout).unwrap();
    assert_eq!(history.matches("Заседание перенесено").count(), 1);
    assert!(history.lines().last().unwrap().contains("28.01.2030"));
    let mut conflict = data["reports"][2].clone();
    data["reports"] = serde_json::json!([]);
    std::fs::write(&input, data.to_string()).unwrap();
    let plan = String::from_utf8(run("replay").stdout).unwrap();
    assert!(plan.contains("На сверку") && plan.contains("m3"));
    assert!(plan.contains("Об отложении") && plan.contains("КАД"));
    let file = String::from_utf8(run("calendar").stdout).unwrap();
    assert!(file.contains("DTSTART:20300128T070000Z"));
    assert!(!file.contains("20300125"));

    conflict["record_id"] = record_id.into();
    conflict["act_date"] = date.into();
    conflict["decision"]["local"] = "2030-01-28T11:00:00".into();
    data["offset"] = 5.into();
    data["reports"] = serde_json::json!([conflict]);
    std::fs::write(&input, data.to_string()).unwrap();
    assert!(run("replay").status.success());
    let plan = String::from_utf8(run("replay").stdout).unwrap();
    assert!(!run("calendar").status.success(), "{plan}");
    if record_id == "m2" {
        assert!(plan.contains("изменилось содержимое записи источника"));
    }
    if date != "2030-01-10" {
        assert!(plan.contains("различаются даты одного акта"));
    }
    assert!(plan.contains("КАД · Определение от 10.01.2030 · 28.01.2030 10:00"));
    assert!(plan.contains("Почта · Об отложении судебного заседания · 28.01.2030 11:00"));
    assert!(plan.contains("нужна сверка"));
}

#[test]
fn no_database_uses_the_same_matching_in_both_source_orders() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("input.json");
    let run = |command: &str| {
        Command::new(env!("CARGO_BIN_EXE_legalflow"))
            .arg(command)
            .arg(&input)
            .output()
            .unwrap()
    };
    let mut data: serde_json::Value =
        serde_json::from_str(include_str!("../../../examples/acts.json")).unwrap();
    let mut files = Vec::new();
    for _ in 0..2 {
        std::fs::write(&input, data.to_string()).unwrap();
        let plan = String::from_utf8(run("replay").stdout).unwrap();
        assert_eq!(plan.matches("Заседание перенесено").count(), 1);
        assert_eq!(plan.matches("На сверку").count(), 1);
        let file = String::from_utf8(run("calendar").stdout).unwrap();
        assert!(file.contains("DTSTART:20300128T070000Z"));
        files.push(file);
        data["reports"].as_array_mut().unwrap().swap(1, 2);
    }
    assert_eq!(files[0], files[1]);
}

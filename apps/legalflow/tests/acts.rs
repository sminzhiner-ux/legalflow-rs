use std::process::Command;

#[test]
fn acts_with_identical_titles_move_once_and_keep_unmatched_mail() {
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

    conflict["record_id"] = "m4".into();
    conflict["decision"]["local"] = "2030-01-28T11:00:00".into();
    data["offset"] = 5.into();
    data["reports"] = serde_json::json!([conflict]);
    std::fs::write(&input, data.to_string()).unwrap();
    assert!(run("replay").status.success());
    let plan = String::from_utf8(run("replay").stdout).unwrap();
    assert!(plan.contains("10:00") && plan.contains("11:00"));
    assert!(plan.contains("нужна сверка"));
    assert!(!run("calendar").status.success());
}

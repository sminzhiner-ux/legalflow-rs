use std::process::Command;

#[test]
fn hearing_cli_reopens_conflict_and_calendar_does_not_import() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("demo.sqlite");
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
    let mut example: serde_json::Value =
        serde_json::from_str(include_str!("../../../examples/hearing.json")).unwrap();
    let reports = example["reports"].as_array_mut().unwrap();
    reports.truncate(2);
    reports[1]["decision"]["local"] = "2030-01-21T11:30:00".into();
    let mail = reports.pop().unwrap();
    let kad = reports[0].clone();
    std::fs::write(&input, example.to_string()).unwrap();
    assert!(!run("calendar").status.success());
    assert!(!db.exists());
    assert!(run("replay").status.success());
    example["offset"] = 1.into();
    let mut pdf = mail.clone();
    pdf["source"] = "pdf".into();
    pdf["decision"] = serde_json::json!({"kind": "unclear"});
    example["reports"] = serde_json::json!([pdf, mail]);
    std::fs::write(&input, example.to_string()).unwrap();
    let before = std::fs::read(&db).unwrap();
    let file = run("calendar");
    assert!(file.status.success());
    assert!(
        String::from_utf8(file.stdout)
            .unwrap()
            .contains("DTSTART:20300121T053000Z")
    );
    assert_eq!(before, std::fs::read(&db).unwrap());
    let first = run("replay");
    assert!(first.status.success());
    let first_plan = String::from_utf8(first.stdout).unwrap();
    assert!(first_plan.contains("10:30") && first_plan.contains("11:30"));
    assert!(first_plan.contains("данных недостаточно"));
    assert_eq!(first_plan.matches("11:30").count(), 1);
    example["reports"] = serde_json::json!([]);
    std::fs::write(&input, example.to_string()).unwrap();
    let result = run("replay");
    assert!(result.status.success());
    let plan = String::from_utf8(result.stdout).unwrap();
    assert!(plan.contains("нужна сверка"));
    assert!(plan.contains("10:30") && plan.contains("11:30"));
    assert!(!run("calendar").status.success());
    example["hearing"]["proceeding_id"] = "reversed".into();
    example["offset"] = 0.into();
    example["reports"] = serde_json::json!([mail, pdf, kad]);
    std::fs::write(&input, example.to_string()).unwrap();
    let opposite = run("replay");
    assert!(opposite.status.success());
    let opposite = String::from_utf8(opposite.stdout).unwrap();
    assert!(opposite.contains("10:30") && opposite.contains("11:30"));
    assert!(opposite.contains("данных недостаточно"));
    assert!(!run("calendar").status.success());
}

#[test]
fn hearing_cli_restart_keeps_cancellation_after_late_mail() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("test.sqlite");
    let input = dir.path().join("scenario.json");
    let run = |command: &str| {
        Command::new(env!("CARGO_BIN_EXE_legalflow"))
            .arg(command)
            .arg(&input)
            .arg("--db")
            .arg(&db)
            .output()
            .unwrap()
    };
    let mut example: serde_json::Value =
        serde_json::from_str(include_str!("../../../examples/cancelled.json")).unwrap();
    let mut old = example["reports"].as_array_mut().unwrap().pop().unwrap();
    old["source"] = "mail".into();
    std::fs::write(&input, example.to_string()).unwrap();
    assert!(run("replay").status.success());
    example["offset"] = 2.into();
    example["reports"] = serde_json::json!([old]);
    std::fs::write(&input, example.to_string()).unwrap();
    let late = run("replay");
    assert!(late.status.success());
    let plan = String::from_utf8(late.stdout).unwrap();
    assert!(plan.contains("заседание отменено"));
    assert!(!plan.contains("21.01.2030"));
    let blocked = run("calendar");
    assert_eq!(blocked.status.code(), Some(1));
    assert!(blocked.stdout.is_empty());
    assert!(
        String::from_utf8(blocked.stderr)
            .unwrap()
            .contains("Нет подтверждённого")
    );
}

#[test]
fn reports_version_and_platform() {
    let output = Command::new(env!("CARGO_BIN_EXE_legalflow"))
        .arg("--version")
        .output()
        .unwrap();
    assert!(output.status.success());
    let expected = format!(
        "LegalFlow {} ({} / {})",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH
    );
    assert_eq!(String::from_utf8(output.stdout).unwrap().trim(), expected);
}

#[test]
fn rejects_extra_arguments_without_echoing_them() {
    let output = Command::new(env!("CARGO_BIN_EXE_legalflow"))
        .args(["--version", "example-value"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert!(
        !String::from_utf8(output.stderr)
            .unwrap()
            .contains("example-value")
    );
}

#[test]
fn hearing_cli_checks_current_status_before_export() {
    let run = |command: &str, fixture: &str| {
        Command::new(env!("CARGO_BIN_EXE_legalflow"))
            .args([command, fixture])
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .output()
            .unwrap()
    };
    let active = "../../examples/hearing.json";
    let cancelled = "../../examples/cancelled.json";
    let history = run("replay", active);
    assert!(history.status.success());
    let output = String::from_utf8(history.stdout).unwrap();
    assert_eq!(output.matches("Назначено заседание").count(), 1);
    assert!(output.contains("перенесено"));
    assert!(output.lines().last().unwrap().contains("24.01.2030 14:15"));
    let calendar = run("calendar", active);
    assert!(calendar.status.success());
    let file = String::from_utf8(calendar.stdout).unwrap();
    assert!(file.contains("DTSTART:20300124T091500Z\r\n"));
    assert!(!file.contains("20300121"));
    let blocked = run("calendar", cancelled);
    assert!(!blocked.status.success());
    assert!(blocked.stdout.is_empty());
    assert!(!blocked.stderr.is_empty());
}

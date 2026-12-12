use std::process::Command;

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

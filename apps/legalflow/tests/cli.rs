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

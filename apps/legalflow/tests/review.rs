use serde_json::{Value, json};
use std::path::Path;
use std::process::{Command, Output};

fn example() -> Value {
    serde_json::from_str(include_str!("../../../examples/review.json")).unwrap()
}

fn run(dir: &Path, data: &Value, command: &str, save: bool) -> Output {
    let path = dir.join("review.json");
    std::fs::write(&path, data.to_string()).unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_legalflow"));
    cmd.arg(command).arg(path);
    if save {
        cmd.arg("--db").arg(dir.join("review.db"));
    }
    cmd.output().unwrap()
}

fn success(output: Output) -> String {
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn verified_mail_time_in_plan_and_calendar_survives_replay() {
    for save in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let replay = |d: &Value| success(run(dir.path(), d, "replay", save));
        let calendar = |d: &Value| run(dir.path(), d, "calendar", save);
        let mut data = example();
        let entries = data["reports"].as_array_mut().unwrap();
        let choice = entries.pop().unwrap();
        let mail = entries[2].clone();
        let plan = replay(&data);
        assert!(plan.contains("КАД · Определение от 10.01.2030 · 28.01.2030 10:00"));
        assert!(plan.contains("Почта · Об отложении судебного заседания · 28.01.2030 11:00"));
        assert!(!calendar(&data).status.success());

        data["reports"].as_array_mut().unwrap().push(choice);
        replay(&data);
        data["reports"].as_array_mut().unwrap().push(mail);
        let plan = replay(&data);
        assert!(plan.lines().last().unwrap().contains("28.01.2030 11:00"));
        assert!(plan.contains("Юрист А") && plan.contains("28.01.2030 10:00"));
        let file = success(calendar(&data));
        assert!(file.contains("DTSTART:20300128T080000Z"));
        assert!(file.contains("SEQUENCE:3\r\n"));
        assert!(file.contains("UID:romashka5.first.demo.session@legalflow.invalid"));
        assert!(file.replace("\r\n ", "").contains("UTC+03:00"));

        let mut cancel = data["reports"][1].clone();
        cancel["act_id"] = "a3".into();
        cancel["record_id"] = "k3".into();
        cancel["order"] = 3.into();
        cancel["decision"] = json!({"kind":"cancelled"});
        data["reports"].as_array_mut().unwrap().push(cancel);
        let plan = replay(&data);
        assert!(plan.contains("Юрист А") && plan.contains("28.01.2030 10:00"));
        assert!(plan.lines().last().unwrap().contains("отменено"));
        assert!(!calendar(&data).status.success());
    }
}

use super::{example, fs, movement, run, setup};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdout, Command, Stdio};

struct Service(Child, BufReader<ChildStdout>);

impl Service {
    fn start(root: &Path, input: &Value) -> Self {
        fs::write(root.join("source"), input.to_string()).unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_legalflow"))
            .current_dir(root)
            .env("TZ", "Pacific/Honolulu")
            .args([
                "service",
                "source",
                "--db",
                "db",
                "--mail-dir",
                "mail",
                "--clock-stdin",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let out = BufReader::new(child.stdout.take().unwrap());
        Self(child, out)
    }

    fn at(&mut self, time: &str) -> Value {
        writeln!(self.0.stdin.as_mut().unwrap(), "{time}").unwrap();
        let mut line = String::new();
        self.1.read_line(&mut line).unwrap();
        assert!(!line.is_empty(), "Служба не выдала отчёт за {time}");
        serde_json::from_str(&line).unwrap()
    }

    fn stop(mut self) {
        writeln!(self.0.stdin.as_mut().unwrap(), "stop").unwrap();
        assert!(self.0.wait().unwrap().success());
    }
}

#[test]
fn service_catches_up_once_after_shutdown_and_keeps_running() {
    let tmp = setup();
    let root = tmp.path();
    let first = run(root, &example());
    let input = movement(false, "2030-01-15T06:00:00Z");
    let mut service = Service::start(root, &input);
    let catch_up = service.at("2030-01-15T15:00:00+03:00");
    assert_eq!(catch_up["calls"], json!([first["link"]]));
    assert_eq!(catch_up["cases"][0]["mail_count"], 1);
    let messages = catch_up["received"].as_array().unwrap();
    assert_eq!(messages.len(), 1);
    let files = messages[0]["files"].as_array().unwrap();
    assert_eq!(files.len(), 1);
    let file = files[0].as_str().unwrap();
    assert!(file.contains("DTSTART:20300130T080000Z"));
    assert!(!file.contains("DTSTART:20300128"));
    service.stop();

    let mut service = Service::start(root, &input);
    for time in ["15:05", "17:59"] {
        let report = service.at(&format!("2030-01-15T{time}:00+03:00"));
        assert_eq!(report["calls"], json!([]));
        assert_eq!(report["received"], json!([]));
        assert_eq!(report["next_round"], "2030-01-15T15:00:00Z");
    }
    let evening = service.at("2030-01-15T18:00:00+03:00");
    assert_eq!(evening["calls"], json!([first["link"]]));
    assert_eq!(evening["received"], json!([]));
    service.stop();
}

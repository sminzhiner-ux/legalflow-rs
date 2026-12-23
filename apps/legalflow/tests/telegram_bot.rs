use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};

fn example(name: &str) -> Value {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples")
        .join(format!("{name}.json"));
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

fn mock() -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let log = Arc::new(Mutex::new(Vec::new()));
    let log_clone = log.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let mut reader = BufReader::new(&mut stream);
            let mut first = String::new();
            let _ = reader.read_line(&mut first);
            let mut headers = Vec::new();
            loop {
                let mut line = String::new();
                let _ = reader.read_line(&mut line);
                if line.trim().is_empty() {
                    break;
                }
                headers.push(line);
            }
            let len: usize = headers
                .iter()
                .find_map(|h| {
                    h.to_ascii_lowercase()
                        .strip_prefix("content-length:")
                        .and_then(|v| v.trim().parse().ok())
                })
                .unwrap_or(0);
            let mut body = vec![0u8; len];
            let _ = reader.read_exact(&mut body);
            let path = first.split_whitespace().nth(1).unwrap_or("").to_owned();
            log_clone
                .lock()
                .unwrap()
                .push(format!("{path}\n{}", String::from_utf8_lossy(&body)));
            let response = if path.contains("getUpdates") {
                r#"{"ok":true,"result":[{"update_id":1,"message":{"chat":{"id":42,"type":"private"},"from":{"id":42},"text":"/case Д-011/2030"}}]}"#
            } else {
                r#"{"ok":true,"result":{"message_id":1}}"#
            };
            let _ = stream.write_all(
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    response.len(),
                    response
                )
                .as_bytes(),
            );
        }
    });
    (format!("http://{addr}"), log)
}

fn run_case(dir: &std::path::Path, data: &Value) {
    let path = dir.join("case.json");
    std::fs::write(&path, data.to_string()).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_legalflow"))
        .arg("case")
        .arg(&path)
        .arg("--db")
        .arg(dir.join("test.db"))
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
}

fn copy_mail(dir: &std::path::Path) -> std::path::PathBuf {
    let mail = dir.join("mail");
    std::fs::create_dir(&mail).unwrap();
    let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/mail");
    for name in ["1.headers", "1.txt"] {
        std::fs::copy(source.join(name), mail.join(name)).unwrap();
    }
    std::fs::write(
        mail.join("inbox.json"),
        json!([{
            "uid": 1,
            "from": "guard@arbitr.ru",
            "dkim": "arbitr.ru",
            "received_at": "2030-01-15T09:01:00Z"
        }])
        .to_string(),
    )
    .unwrap();
    mail
}

fn run_service(
    dir: &std::path::Path,
    source_path: &std::path::Path,
    mail_dir: &std::path::Path,
    times: &[&str],
) -> String {
    let mut child = Command::new(env!("CARGO_BIN_EXE_legalflow"))
        .arg("service")
        .arg(source_path)
        .arg("--db")
        .arg(dir.join("test.db"))
        .arg("--mail-dir")
        .arg(mail_dir)
        .arg("--clock-stdin")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = times.join("\n");
    input.push_str("\nstop\n");
    child.stdin.as_mut().unwrap().write_all(input.as_bytes()).unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).into_owned()
}

#[test]
fn service_uses_bot_api_for_case_and_move() {
    let (base, log) = mock();
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let mut initial = example("case");
    // Первое заседание - 28 января в 10:00, а не в 11:00.
    initial["cards"][0]["kad"]["events"][39]["hearing"]["decision"]["local"] =
        json!("2030-01-28T10:00:00");
    run_case(dir, &initial);
    let mut source = initial.clone();
    // Перенос из двух учебных источников: КАД и почта в той же карточке.
    let mut event = source["cards"][0]["kad"]["events"][39].clone();
    event["id"] = json!("a41");
    event["date"] = json!("2030-01-14");
    event["hearing"]["order"] = json!(3);
    event["hearing"]["decision"]["local"] = json!("2030-01-30T11:00:00");
    source["cards"][0]["kad"]["events"]
        .as_array_mut()
        .unwrap()
        .push(event);
    source["chat"]["chat_id"] = json!(42);
    source["chat"]["user_id"] = json!(42);
    source["telegram"] = json!({"base_url": base, "token": "demo-token"});
    source["binding"] = json!({"chat_id": 42, "user_id": 42});
    let source_path = dir.join("service.json");
    std::fs::write(&source_path, source.to_string()).unwrap();
    let mail_dir = copy_mail(dir);
    let stdout = run_service(dir, &source_path, &mail_dir, &["2030-01-15T10:00:00Z"]);
    assert!(!stdout.contains("demo-token"), "токен в выводе службы");
    let guard = log.lock().unwrap();
    assert!(guard.iter().any(|r| r.contains("/botdemo-token/getUpdates")), "нет getUpdates");
    assert!(
        guard.iter().any(|r| {
            r.contains("Д-011/2030") && r.contains("lf:side:") && r.contains("lf:cal:")
        }),
        "нет сводки по команде"
    );
    let moves: Vec<_> = guard
        .iter()
        .filter(|r| r.contains("30.01.2030") && r.contains("28.01.2030"))
        .collect();
    assert_eq!(moves.len(), 1, "ожидалось одно уведомление о переносе");
    let docs: Vec<_> = guard.iter().filter(|r| r.contains("/sendDocument")).collect();
    assert_eq!(docs.len(), 1, "ожидался один обновлённый .ics");
    assert!(docs[0].contains("DTSTART:20300130T080000Z"), "нет нового DTSTART");
    assert!(
        docs[0].contains("UID:romashka11.first.demo.session@legalflow.invalid"),
        "нет UID"
    );
    assert!(docs[0].contains("SEQUENCE:3"), "SEQUENCE не вырос");
    assert!(!docs[0].contains("20300128T"), "файл содержит прежнюю дату");
    assert!(
        !guard.iter().any(|r| r.contains("secret") || r.contains("api.telegram.org")),
        "чужой адрес в запросах"
    );
    drop(guard);

    // Отмена тем же источником и перезапуск службы.
    let mut cancel_source = source.clone();
    let mut cancel = cancel_source["cards"][0]["kad"]["events"][40].clone();
    cancel["id"] = json!("a42");
    cancel["date"] = json!("2030-01-15");
    cancel["hearing"]["order"] = json!(4);
    cancel["hearing"]["decision"] = json!({"kind": "cancelled"});
    cancel["title"] = json!("Определение об отмене");
    cancel_source["cards"][0]["kad"]["events"]
        .as_array_mut()
        .unwrap()
        .push(cancel);
    let cancel_path = dir.join("cancel.json");
    std::fs::write(&cancel_path, cancel_source.to_string()).unwrap();
    let stdout = run_service(dir, &cancel_path, &mail_dir, &["2030-01-16T09:00:00Z"]);
    assert!(!stdout.contains("demo-token"), "токен в выводе после отмены");
    let guard = log.lock().unwrap();
    let cancels: Vec<_> = guard
        .iter()
        .filter(|r| r.contains("Отменено") && r.contains("30.01.2030"))
        .collect();
    assert_eq!(cancels.len(), 1, "ожидалось одно сообщение об отмене");
    assert_eq!(
        guard.iter().filter(|r| r.contains("/sendDocument")).count(),
        1,
        "отмена не должна давать новый .ics"
    );
    drop(guard);
    // Повтор после перезапуска не дублирует отмену и файл.
    let _ = run_service(dir, &cancel_path, &mail_dir, &["2030-01-16T12:00:00Z"]);
    let guard = log.lock().unwrap();
    assert_eq!(
        guard
            .iter()
            .filter(|r| r.contains("Отменено") && r.contains("30.01.2030"))
            .count(),
        1,
        "отмена продублирована после перезапуска"
    );
    assert_eq!(
        guard.iter().filter(|r| r.contains("/sendDocument")).count(),
        1,
        "файл продублирован после перезапуска"
    );
}

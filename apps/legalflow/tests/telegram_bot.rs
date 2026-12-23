use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};

fn example(name: &str) -> Value {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples").join(format!("{name}.json"));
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
                if line.trim().is_empty() { break; }
                headers.push(line);
            }
            let len: usize = headers.iter().find_map(|h| h.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse().ok())).unwrap_or(0);
            let mut body = vec![0u8; len];
            let _ = reader.read_exact(&mut body);
            let path = first.split_whitespace().nth(1).unwrap_or("").to_owned();
            log_clone.lock().unwrap().push(format!("{path}\n{}", String::from_utf8_lossy(&body)));
            let response = if path.contains("getUpdates") {
                r#"{"ok":true,"result":[{"update_id":1,"message":{"chat":{"id":42,"type":"private"},"from":{"id":42},"text":"/case Д-011/2030"}}]}"#
            } else {
                r#"{"ok":true,"result":{"message_id":1}}"#
            };
            let _ = stream.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", response.len(), response).as_bytes());
        }
    });
    (format!("http://{addr}"), log)
}

fn run_case(dir: &std::path::Path, data: &Value) {
    let path = dir.join("case.json");
    std::fs::write(&path, data.to_string()).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_legalflow")).arg("case").arg(&path).arg("--db").arg(dir.join("test.db")).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
}

#[test]
fn service_uses_bot_api_for_case_and_move() {
    let (base, log) = mock();
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    run_case(dir, &example("case"));
    let mut source = example("case");
    // Перенос из двух учебных источников: КАД и почта (mail) в той же карточке.
    let mut event = source["cards"][0]["kad"]["events"][39].clone();
    event["id"] = json!("a41");
    event["date"] = json!("2030-01-14");
    event["hearing"]["order"] = json!(3);
    event["hearing"]["decision"]["local"] = json!("2030-01-30T11:00:00");
    source["cards"][0]["kad"]["events"].as_array_mut().unwrap().push(event);
    source["chat"]["chat_id"] = json!(42);
    source["chat"]["user_id"] = json!(42);
    source["telegram"] = json!({"base_url": base, "token": "demo-token"});
    source["binding"] = json!({"chat_id": 42, "user_id": 42});
    let source_path = dir.join("service.json");
    std::fs::write(&source_path, source.to_string()).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_legalflow"))
        .arg("service").arg(&source_path).arg("--db").arg(dir.join("test.db"))
        .arg("--mail-dir").arg(dir.join("missing"))
        .arg("--clock-stdin")
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    child.stdin.as_mut().unwrap().write_all(b"2030-01-15T09:00:00Z\nstop\n").unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(!String::from_utf8_lossy(&out.stdout).contains("demo-token"));
    let log = log.lock().unwrap();
    assert!(log.iter().any(|r| r.contains("/botdemo-token/getUpdates")), "нет getUpdates");
    assert!(log.iter().any(|r| r.contains("Д-011/2030") && r.contains("lf:side:")), "нет сводки по команде");
    let move_msg = log.iter().find(|r| r.contains("30.01.2030") && r.contains("28.01.2030"));
    assert!(move_msg.is_some(), "нет одного уведомления о переносе: {:?}", log);
    let docs: Vec<_> = log.iter().filter(|r| r.contains("/sendDocument")).collect();
    assert_eq!(docs.len(), 1, "ожидался один обновлённый .ics: {:?}", log);
    assert!(docs[0].contains("DTSTART:20300130T080000Z"));
    assert!(docs[0].contains("UID:romashka11.first.demo.session@legalflow.invalid"));
    assert!(!docs[0].contains("20300128T"));
    assert!(!log.iter().any(|r| r.contains("secret") || r.contains("api.telegram.org")));
}

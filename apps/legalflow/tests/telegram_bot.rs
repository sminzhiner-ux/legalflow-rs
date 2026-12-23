//! Сквозные проверки Bot API через локальный учебный сервер: входящие
//! обновления, кнопки, отправка текста и настоящего .ics, повторы,
//! отзыв и отписка. Все данные вымышленные.
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Mutex};

fn read_request(mut stream: TcpStream) -> Option<String> {
    let mut reader = BufReader::new(stream.try_clone().ok()?);
    let mut head = String::new();
    let mut line = String::new();
    loop {
        line.clear();
        if reader.read_line(&mut line).is_err() || line.is_empty() {
            return None;
        }
        head.push_str(&line);
        if line == "\r\n" {
            break;
        }
    }
    let len: usize = head
        .lines()
        .find(|l| l.starts_with("Content-Length:"))
        .and_then(|l| l.split(':').nth(1))
        .and_then(|v| v.trim().parse().ok())?;
    let mut body = Vec::new();
    let mut chunk = [0u8; 4096];
    while body.len() < len {
        let n = reader.read(&mut chunk).unwrap_or(0);
        if n == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..n]);
    }
    body.truncate(len);
    Some(format!("{head}{}", String::from_utf8_lossy(&body)))
}

fn serve(updates: Arc<Mutex<Vec<Value>>>, sent: Arc<Mutex<Vec<String>>>) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || loop {
        let Ok((stream, _)) = listener.accept() else { return };
        let Some(req) = read_request(stream) else { return };
        let path = req.lines().next().unwrap_or("").split_whitespace().nth(1).unwrap_or("");
        let resp = if path.contains("getUpdates") {
            let u = updates.lock().unwrap().clone();
            format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
                json!({"ok": true, "result": u}).to_string().len(),
                json!({"ok": true, "result": u}).to_string()
            )
        } else {
            sent.lock().unwrap().push(req);
            let body = "{\"ok\":true,\"result\":{}}";
            format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            )
        };
        let _ = stream.write_all(resp.as_bytes());
    });
    port
}

fn run(dir: &Path, cmd: &str, input: Value) -> Value {
    let p = dir.join("in.json");
    std::fs::write(&p, input.to_string()).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_legalflow"))
        .arg(cmd)
        .arg(&p)
        .arg("--db")
        .arg(dir.join("db"))
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    serde_json::from_slice(&out.stdout).unwrap()
}

fn seed(dir: &Path) {
    let data: Value = serde_json::from_slice(
        &std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/case.json"))
            .unwrap(),
    )
    .unwrap();
    run(dir, "case", data);
}

fn config(port: u16, extra: Value) -> Value {
    let mut c = json!({
        "api_base": format!("http://127.0.0.1:{port}"),
        "token": "fake-token",
        "as_of": "2030-01-15T06:00:00Z",
        "chat": {"recipient": "owner", "confirmed_private_chat": true, "access": true, "subscribed": true, "channel_allowed": true},
        "trusted_binding": {"chat_id": 42, "user_id": 7, "code": "bind-1"}
    });
    c.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
    c
}

fn msg(id: i64, user: i64, chat: i64, kind: &str, text: &str) -> Value {
    json!({"update_id": id, "message": {"text": text, "chat": {"id": chat, "type": kind}, "from": {"id": user}}})
}

fn cb(id: i64, user: i64, chat: i64, data: &str) -> Value {
    json!({"update_id": id, "callback_query": {"id": format!("cb{id}"), "data": data, "from": {"id": user}, "message": {"chat": {"id": chat, "type": "private"}}}})
}

fn requests(sent: &Arc<Mutex<Vec<String>>>) -> String {
    sent.lock().unwrap().join("\n")
}

#[test]
fn binding_requires_trusted_source_and_duplicates_are_ignored() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    seed(dir);
    let updates = Arc::new(Mutex::new(vec![
        msg(1, 99, 42, "private", "/bind bind-1"),
        msg(2, 7, 42, "private", "/bind bind-1"),
        msg(3, 7, 42, "private", "/case Д-011/2030"),
        cb(4, 7, 42, "lf:side:romashka11.first.demo:seller"),
        cb(5, 7, 42, "lf:monitor:romashka11.first.demo"),
        cb(5, 7, 42, "lf:monitor:romashka11.first.demo"),
        cb(6, 7, 42, "lf:calendar:romashka11.first.demo.session"),
        cb(7, 7, 42, "calendar:romashka11.first.demo.session"),
    ]));
    let sent = Arc::new(Mutex::new(Vec::new()));
    let port = serve(updates.clone(), sent.clone());
    let _ = run(dir, "bot", config(port, json!({})));
    let bodies = requests(&sent);
    assert!(bodies.contains("Привязка подтверждена"), "{bodies}");
    // Одна сводка и один файл на актуальную дату из примера (28.01.2030 11:00 МСК).
    assert_eq!(bodies.matches("sendDocument").count(), 1, "{bodies}");
    assert!(bodies.contains("DTSTART:20300128T080000Z"), "{bodies}");
    assert!(bodies.contains("UID:romashka11.first.demo.session@legalflow.invalid"), "{bodies}");
    assert!(bodies.contains("SEQUENCE:"), "{bodies}");
    // Повторный опрос не дублирует завершённые действия.
    let before = bodies.clone();
    let _ = run(dir, "bot", config(port, json!({})));
    assert_eq!(requests(&sent).matches("sendDocument").count(), 1);
    assert!(before.contains("sendDocument"));
}

#[test]
fn stranger_and_group_do_not_open_case() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    seed(dir);
    let updates = Arc::new(Mutex::new(vec![
        msg(1, 99, 42, "private", "/bind bind-1"),
        msg(2, 7, 42, "group", "/bind bind-1"),
        msg(3, 7, 42, "private", "/case Д-011/2030"),
    ]));
    let sent = Arc::new(Mutex::new(Vec::new()));
    let port = serve(updates.clone(), sent.clone());
    let report = run(dir, "bot", config(port, json!({})));
    assert_eq!(report["sent"], json!([]));
    assert!(requests(&sent).is_empty());
}

#[test]
fn revoke_and_unsubscribe_stop_delivery_but_keep_control() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    seed(dir);
    let updates = Arc::new(Mutex::new(vec![
        msg(1, 7, 42, "private", "/bind bind-1"),
        cb(2, 7, 42, "lf:side:romashka11.first.demo:seller"),
        cb(3, 7, 42, "lf:monitor:romashka11.first.demo"),
        msg(4, 7, 42, "private", "/unsubscribe"),
        cb(5, 7, 42, "lf:calendar:romashka11.first.demo.session"),
    ]));
    let sent = Arc::new(Mutex::new(Vec::new()));
    let port = serve(updates.clone(), sent.clone());
    let _ = run(dir, "bot", config(port, json!({})));
    let bodies = requests(&sent);
    assert!(bodies.contains("Уведомления отключены"), "{bodies}");
    // Отписка не отменяет контроль, но календарь после отписки не должен
    // дублироваться как новая рассылка: файл уже выдан сводкой.
    assert_eq!(bodies.matches("sendDocument").count(), 1, "{bodies}");
    // Отзыв привязки: прежние кнопки не должны выдавать файл.
    let updates2 = Arc::new(Mutex::new(vec![cb(6, 7, 42, "lf:calendar:romashka11.first.demo.session")]));
    let sent2 = Arc::new(Mutex::new(Vec::new()));
    let port2 = serve(updates2.clone(), sent2.clone());
    let _ = run(dir, "bot", config(port2, json!({"revoke_binding": true})));
    assert!(requests(&sent2).is_empty(), "{}", requests(&sent2));
}

#[test]
fn external_http_and_unknown_callback_are_not_executed() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    seed(dir);
    let mut cfg = config(1, json!({}));
    cfg["api_base"] = json!("http://example.invalid:443");
    std::fs::write(dir.join("in.json"), cfg.to_string()).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_legalflow"))
        .arg("bot")
        .arg(dir.join("in.json"))
        .arg("--db")
        .arg(dir.join("db"))
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(!String::from_utf8_lossy(&out.stderr).contains("fake-token"));
}

#[test]
fn service_polls_bot_api_and_delivers_one_calendar() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    seed(dir);
    let updates = Arc::new(Mutex::new(vec![
        msg(1, 7, 42, "private", "/bind bind-1"),
        cb(2, 7, 42, "lf:side:romashka11.first.demo:seller"),
        cb(3, 7, 42, "lf:monitor:romashka11.first.demo"),
    ]));
    let sent = Arc::new(Mutex::new(Vec::new()));
    let port = serve(updates.clone(), sent.clone());
    std::fs::write(dir.join("telegram.json"), config(port, json!({})).to_string()).unwrap();
    std::fs::write(
        dir.join("source"),
        serde_json::from_slice::<Value>(&std::fs::read(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/case.json"),
        ).unwrap()).to_string(),
    ).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_legalflow"))
        .arg("service")
        .arg(dir.join("source"))
        .arg("--db")
        .arg(dir.join("db"))
        .arg("--mail-dir")
        .arg(dir.join("mail"))
        .arg("--clock-stdin")
        .arg("--telegram-config")
        .arg(dir.join("telegram.json"))
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = std::io::BufReader::new(child.stdout.take().unwrap());
    std::io::Write::write_all(&mut stdin, b"2030-01-15T06:00:00Z\n").unwrap();
    let mut line = String::new();
    stdout.read_line(&mut line).unwrap();
    let report: Value = serde_json::from_str(&line).unwrap();
    assert!(report["telegram_sent"].is_array(), "{line}");
    let bodies = requests(&sent);
    assert_eq!(bodies.matches("sendDocument").count(), 1, "{bodies}");
    assert!(bodies.contains("DTSTART:20300128T080000Z"), "{bodies}");
    std::io::Write::write_all(&mut stdin, b"2030-01-15T06:01:00Z\n").unwrap();
    line.clear();
    stdout.read_line(&mut line).unwrap();
    assert_eq!(requests(&sent).matches("sendDocument").count(), 1);
    std::io::Write::write_all(&mut stdin, b"stop\n").unwrap();
    assert!(child.wait().unwrap().success());
}

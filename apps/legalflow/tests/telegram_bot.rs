use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Mutex};

fn read_request(mut s: TcpStream) -> Option<String> {
    let mut buf = Vec::new(); let mut chunk = [0u8; 4096];
    loop {
        let n = s.read(&mut chunk).unwrap_or(0); if n == 0 { break; }
        buf.extend_from_slice(&chunk[..n]);
        if buf.windows(4).any(|w| w == b"\r\n\r\n") { break; }
    }
    let head = String::from_utf8_lossy(&buf);
    let len: usize = head.lines().find(|l| l.starts_with("Content-Length:"))?.split(':').nth(1)?.trim().parse().ok()?;
    let mut body = String::new();
    while body.len() < len { let mut c=[0u8;4096]; let n=s.read(&mut c).unwrap_or(0); if n==0 { break; } body.push_str(&String::from_utf8_lossy(&c[..n])); }
    format!("{head}\r\n{body}")
}
fn serve(updates: Arc<Mutex<Vec<Value>>>, sent: Arc<Mutex<Vec<String>>>) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || loop {
        let Ok((s,_)) = listener.accept() else { return };
        let Some(req) = read_request(s) else { return };
        let path = req.lines().next().unwrap_or("").split_whitespace().nth(1).unwrap_or("");
        let resp = if path.contains("getUpdates") {
            let u = updates.lock().unwrap().clone();
            format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\r\n{}", json!({"ok":true,"result":u}).to_string())
        } else {
            sent.lock().unwrap().push(req);
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\r\n{\"ok\":true,\"result\":{}}".to_string()
        };
        let _ = s.write_all(resp.as_bytes());
    });

    // This helper is flawed; tests set port by reading? We'll use a static atomic.
    port
}


fn run(dir: &Path, cmd: &str, input: Value) -> Value {
    let p = dir.join("in.json"); std::fs::write(&p, input.to_string()).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_legalflow")).arg(cmd).arg(&p).arg("--db").arg(dir.join("db")).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    serde_json::from_slice(&out.stdout).unwrap()
}
fn seed(dir: &Path) {
    let data: Value = serde_json::from_slice(&std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/case.json")).unwrap()).unwrap();
    run(dir, "case", data);
}
fn config(port: u16, updates: Vec<Value>, extra: Value) -> Value {
    let mut c = json!({"api_base": format!("http://127.0.0.1:{port}"), "token": "fake-token", "as_of": "2030-01-15T06:00:00Z", "chat": {"recipient":"owner","confirmed_private_chat":true,"access":true,"subscribed":true,"channel_allowed":true}, "trusted_binding": {"chat_id": 42, "user_id": 7, "code": "bind-1"}});
    c.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());

    c
}
fn msg(id: i64, user: i64, chat: i64, kind: &str, text: &str) -> Value {
    json!({"update_id": id, "message": {"text": text, "chat": {"id": chat, "type": kind}, "from": {"id": user}}})
}
fn cb(id: i64, user: i64, chat: i64, data: &str) -> Value {
    json!({"update_id": id, "callback_query": {"id": format!("cb{id}"), "data": data, "from": {"id": user}, "chat": {"id": chat, "type": "private"}}})
}

#[test]
fn binding_requires_trusted_source_and_duplicates_are_ignored() {
    let tmp = tempfile::tempdir().unwrap(); let dir = tmp.path(); seed(dir);
    let updates = Arc::new(Mutex::new(vec![
        msg(1, 99, 42, "private", "/bind wrong"),
        msg(2, 7, 42, "private", "/bind bind-1"),
        cb(3, 7, 42, "lf:calendar:romashka11.first.demo.session"),
        cb(3, 7, 42, "lf:calendar:romashka11.first.demo.session"),
        cb(4, 7, 42, "calendar:romashka11.first.demo.session"),
    ]));
    let sent = Arc::new(Mutex::new(Vec::new()));
    let port = serve(updates.clone(), sent.clone());

    let _ = run(dir, "bot", config(port, vec![], json!({})));
    // second poll: same updates should not re-send (dedup by update_id)
    let _ = run(dir, "bot", config(port, vec![], json!({})));
    let bodies = sent.lock().unwrap().join("\n");
    assert!(bodies.contains("Привязка подтверждена"), "{bodies}");
    assert_eq!(bodies.matches("sendDocument").count(), 1, "{bodies}");
    assert!(!bodies.contains("sendDocument") || bodies.matches("DTSTART:20300128T080000Z").count() >= 1 || bodies.contains("hearing.ics"));
}
#[test]
fn stranger_and_group_do_not_open_case() {
    let tmp = tempfile::tempdir().unwrap(); let dir = tmp.path(); seed(dir);
    let updates = Arc::new(Mutex::new(vec![
        msg(1, 99, 42, "private", "/bind bind-1"),
        msg(2, 7, 42, "group", "/bind bind-1"),
    ]));
    let sent = Arc::new(Mutex::new(Vec::new()));
    let port = serve(updates.clone(), sent.clone());

    let report = run(dir, "bot", config(port, vec![], json!({})));
    assert_eq!(report["sent"], json!([]));
}



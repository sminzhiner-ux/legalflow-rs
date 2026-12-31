//! Настоящий процесс service и локальный HTTP. До ответа можно подать
//! следующий такт и прочитать результат приёма с независимого соединения.
use super::{example, fs, identity, movement};
use legalflow_storage::Store;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

const LINK: &str = "https://kad.arbitr.ru/Card/romashka11.first.demo";
const EARLY: &str = "2030-01-15T06:00:00Z";
const NOON: &str = "2030-01-15T09:05:00Z";
const LATE: &str = "2030-01-15T15:10:00Z";
const WAIT: Duration = Duration::from_secs(6);

struct Service {
    root: PathBuf,
    child: Child,
    server: TcpListener,
    reports: Receiver<String>,
}

fn policy() -> Value {
    json!({"owner":17,"private_chat":17,"since":100,"cases":{
        (LINK):{"since":100,"subscribed":true}
    }})
}

fn command(id: i64, query: &str) -> Value {
    json!({"update_id":id,"message":{"date":101,"from":{"id":17,"is_bot":false},
        "chat":{"type":"private","id":17},"text":format!("/lf40 {query}")}})
}

fn button(id: i64, key: &str) -> Value {
    json!({"update_id":id,"callback_query":{"id":"query","from":{"id":17,"is_bot":false},
        "message":{"date":102,"chat":{"type":"private","id":17}},"data":key}})
}

fn reply(mut socket: TcpStream, data: Value) {
    let data = data.to_string();
    write!(
        socket,
        "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{data}",
        data.len()
    )
    .unwrap();
}

fn accepted(socket: TcpStream) {
    reply(
        socket,
        json!({"ok":true,"result":{"message_id":1,"chat":{"id":17}}}),
    );
}

fn key(message: &Value, label: &str) -> String {
    let rows = message["reply_markup"]["inline_keyboard"]
        .as_array()
        .unwrap();
    let row = rows
        .iter()
        .find(|r| r[0]["text"].as_str().unwrap().contains(label))
        .unwrap();
    row[0]["callback_data"].as_str().unwrap().into()
}

impl Service {
    fn start(root: PathBuf) -> Self {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        server.set_nonblocking(true).unwrap();
        let port = server.local_addr().unwrap().port().to_string();
        let mut command = Command::new(env!("CARGO_BIN_EXE_legalflow"));
        if root.join("render.sock").exists() {
            command
                .env("LEGALFLOW_KAD_PAGES", &root)
                .env("LEGALFLOW_KAD_SOCKET", root.join("render.sock"));
        }
        let mut child = command
            .current_dir(&root)
            .args([
                "service",
                "source",
                "--db",
                "db",
                "--mail-dir",
                "mail",
                "--clock-stdin",
                "--telegram-mock",
                "rights",
                &port,
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let out = BufReader::new(child.stdout.take().unwrap());
        let (send, reports) = channel();
        std::thread::spawn(move || {
            for line in out.lines().map_while(Result::ok) {
                if send.send(line).is_err() {
                    return;
                }
            }
        });
        Self {
            root,
            child,
            server,
            reports,
        }
    }

    fn report(&self) -> Value {
        let line = self.reports.recv_timeout(WAIT).expect("Нет ответа службы");
        assert!(!line.contains("Д-011") && !line.contains("botExample"));
        serde_json::from_str(&line).unwrap()
    }

    fn tick(&mut self, at: &str) {
        writeln!(self.child.stdin.as_mut().unwrap(), "{at}").unwrap();
        assert_eq!(self.report()["as_of"], at);
    }

    fn done(&self) {
        assert_eq!(self.report()["telegram"], false);
    }

    fn stop(mut self) -> PathBuf {
        writeln!(self.child.stdin.as_mut().unwrap(), "stop").unwrap();
        let output = self.child.wait_with_output().unwrap();
        assert!(output.status.success());
        let err = String::from_utf8_lossy(&output.stderr);
        for secret in ["botExample", "Д-011", "private-text", "/sendDocument"] {
            assert!(!err.contains(secret));
        }
        self.root
    }

    fn request(&self, method: &str) -> (TcpStream, String) {
        let start = Instant::now();
        let socket = loop {
            if let Ok((socket, _)) = self.server.accept() {
                break socket;
            }
            assert!(start.elapsed() < WAIT, "Нет вызова {method}");
            std::thread::sleep(Duration::from_millis(5));
        };
        socket.set_nonblocking(false).unwrap();
        socket.set_read_timeout(Some(WAIT)).unwrap();
        let mut input = BufReader::new(socket);
        let mut line = String::new();
        input.read_line(&mut line).unwrap();
        assert!(
            line.starts_with(&format!("POST /botExample/{method} ")),
            "{method}"
        );
        let mut len = 0;
        loop {
            line.clear();
            assert!(input.read_line(&mut line).unwrap() > 0);
            if line == "\r\n" {
                break;
            }
            if let Some(n) = line.to_lowercase().strip_prefix("content-length:") {
                len = n.trim().parse().unwrap();
            }
        }
        let mut data = vec![0; len];
        input.read_exact(&mut data).unwrap();
        (input.into_inner(), String::from_utf8(data).unwrap())
    }

    fn updates(&self, events: Value) -> i64 {
        let (socket, body) = self.request("getUpdates");
        reply(socket, json!({"ok":true,"result":events}));
        serde_json::from_str::<Value>(&body).unwrap()["offset"]
            .as_i64()
            .unwrap()
    }

    fn answer(&self) {
        reply(
            self.request("answerCallbackQuery").0,
            json!({"ok":true,"result":true}),
        );
    }

    fn text(&self) -> Value {
        let (socket, data) = self.request("sendMessage");
        let body: Value = serde_json::from_str(&data).unwrap();
        assert_eq!(body["chat_id"], 17);
        accepted(socket);
        body
    }

    fn file(&self, expected: &str) -> String {
        let (socket, file) = self.request("sendDocument");
        assert!(file.contains("name=\"chat_id\"\r\n\r\n17\r\n"));
        assert!(file.contains("filename=\"hearing.ics\""));
        assert!(file.contains("BEGIN:VCALENDAR") && file.contains("END:VCALENDAR"));
        assert!(file.contains(expected));
        accepted(socket);
        file
    }

    fn change(&self, cancelled: bool) {
        let mut data = movement(cancelled, NOON);
        first(&mut data);
        fs::write(self.root.join("source"), data.to_string()).unwrap();
    }

    fn rights(&self, value: Value) {
        fs::write(self.root.join("rights"), value.to_string()).unwrap();
    }

    fn click(&mut self, id: i64, data: &str) {
        self.tick(EARLY);
        self.updates(json!([button(id, data)]));
        self.answer();
    }
}

fn first(data: &mut Value) {
    let events = &mut data["cards"][0]["kad"]["events"];
    events[39]["hearing"]["decision"]["local"] = json!("2030-01-28T10:00:00");
}

#[cfg(unix)]
#[test]
fn browser_must_match_the_grant_before_menu_and_after_click() {
    use std::os::unix::net::UnixListener;

    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let data = example();
    fs::write(root.join("source"), data.to_string()).unwrap();
    fs::write(root.join("rights"), policy().to_string()).unwrap();
    fs::write(root.join("romashka11.first.demo.html"), "page").unwrap();
    let server = UnixListener::bind(root.join("render.sock")).unwrap();
    let mut card = data["cards"][0].clone();
    card["link"] = json!(LINK);
    let mut wrong = card.clone();
    wrong["number"] = json!("Д-999/2030");
    let mut changed = card.clone();
    changed["parties"][0]["name"] = json!("Лилия");
    let renderer = std::thread::spawn(move || {
        for row in [wrong, card, changed] {
            let (mut socket, _) = server.accept().unwrap();
            let mut input = Vec::new();
            socket.read_to_end(&mut input).unwrap();
            assert_eq!(input, b"\0page");
            let reply = json!({"card":row});
            write!(socket, "<pre>{reply}</pre>").unwrap();
        }
    });
    let mut bot = Service::start(root.into());
    bot.tick(EARLY);
    bot.updates(json!([command(1, LINK)]));
    let first = bot.text();
    assert!(!first.to_string().contains("999"));
    assert!(!first.to_string().contains("Ромашка"));
    bot.done();
    bot.tick(EARLY);
    bot.updates(json!([command(2, LINK)]));
    let party = key(&bot.text(), "Ромашка");
    bot.done();
    bot.click(3, &party);
    let last = bot.text();
    assert!(!last.to_string().contains("Лилия"));
    bot.done();
    bot.stop();
    renderer.join().unwrap();
    let mut db = Store::open(&root.join("db")).unwrap();
    assert!(db.case_session().unwrap().keys().unwrap().is_empty());
}

fn prepare(tmp: &tempfile::TempDir) -> (Service, String) {
    let root = tmp.path();
    let mut data = example();
    first(&mut data);
    fs::write(root.join("source"), data.to_string()).unwrap();
    fs::write(root.join("rights"), policy().to_string()).unwrap();
    let mut bot = Service::start(root.into());
    bot.tick(EARLY);
    let mut stranger = command(1, LINK);
    stranger["message"]["from"]["id"] = json!(18);
    let mut group = command(2, LINK);
    group["message"]["chat"]["type"] = json!("group");
    let mut old = command(3, LINK);
    old["message"]["date"] = json!(99);
    let mut next = command(5, "Д-011/2030");
    let start = EARLY.parse::<chrono::DateTime<chrono::Utc>>().unwrap();
    next["message"]["date"] = json!(start.timestamp() + 1);
    bot.updates(json!([stranger, group, old, button(4, "monitor"), next]));
    bot.answer();
    let party = key(&bot.text(), "Ромашка");
    bot.done();
    bot.click(6, &party);
    let mode = key(&bot.text(), "Взять на контроль");
    bot.done();
    (bot, mode)
}

fn monitor(tmp: &tempfile::TempDir) -> (Service, String, String) {
    let (mut bot, mode) = prepare(tmp);
    bot.click(7, &mode);
    let summary = bot.text();
    assert!(summary["text"].as_str().unwrap().contains("Первая сводка"));
    let file = bot.file("DTSTART:20300128T070000Z");
    bot.done();
    bot.tick(EARLY);
    assert_eq!(bot.updates(json!([button(7, &mode), button(8, &mode)])), 8);
    bot.answer();
    bot.done();
    (bot, key(&summary, "В календарь"), file)
}

#[test]
fn first_mail_after_regrant_survives_the_first_sweep_on_restart() {
    for period in ["active", "case", "chat"] {
        mail_on_restart(period);
    }
}

fn mail_on_restart(period: &str) {
    let tmp = tempfile::tempdir().unwrap();
    let (mut bot, _, _) = monitor(&tmp);
    let mut revoked = policy();
    revoked["cases"] = json!({});
    bot.rights(revoked);
    bot.tick(EARLY);
    bot.updates(json!([]));
    bot.done();
    let root = bot.stop();

    let mut restored = policy();
    let received = NOON.parse::<chrono::DateTime<chrono::Utc>>().unwrap();
    let future = received.timestamp() + 120;
    restored["cases"][LINK]["since"] = json!(received.timestamp() - 60);
    match period {
        "case" => restored["cases"][LINK]["since"] = json!(future),
        "chat" => restored["since"] = json!(future),
        "active" => (),
        _ => unreachable!(),
    }
    fs::write(root.join("rights"), restored.to_string()).unwrap();
    let mail = root.join("mail");
    fs::create_dir(&mail).unwrap();
    let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/mail");
    fs::copy(source.join("1.headers"), mail.join("44.headers")).unwrap();
    let letter = fs::read_to_string(source.join("1.txt"))
        .unwrap()
        .lines()
        .filter(|line| !line.starts_with("Заседание:"))
        .collect::<Vec<_>>()
        .join("\n")
        .replace("об отложении", "об ознакомлении");
    fs::write(mail.join("44.txt"), &letter).unwrap();
    let mut letters = vec![json!({
        "uid":44,"from":"guard@arbitr.ru","dkim":"arbitr.ru","received_at":NOON
    })];
    fs::write(mail.join("inbox.json"), json!(letters).to_string()).unwrap();

    let mut bot = Service::start(root);
    bot.tick("2030-01-15T09:06:00Z");
    if period == "chat" {
        assert!(bot.report()["telegram"].is_null());
    } else {
        bot.updates(json!([]));
        if period == "active" {
            let message = bot.text();
            let text = message["text"].as_str().unwrap();
            assert!(text.contains("об ознакомлении"));
        }
        bot.done();
    }
    let mut bot = Service::start(bot.stop());
    bot.tick("2030-01-15T09:07:00Z");
    bot.updates(json!([]));
    bot.done();
    fs::copy(source.join("1.headers"), mail.join("45.headers")).unwrap();
    let next = letter.replace("a41", "a42");
    let next = next.replace("ознакомлении", "истребовании");
    fs::write(mail.join("45.txt"), next).unwrap();
    letters.push(json!({
        "uid":45,"from":"guard@arbitr.ru","dkim":"arbitr.ru","received_at":"2030-01-15T09:07:30Z"
    }));
    fs::write(mail.join("inbox.json"), json!(letters).to_string()).unwrap();
    bot.tick("2030-01-15T09:08:00Z");
    bot.updates(json!([]));
    let message = bot.text();
    let text = message["text"].as_str().unwrap();
    assert!(text.contains("об истребовании"));
    assert!(!text.contains("об ознакомлении"));
    bot.done();
    bot.tick("2030-01-15T09:09:00Z");
    bot.updates(json!([]));
    bot.done();
    let root = bot.stop();
    let mut db = Store::open(&root.join("db")).unwrap();
    let tx = db.case_session().unwrap();
    let seen = tx.mail_receipts().unwrap();
    assert_eq!(seen, vec![(44, None), (45, None)]);
}

#[test]
fn move_once_and_request_current_file_from_the_first_message() {
    let tmp = tempfile::tempdir().unwrap();
    let (bot, calendar, first) = monitor(&tmp);
    bot.change(false);
    let mut bot = Service::start(bot.stop());
    bot.tick(NOON);
    assert_eq!(bot.updates(json!([])), 9);
    let text = bot.text();
    for date in ["28.01.2030 10:00", "30.01.2030 11:00"] {
        assert!(text["text"].as_str().unwrap().contains(date));
    }
    let moved = bot.file("DTSTART:20300130T080000Z");
    let uid = first.lines().find(|s| s.starts_with("UID:")).unwrap();
    assert!(moved.contains(uid));
    assert!(first.contains("SEQUENCE:2\r\n") && moved.contains("SEQUENCE:3\r\n"));
    bot.done();
    let mail = tmp.path().join("mail");
    fs::create_dir(&mail).unwrap();
    let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/mail");
    let mut letters = Vec::new();
    for id in [2, 4] {
        for ext in ["txt", "headers"] {
            fs::copy(
                source.join(format!("2.{ext}")),
                mail.join(format!("{id}.{ext}")),
            )
            .unwrap();
        }
        letters
            .push(json!({"uid":id,"from":"guard@arbitr.ru","dkim":"arbitr.ru","received_at":NOON}));
    }
    fs::write(mail.join("inbox.json"), json!(letters).to_string()).unwrap();
    bot.tick("2030-01-15T09:10:00Z");
    bot.updates(json!([button(9, &calendar), button(10, &calendar)]));
    bot.answer();
    bot.file("DTSTART:20300130T080000Z");
    bot.answer();
    bot.done();
    bot.tick("2030-01-15T09:11:00Z");
    bot.updates(json!([command(11, LINK)]));
    let card = bot.text();
    assert!(card["text"].as_str().unwrap().contains("Дело на контроле"));
    bot.done();
    let root = bot.stop();
    let mut db = Store::open(&root.join("db")).unwrap();
    let tx = db.case_session().unwrap();
    assert_eq!(tx.mail_receipts().unwrap().len(), 2);
    let (history, _) = tx.hearing(&identity()).unwrap();
    let slot = history.hearing().upcoming(NOON.parse().unwrap()).unwrap();
    assert_eq!(
        slot.start,
        "2030-01-30T08:00:00Z"
            .parse::<chrono::DateTime<chrono::Utc>>()
            .unwrap()
    );
    let mail = tx
        .source_entries(&identity(), legalflow_hearings::Source::Mail)
        .unwrap();
    assert!(!mail.is_empty());
}

#[test]
fn cancellation_commits_before_late_answer_and_survives_restart() {
    let tmp = tempfile::tempdir().unwrap();
    let (mut bot, calendar, _) = monitor(&tmp);
    bot.click(9, &calendar);
    bot.file("DTSTART:20300128T070000Z");
    bot.done();
    bot.change(false);
    bot.tick(NOON);
    bot.updates(json!([]));
    let (late, _) = bot.request("sendMessage");
    bot.change(true);
    bot.tick(LATE);
    let mut db = Store::open(&tmp.path().join("db")).unwrap();
    let history = db.load(&identity()).unwrap();
    assert_eq!(
        history.hearing().status(),
        legalflow_hearings::Status::Cancelled
    );
    accepted(late);
    bot.done();
    bot.updates(json!([]));
    assert!(bot.text()["text"].as_str().unwrap().contains("отмен"));
    bot.done();
    let mut bot = Service::start(bot.stop());
    bot.tick(LATE);
    bot.updates(json!([button(10, &calendar)]));
    bot.answer();
    assert!(bot.text()["text"].as_str().unwrap().contains("отменено"));
    bot.done();
    bot.stop();
}

#[test]
fn retry_refusal_but_never_repeat_an_uncertain_file() {
    let tmp = tempfile::tempdir().unwrap();
    let (mut bot, mode) = prepare(&tmp);
    bot.click(7, &mode);
    let rejected = json!({"ok":false,"error_code":429,"description":"private-text"});
    reply(bot.request("sendMessage").0, rejected.clone());
    bot.done();
    let mut bot = Service::start(bot.stop());
    bot.tick(EARLY);
    bot.updates(json!([]));
    let calendar = key(&bot.text(), "В календарь");
    reply(bot.request("sendDocument").0, rejected);
    bot.done();
    let root = bot.stop();
    let report = super::run(&root, &example());
    assert_eq!(report["received"], json!([]));
    let mut bot = Service::start(root);
    bot.click(8, &calendar);
    drop(bot.request("sendDocument"));
    assert_eq!(bot.report()["telegram"], true);
    let mut bot = Service::start(bot.stop());
    bot.tick(EARLY);
    bot.updates(json!([]));
    assert_eq!(bot.report()["telegram"], true);
    bot.stop();
}

#[test]
fn revoke_before_attachment_or_unsubscribe_without_stopping_monitoring() {
    for field in ["binding", "case", "subscription"] {
        let tmp = tempfile::tempdir().unwrap();
        let (mut bot, mode) = prepare(&tmp);
        bot.click(7, &mode);
        let (socket, body) = bot.request("sendMessage");
        let calendar = key(&serde_json::from_str(&body).unwrap(), "В календарь");
        let mut rights = policy();
        match field {
            "binding" => rights["private_chat"] = json!(0),
            "case" => rights["cases"] = json!({}),
            _ => rights["cases"][LINK]["subscribed"] = json!(false),
        }
        bot.rights(rights);
        accepted(socket);
        bot.done();
        let files = || {
            let info = super::service::info(tmp.path());
            info["автоматическая_доставка"]["файлы_заседаний"].clone()
        };
        assert_eq!(files(), 1);
        bot.change(false);
        bot.tick(NOON);
        if field == "binding" {
            assert!(bot.report()["telegram"].is_null());
        } else {
            bot.updates(json!([]));
            bot.done();
        }
        assert_eq!(files(), 0);
        let mut restored = policy();
        restored["since"] = json!(103);
        bot.rights(restored);
        bot.tick(NOON);
        bot.updates(json!([button(8, &calendar)]));
        bot.answer();
        bot.done();
        let root = bot.stop();
        assert_eq!(files(), 0);
        let mut db = Store::open(&root.join("db")).unwrap();
        let history = db.load(&identity()).unwrap();
        assert_eq!(history.hearing().current_order(), Some(3));
    }
}

#[test]
fn unavailable_rights_and_rejected_menu_survive_restart() {
    let tmp = tempfile::tempdir().unwrap();
    let (mut bot, mode) = prepare(&tmp);
    bot.rights(json!({}));
    bot.tick(EARLY);
    assert!(bot.report()["telegram"].is_null());
    bot.rights(policy());
    bot.tick(EARLY);
    bot.updates(json!([command(7, LINK)]));
    reply(
        bot.request("sendMessage").0,
        json!({"ok":false,"error_code":429}),
    );
    bot.done();
    let mut bot = Service::start(bot.stop());
    bot.tick(EARLY);
    let mail = key(&bot.text(), "Только почта");
    bot.updates(json!([button(8, &mode), button(9, &mail)]));
    bot.answer();
    bot.answer();
    assert!(
        bot.text()["text"]
            .as_str()
            .unwrap()
            .contains("Только почта")
    );
    bot.done();
    bot.stop();
}

#[test]
fn check_profile_again_between_text_and_file() {
    let tmp = tempfile::tempdir().unwrap();
    let (mut bot, mode) = prepare(&tmp);
    bot.click(7, &mode);
    let (socket, _) = bot.request("sendMessage");
    let mut input = example();
    first(&mut input);
    input["chat"]["channel_allowed"] = json!(false);
    fs::write(bot.root.join("source"), input.to_string()).unwrap();
    accepted(socket);
    bot.done();
    let root = bot.stop();
    let mut db = Store::open(&root.join("db")).unwrap();
    let tx = db.case_session().unwrap();
    assert_eq!(tx.hearing(&identity()).unwrap().1.len(), 1);
}

#[test]
fn failed_command_cannot_hold_back_another_cases_cancellation() {
    let tmp = tempfile::tempdir().unwrap();
    let (mut bot, _, _) = monitor(&tmp);
    let mut source = movement(true, LATE);
    first(&mut source);
    let mut other = example()["cards"][0].clone();
    other["case_id"] = json!("other");
    other["number"] = json!("Д-012/2030");
    other["kad"] = json!({});
    source["cards"].as_array_mut().unwrap().push(other);
    let mut rights = policy();
    rights["cases"][LINK.replace("romashka11", "other")] = rights["cases"][LINK].clone();
    bot.rights(rights);
    fs::write(bot.root.join("source"), source.to_string()).unwrap();
    bot.tick(EARLY);
    bot.updates(json!([command(9, "Д-012/2030")]));
    let party = key(&bot.text(), "Ромашка");
    bot.done();
    bot.click(10, &party);
    let mode = key(&bot.text(), "Взять на контроль");
    bot.done();
    bot.click(11, &mode);
    bot.done();
    let mut bot = Service::start(bot.stop());
    bot.tick(LATE);
    assert!(bot.text()["text"].as_str().unwrap().contains("отмен"));
    bot.done();
    bot.stop();
}

#[test]
fn future_grant_does_not_authorize_the_queue() {
    let tmp = tempfile::tempdir().unwrap();
    let (mut bot, _, _) = monitor(&tmp);
    let mut rights = policy();
    rights["cases"][LINK]["since"] = json!(3000000000_i64);
    bot.rights(rights);
    bot.tick(EARLY);
    bot.updates(json!([]));
    bot.done();
    bot.change(false);
    bot.tick(NOON);
    bot.updates(json!([]));
    bot.done();
    bot.stop();
}

#[test]
fn uncertain_text_allows_explicit_calendar_request_after_restart() {
    let tmp = tempfile::tempdir().unwrap();
    let (mut bot, calendar, _) = monitor(&tmp);
    bot.change(false);
    bot.tick(NOON);
    bot.updates(json!([button(9, &calendar)]));
    bot.answer();
    drop(bot.request("sendMessage"));
    assert_eq!(bot.report()["telegram"], true);
    let mut bot = Service::start(bot.stop());
    bot.tick(NOON);
    bot.updates(json!([button(10, &calendar), button(11, &calendar)]));
    bot.answer();
    bot.file("DTSTART:20300130T080000Z");
    bot.answer();
    assert_eq!(bot.report()["telegram"], true);
    bot.stop();
}

#[test]
fn changed_party_needs_a_fresh_choice() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let mut data = example();
    fs::write(root.join("source"), data.to_string()).unwrap();
    fs::write(root.join("rights"), policy().to_string()).unwrap();
    let mut bot = Service::start(root.into());
    bot.tick(EARLY);
    bot.updates(json!([command(1, LINK)]));
    let party = key(&bot.text(), "Ромашка");
    bot.done();
    data["cards"][0]["parties"][0]["name"] = json!("ООО «Василёк»");
    fs::write(root.join("source"), data.to_string()).unwrap();
    bot.click(2, &party);
    key(&bot.text(), "Василёк");
    bot.done();
    let root = bot.stop();
    let mut db = Store::open(&root.join("db")).unwrap();
    assert!(db.case_session().unwrap().load(LINK).unwrap().is_none());
}

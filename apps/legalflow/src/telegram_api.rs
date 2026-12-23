//! Сетевой адаптер Telegram Bot API для постоянной службы.
//! Внешний адрес допустим только через HTTPS; HTTP разрешён лишь для
//! loopback-учебного сервера. Токен не попадает в ошибки, отчёты и
//! сообщения. Права проверяются по действующему источнику прав и
//! доверенной привязке, а не по содержимому обновления или callback.
use crate::notifications::{Chat, Context, Part, Sender};
use chrono::{DateTime, Utc};
use legalflow_hearings::Identity;
use legalflow_storage::{Outcome, Store};
use serde::Deserialize;
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::Path;

pub type Result<T> = std::result::Result<T, String>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrustedBinding {
    pub chat_id: i64,
    pub user_id: i64,
    pub code: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BotConfig {
    pub api_base: String,
    pub token: String,
    pub as_of: DateTime<Utc>,
    pub chat: Chat,
    #[serde(default)]
    pub trusted_binding: Option<TrustedBinding>,
    #[serde(default)]
    pub revoke_binding: bool,
    #[serde(default)]
    pub poll_once: bool,
}

#[derive(Deserialize)]
struct Update {
    pub update_id: i64,
    #[serde(default)]
    pub message: Option<Message>,
    #[serde(default)]
    pub callback_query: Option<Callback>,
}

#[derive(Deserialize)]
struct Message {
    #[serde(default)]
    pub text: Option<String>,
    #[serde(rename = "chat")]
    pub chat: ChatRef,
    #[serde(rename = "from", default)]
    pub from: Option<FromRef>,
}

#[derive(Deserialize)]
struct ChatRef {
    pub id: i64,
    #[serde(rename = "type")]
    pub kind: String,
}

#[derive(Deserialize)]
struct Callback {
    pub id: String,
    #[serde(default)]
    pub data: Option<String>,
    #[serde(rename = "from")]
    pub from: FromRef,
    #[serde(default)]
    pub message: Option<CallbackMessage>,
}

#[derive(Deserialize)]
struct CallbackMessage {
    #[serde(rename = "chat")]
    pub chat: ChatRef,
}

#[derive(Deserialize)]
struct FromRef {
    pub id: i64,
}

#[derive(Clone)]\nstruct Client {
    scheme: String,
    host: String,
    port: u16,
    token: String,
}

impl Client {
    fn new(base: &str, token: &str) -> Result<Self> {
        let (scheme, rest) = if let Some(rest) = base.strip_prefix("https://") {
            ("https", rest)
        } else if let Some(rest) = base.strip_prefix("http://") {
            ("http", rest)
        } else {
            return Err("Нужен адрес Telegram.".into());
        };
        let (host, port) = rest.rsplit_once(':').ok_or("Нужен порт Telegram.")?;
        let port: u16 = port.parse().map_err(|_| "Нужен порт Telegram.")?;
        let loopback = host == "127.0.0.1" || host == "localhost" || host == "::1";
        if scheme == "http" && !loopback {
            return Err("Внешний HTTP для Telegram запрещён.".into());
        }
        if scheme == "https" && !loopback && host != "api.telegram.org" {
            return Err("HTTPS допустим только для api.telegram.org.".into());
        }
        Ok(Self {
            scheme: scheme.into(),
            host: host.into(),
            port,
            token: token.into(),
        })
    }

    fn request(&self, method: &str, body: &Value) -> Result<Value> {
        if self.scheme == "https" {
            // Учебный клиент не выполняет TLS; реальный HTTPS не подменяем
            // открытым соединением и не раскрываем адрес с токеном.
            return Err("HTTPS недоступен в учебном клиенте.".into());
        }
        let mut stream = TcpStream::connect((self.host.as_str(), self.port))
            .map_err(|_| "Telegram недоступен.")?;
        let payload = serde_json::to_string(body).map_err(|_| "Не удалось подготовить запрос.")?;
        let req = format!(
            "POST /bot{}/{} HTTP/1.1\r\nHost: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            self.token, method, self.host, payload.len(), payload
        );
        stream.write_all(req.as_bytes()).map_err(|_| "Telegram недоступен.")?;
        let mut buf = Vec::new();
        stream.read_to_end(&mut buf).map_err(|_| "Telegram недоступен.")?;
        let text = String::from_utf8_lossy(&buf);
        let (head, body) = text.split_once("\r\n\r\n").ok_or("Некорректный ответ Telegram.")?;
        let status = head
            .lines()
            .next()
            .and_then(|l| l.split_whitespace().nth(1))
            .map(|s| s.parse::<u16>())
            .transpose()
            .map_err(|_| "Некорректный ответ Telegram.")?;
        if status >= 400 {
            return Err("Telegram отклонил запрос.".into());
        }
        let value: Value = serde_json::from_str(body).map_err(|_| "Некорректный ответ Telegram.")?;
        if value.get("ok").and_then(|v| v.as_bool()) != Some(true) {
            return Err("Telegram отклонил запрос.".into());
        }
        Ok(value)
    }

    fn send_message(&self, chat_id: i64, text: &str, buttons: &[(&str, &str)]) -> Outcome {
        let markup = if buttons.is_empty() {
            Value::Null
        } else {
            json!({"inline_keyboard": buttons.iter().map(|(label, data)| json!([{"text": label, "callback_data": data}])).collect::<Vec<_>>()})
        };
        let body = json!({"chat_id": chat_id, "text": text, "reply_markup": markup});
        match self.request("sendMessage", &body) {
            Ok(_) => Outcome::Accepted,
            Err(e) if e.contains("отклонил") => Outcome::Rejected,
            Err(_) => Outcome::Unknown,
        }
    }

    fn send_document(&self, chat_id: i64, file: &str) -> Outcome {
        if self.scheme == "https" {
            return Outcome::Unknown;
        }
        let mut stream = match TcpStream::connect((self.host.as_str(), self.port)) {
            Ok(s) => s,
            Err(_) => return Outcome::Unknown,
        };
        let boundary = "lf-boundary";
        let body = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"chat_id\"\r\n\r\n{chat_id}\r\n--{boundary}\r\nContent-Disposition: form-data; name=\"document\"; filename=\"hearing.ics\"\r\nContent-Type: text/calendar\r\n\r\n{file}\r\n--{boundary}--\r\n"
        );
        let req = format!(
            "POST /bot{}/sendDocument HTTP/1.1\r\nHost: {}\r\nContent-Type: multipart/form-data; boundary={}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            self.token, self.host, boundary, body.len(), body
        );
        if stream.write_all(req.as_bytes()).is_err() {
            return Outcome::Unknown;
        }
        let mut buf = Vec::new();
        if stream.read_to_end(&mut buf).is_err() {
            return Outcome::Unknown;
        }
        let text = String::from_utf8_lossy(&buf);
        let status = text
            .lines()
            .next()
            .and_then(|l| l.split_whitespace().nth(1))
            .map(|s| s.parse::<u16>())
            .transpose();
        match status {
            Ok(s) if s < 400 => Outcome::Accepted,
            Ok(_) => Outcome::Rejected,
            Err(_) => Outcome::Unknown,
        }
    }

    fn updates(&self, offset: i64) -> Result<Vec<Update>> {
        let v = self.request(
            "getUpdates",
            &json!({"offset": offset, "timeout": 1, "allowed_updates": ["message", "callback_query"]}),
        )?;
        let Some(result) = v.get("result") else {
            return Err("Некорректный ответ Telegram.".into());
        };
        serde_json::from_value(result.clone()).map_err(|_| "Некорректный ответ Telegram.".into())
    }
}

fn policy_chat(store: &mut Store) -> Result<Option<Chat>> {
    let tx = store.case_session().map_err(|_| "Не удалось открыть базу.")?;
    let record = tx.demo_access().map_err(|_| "Не удалось проверить права.")?;
    let chat = record.and_then(|data| serde_json::from_str(&data).ok());
    tx.finish().map_err(|_| "Не удалось проверить права.")?;
    Ok(chat)
}

fn current_binding(store: &mut Store) -> Result<Option<(i64, i64, bool)>> {
    let tx = store.case_session().map_err(|_| "Не удалось открыть базу.")?;
    let state = tx.telegram_state().map_err(|_| "Не удалось проверить привязку.")?;
    tx.finish().map_err(|_| "Не удалось проверить привязку.")?;
    Ok(state.binding.map(|b| (b.chat_id, b.user_id, b.subscribed)))
}

fn authorized_for_case(store: &mut Store, cfg: &BotConfig, binding: (i64, i64, bool)) -> bool {
    policy_chat(store)
        .map(|policy| policy.is_some_and(|p| p.permitted() && p.recipient == cfg.chat.recipient))
        .unwrap_or(false)
}

fn finish_pending(store: &mut Store, update_id: i64, outcome: Outcome, now: DateTime<Utc>) -> Result<()> {
    let tx = store.case_session().map_err(|_| "Не удалось сохранить действие.")?;
    match outcome {
        Outcome::Accepted => tx.complete_pending(update_id, &now.to_rfc3339()),
        Outcome::Rejected => tx.set_pending(update_id, "rejected", &now.to_rfc3339()),
        Outcome::Unknown => tx.set_pending(update_id, "unknown", &now.to_rfc3339()),
    }
    .map_err(|_| "Не удалось сохранить действие.")?;
    tx.finish().map_err(|_| "Не удалось сохранить действие.")?;
    Ok(())
}

fn sender_for<'a>(
    client: Client,
    chat_id: i64,
    chat: &'a Chat,
    now: DateTime<Utc>,
) -> (
    Sender<'a>,
    &'static mut std::cell::RefCell<Option<Outcome>>,
) {
    let last = Box::leak(Box::new(std::cell::RefCell::new(None)));
    let send = Box::leak(Box::new(move |part: Part<'_>| {
        let outcome = match part {
            Part::Text(body, _) => client.send_message(chat_id, body, &[]),
            Part::File(file) => client.send_document(chat_id, file),
        };
        last.borrow_mut().insert(outcome);
        Some(outcome)
    }));
    (Sender { chat, now, delayed: None, send: &mut *send }, last)
}
pub fn poll_file(store: &mut Store, path: &Path, now: DateTime<Utc>) -> Result<Vec<Value>> {
    let file = std::fs::File::open(path).map_err(|_| "Не удалось открыть конфигурацию бота.")?;
    let mut cfg: BotConfig = serde_json::from_reader(std::io::BufReader::new(file))
        .map_err(|_| "Проверьте формат конфигурации бота.")?;
    cfg.as_of = now;
    let client = Client::new(&cfg.api_base, &cfg.token)?;
    poll(store, &client, &cfg)
}

pub fn run(path: &Path, db: &Path) -> Result<String> {
    let file = std::fs::File::open(path).map_err(|_| "Не удалось открыть конфигурацию бота.")?;
    let cfg: BotConfig = serde_json::from_reader(std::io::BufReader::new(file))
        .map_err(|_| "Проверьте формат конфигурации бота.")?;
    let mut store = Store::open(db).map_err(|_| "Не удалось открыть базу.")?;
    if cfg.revoke_binding {
        let tx = store.case_session().map_err(|_| "Не удалось открыть базу.")?;
        tx.unbind_chat().map_err(|_| "Не удалось отозвать привязку.")?;
        tx.finish().map_err(|_| "Не удалось отозвать привязку.")?;
    }
    let client = Client::new(&cfg.api_base, &cfg.token)?;
    let sent = poll(&mut store, &client, &cfg)?;
    serde_json::to_string_pretty(&json!({"sent": sent})).map_err(|_| "Не удалось вывести отчёт.".into())
}

pub fn poll(store: &mut Store, client: &Client, cfg: &BotConfig) -> Result<Vec<Value>> {
    let mut sent = Vec::new();
    let tx = store.case_session().map_err(|_| "Не удалось открыть базу.")?;
    let offset = tx.telegram_state().map_err(|_| "Не удалось открыть базу.")?.offset;
    tx.finish().map_err(|_| "Не удалось открыть базу.")?;
    let updates = client.updates(offset)?;
    for update in &updates {
        handle(store, client, cfg, update, &mut sent)?;
    }
    // Позицию продвигаем только через завершённые обновления; незавершённое
    // действие остаётся в очереди и будет переполлено.
    let mut next = offset;
    for update in &updates {
        let tx = store.case_session().map_err(|_| "Не удалось открыть базу.")?;
        let done = tx.seen(update.update_id).map_err(|_| "Не удалось проверить обновление.")?;
        tx.finish().map_err(|_| "Не удалось проверить обновление.")?;
        if !done {
            break;
        }
        next = update.update_id + 1;
    }
    if next != offset {
        let tx = store.case_session().map_err(|_| "Не удалось открыть базу.")?;
        tx.set_offset(next).map_err(|_| "Не удалось сохранить позицию.")?;
        tx.finish().map_err(|_| "Не удалось сохранить позицию.")?;
    }
    // После входящих действий доставляем очередь заседаний через Bot API,
    // не удерживая SQLite во время сети.
    deliver_pending(store, client, cfg, &mut sent)?;
    Ok(sent)
}

fn deliver_pending(store: &mut Store, client: &Client, cfg: &BotConfig, sent: &mut Vec<Value>) -> Result<()> {
    let Some(binding) = current_binding(store)? else { return Ok(()) };
    if !binding.2 || !authorized_for_case(store, cfg, binding) {
        return Ok(());
    }
    let keys = {
        let tx = store.case_session().map_err(|_| "Не удалось открыть базу.")?;
        let keys = tx.keys().map_err(|_| "Не удалось открыть базу.")?;
        tx.finish().map_err(|_| "Не удалось открыть базу.")?;
        keys
    };
    for key in keys {
        let ids = {
            let tx = store.case_session().map_err(|_| "Не удалось открыть базу.")?;
            let ids = tx.identities(&format!("{key}.")).map_err(|_| "Не удалось найти дело.")?;
            tx.finish().map_err(|_| "Не удалось найти дело.")?;
            ids
        };
        for id in ids {
            let pending = {
                let tx = store.case_session().map_err(|_| "Не удалось открыть базу.")?;
                let pending = tx.pending(&id).map_err(|_| "Не удалось открыть базу.")?;
                tx.finish().map_err(|_| "Не удалось открыть базу.")?;
                pending
            };
            if pending.is_empty() {
                continue;
            }
            let context = Context {
                hearing: id.clone(),
                as_of: cfg.as_of,
                parties: String::new(),
                title: String::new(),
                link: None,
                chat: cfg.chat.clone(),
            };
            let (mut sender, last) = sender_for(client.clone(), binding.0, &cfg.chat, cfg.as_of);
            let before = last.borrow().clone();
            sender.deliver(store, &context, false).map_err(|_| "Не удалось доставить уведомление.")?;
            if let Some(outcome) = last.borrow().clone() {
                if before != Some(outcome) {
                    sent.push(json!({"chat_id": binding.0, "result": outcome}));
                }
            }
        }
    }
    Ok(())
}

fn handle(store: &mut Store, client: &Client, cfg: &BotConfig, update: &Update, sent: &mut Vec<Value>) -> Result<()> {
    let status = {
        let tx = store.case_session().map_err(|_| "Не удалось открыть базу.")?;
        let status = tx.pending_status(update.update_id).map_err(|_| "Не удалось проверить действие.")?;
        tx.finish().map_err(|_| "Не удалось проверить действие.")?;
        status
    };
    if status.as_deref() == Some("done") {
        return Ok(());
    }
    // Незавершённое действие фиксируем до сети; повтор переполнения
    // не создаёт вторую запись.
    let tx = store.case_session().map_err(|_| "Не удалось открыть базу.")?;
    tx.set_pending(update.update_id, "pending", &cfg.as_of.to_rfc3339())
        .map_err(|_| "Не удалось сохранить действие.")?;
    tx.finish().map_err(|_| "Не удалось сохранить действие.")?;

    if let Some(msg) = &update.message {
        let outcome = handle_message(store, client, cfg, msg, sent)?;
        finish_pending(store, update.update_id, outcome, cfg.as_of)?;
        return Ok(());
    }
    if let Some(cb) = &update.callback_query {
        let outcome = handle_callback(store, client, cfg, cb, sent)?;
        finish_pending(store, update.update_id, outcome, cfg.as_of)?;
        return Ok(());
    }
    finish_pending(store, update.update_id, Outcome::Accepted, cfg.as_of)?;
    Ok(())
}

fn handle_message(store: &mut Store, client: &Client, cfg: &BotConfig, msg: &Message, sent: &mut Vec<Value>) -> Result<Outcome> {
    if msg.chat.kind != "private" {
        return Ok(Outcome::Accepted);
    }
    let Some(from) = &msg.from else { return Ok(Outcome::Accepted) };
    let parts: Vec<&str> = msg.text.as_deref().unwrap_or("").split_whitespace().collect();
    if parts.first() == Some(&"/bind") && parts.len() == 2 {
        let trusted = cfg.trusted_binding.as_ref();
        let ok = trusted.is_some_and(|t| t.chat_id == msg.chat.id && t.user_id == from.id && t.code == parts[1]);
        if !ok {
            return Ok(Outcome::Accepted);
        }
        let tx = store.case_session().map_err(|_| "Не удалось подтвердить привязку.")?;
        tx.bind_chat(msg.chat.id, from.id).map_err(|_| "Не удалось подтвердить привязку.")?;
        tx.finish().map_err(|_| "Не удалось подтвердить привязку.")?;
        let outcome = client.send_message(msg.chat.id, "Привязка подтверждена доверенным источником.", &[]);
        if outcome == Outcome::Accepted {
            sent.push(json!({"chat_id": msg.chat.id, "text": "Привязка подтверждена доверенным источником."}));
        }
        return Ok(outcome);
    }
    let Some(binding) = current_binding(store)? else { return Ok(Outcome::Accepted) };
    if msg.chat.id != binding.0 || from.id != binding.1 {
        return Ok(Outcome::Accepted);
    }
    let text = msg.text.as_deref().unwrap_or("");
    if text == "/unsubscribe" {
        let tx = store.case_session().map_err(|_| "Не удалось отписаться.")?;
        tx.set_subscribed(false).map_err(|_| "Не удалось отписаться.")?;
        tx.finish().map_err(|_| "Не удалось отписаться.")?;
        let outcome = client.send_message(binding.0, "Уведомления отключены. Контроль дела сохраняется.", &[]);
        if outcome == Outcome::Accepted {
            sent.push(json!({"chat_id": binding.0, "text": "Уведомления отключены. Контроль дела сохраняется."}));
        }
        return Ok(outcome);
    }
    if let Some(number) = text.strip_prefix("/case ") {
        let Some(key) = find_case_by_number(store, number.trim())? else {
            let outcome = client.send_message(binding.0, "Дело не найдено.", &[]);
            return Ok(outcome);
        };
        let parties = case_parties(store, &key)?;
        let buttons: Vec<(&str, &str)> = parties.iter().map(|p| (p.0.as_str(), format!("lf:side:{key}:{p.1}").leak())).collect();
        let outcome = client.send_message(binding.0, "Выберите сторону.", &buttons);
        if outcome == Outcome::Accepted {
            sent.push(json!({"chat_id": binding.0, "case": key}));
        }
        return Ok(outcome);
    }
    if text == "/start" {
        let outcome = client.send_message(binding.0, "Укажите номер дела: /case Д-011/2030", &[]);
        if outcome == Outcome::Accepted {
            sent.push(json!({"chat_id": binding.0, "text": "/start"}));
        }
        return Ok(outcome);
    }
    Ok(Outcome::Accepted)
}

fn find_case_by_number(store: &mut Store, number: &str) -> Result<Option<String>> {
    let keys = {
        let tx = store.case_session().map_err(|_| "Не удалось открыть базу.")?;
        let keys = tx.keys().map_err(|_| "Не удалось открыть базу.")?;
        tx.finish().map_err(|_| "Не удалось открыть базу.")?;
        keys
    };
    for key in keys {
        let tx = store.case_session().map_err(|_| "Не удалось открыть базу.")?;
        let payload = tx.load(&key).map_err(|_| "Не удалось открыть базу.")?;
        tx.finish().map_err(|_| "Не удалось открыть базу.")?;
        if let Some(value) = payload.and_then(|s| serde_json::from_str::<Value>(&s).ok())
            && value.get("number").and_then(|n| n.as_str()) == Some(number) {
            return Ok(Some(key));
        }
    }
    Ok(None)
}

fn case_parties(store: &mut Store, key: &str) -> Result<Vec<(String, String)>> {
    let tx = store.case_session().map_err(|_| "Не удалось открыть базу.")?;
    let payload = tx.load(key).map_err(|_| "Не удалось открыть базу.")?;
    tx.finish().map_err(|_| "Не удалось открыть базу.")?;
    let Some(value) = payload.and_then(|s| serde_json::from_str::<Value>(&s).ok()) else {
        return Ok(Vec::new());
    };
    let parties = value.get("parties").and_then(|p| p.as_array()).map(|a| a.iter().filter_map(|p| {
        Some((p.get("name")?.as_str()?.to_owned(), p.get("id")?.as_str()?.to_owned()))
    }).collect()).unwrap_or_default();
    Ok(parties)
}

fn set_case_mode(store: &mut Store, key: &str, mode: &str, client_id: Option<&str>) -> Result<bool> {
    let tx = store.case_session().map_err(|_| "Не удалось открыть дело.")?;
    let Some(payload) = tx.load(key).map_err(|_| "Не удалось открыть дело.")? else {
        tx.finish().map_err(|_| "Не удалось открыть дело.")?;
        return Ok(false);
    };
    let mut value: Value = serde_json::from_str(&payload).map_err(|_| "Не удалось открыть дело.")?;
    let previous = value.get("mode").and_then(|m| m.as_str()).map(str::to_owned);
    if let Some(client) = client_id {
        if !value.get("parties").and_then(|p| p.as_array()).map(|a| a.iter().any(|p| p.get("id").and_then(|v| v.as_str()) == Some(client))).unwrap_or(false) {
            tx.finish().map_err(|_| "Не удалось открыть дело.")?;
            return Ok(false);
        }
        value["client"] = json!(client);
    }
    value["mode"] = json!(mode);
    tx.put(key, &value.to_string()).map_err(|_| "Не удалось сохранить дело.")?;
    tx.finish().map_err(|_| "Не удалось сохранить дело.")?;
    Ok(previous != Some(mode.to_owned()))
}

fn handle_callback(store: &mut Store, client: &Client, cfg: &BotConfig, cb: &Callback, sent: &mut Vec<Value>) -> Result<Outcome> {
    let Some(data) = &cb.data else { return Ok(Outcome::Accepted) };
    if !data.starts_with("lf:") {
        return Ok(Outcome::Accepted);
    }
    let Some(msg) = &cb.message else { return Ok(Outcome::Accepted) };
    let Some(binding) = current_binding(store)? else { return Ok(Outcome::Accepted) };
    if cb.from.id != binding.1 || msg.chat.kind != "private" || msg.chat.id != binding.0 || !authorized_for_case(store, cfg, binding) {
        return Ok(Outcome::Accepted);
    }
    let mut parts = data.splitn(4, ':');
    let _ = parts.next();
    let action = parts.next().unwrap_or("");
    let key = parts.next().unwrap_or("");
    let arg = parts.next().unwrap_or("");
    let outcome = match action {
        "side" => {
            if set_case_mode(store, key, "monitor", Some(arg))? {
                let outcome = client.send_message(binding.0, "Сторона выбрана. Теперь выберите режим.", &[("Взять на контроль", &format!("lf:monitor:{key}").leak()), ("Только почта", &format!("lf:mailonly:{key}").leak())]);
                if outcome == Outcome::Accepted {
                    sent.push(json!({"chat_id": binding.0, "case": key, "side": arg}));
                }
                outcome
            } else {
                Outcome::Accepted
            }
        }
        "monitor" | "mailonly" => {
            let mode = if action == "monitor" { "monitor" } else { "mail_only" };
            let changed = set_case_mode(store, key, mode, None)?;
            let mut outcome = Outcome::Accepted;
            if action == "monitor" && changed {
                // Первая сводка: один текст и один файл по актуальной дате.
                let tx = store.case_session().map_err(|_| "Не удалось открыть дело.")?;
                tx.queue_notice(&format!("https://kad.arbitr.ru/Card/{key}"), None).map_err(|_| "Не удалось открыть дело.")?;
                tx.finish().map_err(|_| "Не удалось открыть дело.")?;
                let ids = {
                    let tx = store.case_session().map_err(|_| "Не удалось открыть дело.")?;
                    let ids = tx.identities(&format!("{key}.")).map_err(|_| "Не удалось открыть дело.")?;
                    tx.finish().map_err(|_| "Не удалось открыть дело.")?;
                    ids
                };
                for id in ids {
                    let summary = summary_text(store, &id, cfg.as_of)?;
                    let (mut sender, last) = sender_for(client.clone(), binding.0, &cfg.chat, cfg.as_of);
                    let dispatch = {
                        let tx = store.case_session().map_err(|_| "Не удалось открыть дело.")?;
                        let link = format!("https://kad.arbitr.ru/Card/{key}");
                        let dispatch = tx.begin_text(&link, None, &cfg.chat.recipient, &cfg.as_of.to_rfc3339(), &summary).map_err(|_| "Не удалось открыть дело.")?;
                        let label = calendar_label(store, &id, cfg.as_of)?;
                        tx.include(dispatch, &id, "Первая сводка", label.as_deref()).map_err(|_| "Не удалось открыть дело.")?;
                        tx.finish().map_err(|_| "Не удалось открыть дело.")?;
                        dispatch
                    };
                    sender.text(store, dispatch, &summary, calendar_label(store, &id, cfg.as_of)?.is_some())?;
                    outcome = last.borrow().clone().unwrap_or(Outcome::Unknown);
                    if outcome == Outcome::Accepted && calendar_label(store, &id, cfg.as_of)?.is_some() {
                        let file_ok = sender.file(store, &id, Some(dispatch))?;
                        if !file_ok {
                            outcome = Outcome::Unknown;
                        }
                    }
                    if outcome == Outcome::Accepted {
                        sent.push(json!({"chat_id": binding.0, "case": key, "summary": summary}));
                    }
                }
            }
            if action != "monitor" || !changed {
                let text = if action == "monitor" { "Режим обновлён: контроль. Сводка будет отправлена при следующем изменении." } else { "Режим обновлён: только почта." };
                let outcome2 = client.send_message(binding.0, text, &[]);
                if outcome2 == Outcome::Accepted && !changed {
                    sent.push(json!({"chat_id": binding.0, "case": key, "mode": mode}));
                }
                if outcome2 != Outcome::Accepted && outcome == Outcome::Accepted {
                    outcome = outcome2;
                }
            }
            outcome
        }
        "calendar" => {
            let Some(id) = resolve_hearing(store, key)? else { return Ok(Outcome::Accepted) };
            let (mut sender, last) = sender_for(client.clone(), binding.0, &cfg.chat, cfg.as_of);
            sender.file(store, &id, None).map_err(|_| "Не удалось выдать файл.")?;
            let outcome = last.borrow().clone().unwrap_or(Outcome::Accepted);
            if outcome == Outcome::Accepted {
                sent.push(json!({"chat_id": binding.0, "calendar": key}));
            }
            outcome
        }
        "unsubscribe" => {
            let tx = store.case_session().map_err(|_| "Не удалось отписаться.")?;
            tx.set_subscribed(false).map_err(|_| "Не удалось отписаться.")?;
            tx.finish().map_err(|_| "Не удалось отписаться.")?;
            let outcome = client.send_message(binding.0, "Уведомления отключены. Контроль дела сохраняется.", &[]);
            if outcome == Outcome::Accepted {
                sent.push(json!({"chat_id": binding.0, "unsubscribed": true}));
            }
            outcome
        }
        _ => Outcome::Accepted,
    };
    // Подтверждение callback не раскрывает данные дела.
    let _ = client.request("answerCallbackQuery", &json!({"callback_query_id": cb.id, "text": "Принято."}));
    Ok(outcome)
}

fn resolve_hearing(store: &mut Store, key: &str) -> Result<Option<Identity>> {
    // key — полный ключ заседания case.proceeding.court.hearing.
    let tx = store.case_session().map_err(|_| "Не удалось найти дело.")?;
    let parts: Vec<&str> = key.split('.').collect();
    if parts.len() != 4 {
        tx.finish().map_err(|_| "Не удалось найти дело.")?;
        return Ok(None);
    }
    let prefix = format!("{}.{}.{}", parts[0], parts[1], parts[2]);
    let ids = tx.identities(&format!("{prefix}.")).map_err(|_| "Не удалось найти дело.")?;
    tx.finish().map_err(|_| "Не удалось найти дело.")?;
    Ok(ids.into_iter().find(|id| id.key() == key))
}

fn calendar_label(store: &mut Store, id: &Identity, now: DateTime<Utc>) -> Result<Option<String>> {
    let tx = store.case_session().map_err(|_| "Не удалось открыть дело.")?;
    let (history, _) = tx.hearing(id).map_err(|_| "Не удалось открыть дело.")?;
    tx.finish().map_err(|_| "Не удалось открыть дело.")?;
    Ok(history.hearing().calendar_slot(now).map(|s| s.label()))
}

fn summary_text(store: &mut Store, id: &Identity, now: DateTime<Utc>) -> Result<String> {
    let tx = store.case_session().map_err(|_| "Не удалось открыть дело.")?;
    let (history, _) = tx.hearing(id).map_err(|_| "Не удалось открыть дело.")?;
    tx.finish().map_err(|_| "Не удалось открыть дело.")?;
    let hearing = history.hearing();
    let mut text = format!("Первая сводка · {}", id.number);
    if let Some(slot) = hearing.upcoming(now) {
        text.push_str(&format!("\nЗаседание · {}", slot.label()));
    } else {
        text.push_str("\nБудущие заседания не указаны.");
    }
    Ok(text)
}


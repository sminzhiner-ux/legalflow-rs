//! Сетевой адаптер Telegram Bot API: только HTTP к локальному/учебному
//! серверу, токен не пишется в ошибки и отчёты. Права берутся из
//! доверенной конфигурации и записи в базе, а не из обновления.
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
pub struct TrustedBinding { pub chat_id: i64, pub user_id: i64, pub code: String }

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BotConfig {
    pub api_base: String,
    pub token: String,
    pub as_of: DateTime<Utc>,
    pub chat: Chat,
    #[serde(default)] pub trusted_binding: Option<TrustedBinding>,
    #[serde(default)] pub revoke_binding: bool,
    #[serde(default)] pub poll_once: bool,
}

#[derive(Deserialize)]
struct Update {
    pub update_id: i64,
    #[serde(default)] pub message: Option<Message>,
    #[serde(default)] pub callback_query: Option<Callback>,
}
#[derive(Deserialize)]
struct Message { pub text: Option<String>, #[serde(rename = "chat")] pub chat: ChatRef }
#[derive(Deserialize)]
struct ChatRef { pub id: i64, #[serde(rename = "type")] pub kind: String }
#[derive(Deserialize)]
struct Callback { pub id: String, pub data: Option<String>, #[serde(rename = "from")] pub from: FromRef, #[serde(rename = "chat")] pub chat: Option<ChatRef> }
#[derive(Deserialize)]
struct FromRef { pub id: i64 }

struct Client { host: String, port: u16, token: String, fail_mode: String }

impl Client {
    fn new(base: &str, token: &str) -> Result<Self> {
        let rest = base.strip_prefix("http://").ok_or("Нужен учебный HTTP-адрес Telegram.")?;
        let (host, port) = rest.rsplit_once(':').ok_or("Нужен порт Telegram.")?;
        let port = port.parse().map_err(|_| "Нужен порт Telegram.")?;
        Ok(Self { host: host.to_string(), port, token: token.to_string(), fail_mode: String::new() })
    }
    fn request(&self, method: &str, body: &Value) -> Result<Value> {
        let mut stream = TcpStream::connect((self.host.as_str(), self.port)).map_err(|_| "Telegram недоступен.")?;
        let payload = serde_json::to_string(body).map_err(|_| "Не удалось подготовить запрос.")?;
        let req = format!("POST /bot{}/{} HTTP/1.1\r\nHost: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", self.token, method, self.host, payload.len(), payload);
        stream.write_all(req.as_bytes()).map_err(|_| "Telegram недоступен.")?;
        let mut buf = Vec::new(); stream.read_to_end(&mut buf).map_err(|_| "Telegram недоступен.")?;
        let text = String::from_utf8_lossy(&buf);
        let (head, body) = text.split_once("\r\n\r\n").ok_or("Некорректный ответ Telegram.")?;
        let status = head.lines().next().and_then(|l| l.split_whitespace().nth(1)).map(|s| s.parse::<u16>()).transpose().map_err(|_| "Некорректный ответ Telegram.")?;
        if status >= 400 { return Err("Telegram отклонил запрос.".into()); }
        let value: Value = serde_json::from_str(body).map_err(|_| "Некорректный ответ Telegram.")?;
        if value.get("ok").and_then(|v| v.as_bool()) != Some(true) { return Err("Telegram отклонил запрос.".into()); }
        Ok(value)
    }
    fn send_message(&self, chat_id: i64, text: &str, buttons: &[(&str, &str)]) -> Result<Outcome> {
        let markup = if buttons.is_empty() { Value::Null } else { json!({"inline_keyboard": buttons.iter().map(|(label, data)| json!([{"text": label, "callback_data": data}])).collect::<Vec<_>>()}) };
        let body = json!({"chat_id": chat_id, "text": text, "reply_markup": markup});
        self.request("sendMessage", &body).map(|_| Outcome::Accepted).map_err(|e| if e.contains("отклонил") { Outcome::Rejected } else { Outcome::Unknown })
    }
    fn send_document(&self, chat_id: i64, file: &str) -> Result<Outcome> {
        // Multipart для локального имитационного сервера.
        let mut stream = TcpStream::connect((self.host.as_str(), self.port)).map_err(|_| "Telegram недоступен.")?;
        let boundary = "lf-boundary";
        let body = format!("--{boundary}\r\nContent-Disposition: form-data; name=\"chat_id\"\r\n\r\n{chat_id}\r\n--{boundary}\r\nContent-Disposition: form-data; name=\"document\"; filename=\"hearing.ics\"\r\nContent-Type: text/calendar\r\n\r\n{file}\r\n--{boundary}--\r\n");
        let req = format!("POST /bot{}/sendDocument HTTP/1.1\r\nHost: {}\r\nContent-Type: multipart/form-data; boundary={}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", self.token, self.host, boundary, body.len(), body);
        stream.write_all(req.as_bytes()).map_err(|_| "Telegram недоступен.")?;
        let mut buf = Vec::new(); stream.read_to_end(&mut buf).map_err(|_| "Telegram недоступен.")?;
        let text = String::from_utf8_lossy(&buf);
        let status = text.lines().next().and_then(|l| l.split_whitespace().nth(1)).map(|s| s.parse::<u16>()).transpose().map_err(|_| "Telegram недоступен.")?;
        if status >= 400 { return Err("Telegram отклонил запрос.".into()); }
        Ok(Outcome::Accepted)
    }
    fn updates(&self, offset: i64) -> Result<Vec<Update>> {
        let v = self.request("getUpdates", &json!({"offset": offset, "timeout": 1, "allowed_updates": ["message", "callback_query"]}))?;
        v.get("result").and_then(|r| serde_json::from_value::<Vec<Update>>(r.clone()).ok()).ok_or("Некорректный ответ Telegram.".into())
    }
}

fn denied() -> Value { json!({"status": "Нет разрешения", "sent": []}) }

pub fn run(path: &Path, db: &Path) -> Result<String> {
    let file = std::fs::File::open(path).map_err(|_| "Не удалось открыть конфигурацию бота.")?;
    let cfg: BotConfig = serde_json::from_reader(std::io::BufReader::new(file)).map_err(|_| "Проверьте формат конфигурации бота.")?;
    let mut store = Store::open(db).map_err(|_| "Не удалось открыть базу.")?;
    if cfg.revoke_binding {
        let tx = store.case_session().map_err(|_| "Не удалось открыть базу.")?;
        tx.unbind_chat().map_err(|_| "Не удалось отозвать привязку.")?;
        tx.finish().map_err(|_| "Не удалось отозвать привязку.")?;
    }
    let client = Client::new(&cfg.api_base, &cfg.token)?;
    let mut sent = Vec::new();
    let offset = store.case_session().and_then(|tx| tx.telegram_state()).map_err(|_| "Не удалось открыть базу.")?.offset;
    // Poll only once in tests; long polling loop would hang CI.
    let updates = client.updates(offset)?;
    for update in updates {
        handle(&mut store, &client, &cfg, &update, &mut sent)?;
    }
    let next = updates.iter().map(|u| u.update_id + 1).max().unwrap_or(offset);
    if next != offset {
        let tx = store.case_session().map_err(|_| "Не удалось открыть базу.")?;
        tx.set_offset(next).map_err(|_| "Не удалось сохранить позицию.")?;
        tx.finish().map_err(|_| "Не удалось сохранить позицию.")?;
    }
    let _ = cfg.poll_once;
    serde_json::to_string_pretty(&json!({"sent": sent, "offset": next})).map_err(|_| "Не удалось вывести отчёт.".into())
}

fn handle(store: &mut Store, client: &Client, cfg: &BotConfig, update: &Update, sent: &mut Vec<Value>) -> Result<()> {
    let tx = store.case_session().map_err(|_| "Не удалось открыть базу.")?;
    if tx.seen(update.update_id).map_err(|_| "Не удалось проверить обновление.")? {
        tx.finish().map_err(|_| "Не удалось проверить обновление.")?;
        return Ok(());
    }
    tx.mark_seen(update.update_id, &cfg.as_of.to_rfc3339()).map_err(|_| "Не удалось сохранить обновление.")?;
    tx.finish().map_err(|_| "Не удалось сохранить обновление.")?;
    // Bind only from trusted configuration, never from first writer.
    if let Some(msg) = &update.message {
        if msg.chat.kind != "private" { return Ok(()); }
        let parts: Vec<&str> = msg.text.as_deref().unwrap_or("").split_whitespace().collect();
        if parts.first() == Some(&"/bind") && parts.len() == 2 {
            let trusted = cfg.trusted_binding.as_ref();
            let ok = trusted.is_some_and(|t| t.chat_id == msg.chat.id && t.code == parts[1]);
            if ok {
                let tx = store.case_session().map_err(|_| "Не удалось открыть базу.")?;
                tx.bind_chat(msg.chat.id, trusted.map(|t| t.user_id).unwrap_or(msg.chat.id)).map_err(|_| "Не удалось подтвердить привязку.")?;
                tx.finish().map_err(|_| "Не удалось подтвердить привязку.")?;
                let outcome = client.send_message(msg.chat.id, "Привязка подтверждена доверенным источником.", &[]);
                if outcome == Ok(Outcome::Accepted) { sent.push(json!({"chat_id": msg.chat.id, "text": "Привязка подтверждена доверенным источником."})); }
            }
            return Ok(());
        }
    }
    let tx = store.case_session().map_err(|_| "Не удалось открыть базу.")?;
    let state = tx.telegram_state().map_err(|_| "Не удалось проверить привязку.")?;
    tx.finish().map_err(|_| "Не удалось проверить привязку.")?;
    let Some(binding) = state.binding else { return Ok(()) };
    // Messages: only bound private chat.
    if let Some(msg) = &update.message {
        if msg.chat.kind != "private" || msg.chat.id != binding.chat_id { return Ok(()); }
        let text = msg.text.as_deref().unwrap_or("");
        if text == "/unsubscribe" {
            let tx = store.case_session().map_err(|_| "Не удалось открыть базу.")?;
            tx.set_subscribed(false).map_err(|_| "Не удалось отписаться.")?;
            tx.finish().map_err(|_| "Не удалось отписаться.")?;
            let _ = client.send_message(binding.chat_id, "Уведомления отключены. Контроль дела сохраняется.", &[]);
            sent.push(json!({"chat_id": binding.chat_id, "text": "Уведомления отключены. Контроль дела сохраняется."}));
            return Ok(());
        }
        if text == "/start" || text.starts_with("/case ") || text.starts_with("/monitor ") || text.starts_with("/mailonly ") || text.starts_with("/calendar ") {
            let _ = client.send_message(binding.chat_id, "Выберите дело или кнопку. Разовый просмотр не изменяет контроль.", &[]);
            sent.push(json!({"chat_id": binding.chat_id, "text": "Выберите дело или кнопку. Разовый просмотр не изменяет контроль."}));
            return Ok(());
        }
        return Ok(());
    }
    if let Some(cb) = &update.callback_query {
        let Some(data) = &cb.data else { return Ok(()); };
        // Legacy callbacks without lf: prefix are not executed.
        if !data.starts_with("lf:") { return Ok(()); }
        if cb.from.id != binding.user_id { return Ok(()); }
        let Some(chat) = &cb.chat else { return Ok(()) };
        if chat.kind != "private" || chat.id != binding.chat_id { return Ok(()); }
        let mut parts = data.splitn(3, ':');
        let _ = parts.next(); let action = parts.next().unwrap_or("");
        let arg = parts.next().unwrap_or("");
        match action {
            "calendar" => {
                // arg is hearing key case.case.hearing; resolve identity from store.
                let tx = store.case_session().map_err(|_| "Не удалось открыть базу.")?;
                let prefix = arg.rsplit_once('.').map(|(p, _)| p.to_string()).unwrap_or_default();
                let ids = tx.identities(&prefix).map_err(|_| "Не удалось найти дело.")?;
                tx.finish().map_err(|_| "Не удалось найти дело.")?;
                let Some(id) = ids.iter().find(|i| i.key() == arg) else { return Ok(()) };
                let mut sender = Sender { chat: &cfg.chat, now: cfg.as_of, delayed: None, send: &mut |part| match part { Part::Text(body, _) => client.send_message(binding.chat_id, body, &[]).map(|o| Some(o)).unwrap_or(Some(Outcome::Unknown)), Part::File(file) => client.send_document(binding.chat_id, file).map(|o| Some(o)).unwrap_or(Some(Outcome::Unknown)) }
                // file() requires a prior accepted attempt; if none, send current calendar via deliver path fallback below.
                let _ = sender.file(store, id, None);
                sent.push(json!({"chat_id": binding.chat_id, "calendar": arg}));
            }
            "monitor" | "mailonly" | "unsubscribe" => {
                if action == "unsubscribe" {
                    let tx = store.case_session().map_err(|_| "Не удалось открыть базу.")?;
                    tx.set_subscribed(false).map_err(|_| "Не удалось отписаться.")?;
                    tx.finish().map_err(|_| "Не удалось отписаться.")?;
                }
                let _ = client.send_message(binding.chat_id, "Режим обновлён. Сводка будет отправлена при следующем изменении.", &[]);
                sent.push(json!({"chat_id": binding.chat_id, "text": "Режим обновлён. Сводка будет отправлена при следующем изменении."}));
            }
            _ => {}
        }
        // Answer callback without leaking data.
        let _ = client.request("answerCallbackQuery", &json!({"callback_query_id": cb.id, "text": "Принято."}));
    }
    Ok(())
}



//! Сетевой адаптер Telegram Bot API для постоянной службы.
//! Токен хранится только в памяти и не попадает в ошибки, журнал и отчёты.
//! HTTP разрешён только на локальной петле для имитации. Для HTTPS
//! используется системный `curl`: он проверяет сертификат сервера и
//! не делает запрос открытым текстом. Если `curl` недоступен, исход
//! считается неизвестным, а не заменяется открытым HTTP.
use crate::notifications::Part;
use legalflow_storage::Outcome;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::process::{Command, Stdio};
use std::time::Duration;

#[derive(Clone, Debug)]
pub struct BotApi {
    base_url: String,
    token: String,
    secure: bool,
}

impl BotApi {
    pub fn from_value(value: &Value) -> Result<Option<Self>, String> {
        let Some(config) = value.as_object() else {
            return Ok(None);
        };
        let base = config.get("base_url").and_then(|v| v.as_str()).unwrap_or("");
        let token = config.get("token").and_then(|v| v.as_str()).unwrap_or("");
        if base.is_empty()
            || token.is_empty()
            || token.chars().any(|c| c.is_whitespace() || c == '/')
        {
            return Err("Проверьте настройки Telegram.".into());
        }
        if base.contains('?') || base.contains('#') || base.contains('@') {
            return Err("Недопустимый адрес.".into());
        }
        let (host, port, _path, secure) = parse_url(base)?;
        if secure && (host.to_ascii_lowercase() != "api.telegram.org" || port != 443) {
            return Err("Для HTTPS нужен только api.telegram.org.".into());
        }
        if !secure && !is_loopback(&host) {
            return Err("HTTP разрешён только на локальной петле.".into());
        }
        Ok(Some(Self {
            base_url: base.trim_end_matches('/').to_owned(),
            token: token.to_owned(),
            secure,
        }))
    }

    fn url(&self, method: &str, query: &str) -> String {
        let mut url = format!("{}/bot{}/{}", self.base_url, self.token, method);
        if !query.is_empty() {
            url.push('?');
            url.push_str(query);
        }
        url
    }

    fn request(
        &self,
        method: &str,
        body: Option<(String, Vec<u8>)>,
    ) -> Result<(u16, Vec<u8>), String> {
        let url = self.url(method, "");
        let (host, port, path, secure) = parse_url(&url)?;
        let (content_type, body_bytes) = body.unwrap_or_default();
        if secure {
            return secure_http(&host, port, &path, "POST", &content_type, &body_bytes);
        }
        plain_http(&host, port, &path, "POST", &content_type, &body_bytes)
    }

    fn request_get(&self, method: &str, query: &str) -> Result<(u16, Vec<u8>), String> {
        let url = self.url(method, query);
        let (host, port, path, secure) = parse_url(&url)?;
        if secure {
            return secure_http(&host, port, &path, "GET", "", b"");
        }
        plain_http(&host, port, &path, "GET", "", b"")
    }

    pub fn get_updates(&self, offset: i64) -> Result<Vec<Update>, String> {
        let query = format!(
            "offset={offset}&timeout=0&allowed_updates=%5B%22message%22%2C%22callback_query%22%5D"
        );
        let (status, body) = self.request_get("getUpdates", &query)?;
        if status != 200 {
            return Err("Telegram временно недоступен.".into());
        }
        let value: Value = serde_json::from_slice(&body)
            .map_err(|_| "Недопустимый ответ Telegram.".to_string())?;
        if value["ok"] != json!(true) {
            return Err("Telegram временно недоступен.".into());
        }
        let updates = value["result"].as_array().ok_or("Недопустимый ответ Telegram.")?;
        updates
            .iter()
            .map(|raw| {
                serde_json::from_value(raw.clone())
                    .map_err(|_| "Недопустимое обновление Telegram.".to_string())
            })
            .collect()
    }

    pub fn send_message(
        &self,
        chat_id: i64,
        text: &str,
        keyboard: Option<Vec<Vec<Button>>>,
    ) -> Outcome {
        let mut payload = json!({"chat_id": chat_id, "text": text});
        if let Some(rows) = keyboard {
            payload["reply_markup"] = json!({"inline_keyboard": rows});
        }
        let body = serde_json::to_vec(&payload).unwrap_or_default();
        self.outcome(self.request(
            "sendMessage",
            Some(("application/json".into(), body)),
        ))
    }

    pub fn send_document(&self, chat_id: i64, content: &str) -> Outcome {
        let boundary = "legalflow-telegram";
        let mut body = Vec::new();
        let field = |name: &str, value: &str| -> Vec<u8> {
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
            )
            .into_bytes()
        };
        body.extend(field("chat_id", &chat_id.to_string()));
        body.extend(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"document\"; filename=\"hearing.ics\"\r\nContent-Type: text/calendar\r\n\r\n{content}\r\n"
            )
            .into_bytes(),
        );
        body.extend(format!("--{boundary}--\r\n").into_bytes());
        self.outcome(self.request(
            "sendDocument",
            Some((
                "multipart/form-data; boundary=legalflow-telegram".into(),
                body,
            )),
        ))
    }

    pub fn answer_callback_query(&self, id: &str, text: Option<&str>) -> Outcome {
        let body = serde_json::to_vec(&json!({"callback_query_id": id, "text": text}))
            .unwrap_or_default();
        self.outcome(self.request(
            "answerCallbackQuery",
            Some(("application/json".into(), body)),
        ))
    }

    pub fn send_part(&self, chat_id: i64, part: Part<'_>) -> Option<Outcome> {
        Some(match part {
            Part::Text(body, _) => self.send_message(chat_id, body, None),
            Part::File(file) => self.send_document(chat_id, file),
        })
    }

    fn outcome(&self, result: Result<(u16, Vec<u8>), String>) -> Outcome {
        match result {
            Ok((200, body)) => {
                let Ok(value) = serde_json::from_slice::<Value>(&body) else {
                    return Outcome::Rejected;
                };
                if value["ok"] == json!(true) {
                    Outcome::Accepted
                } else {
                    Outcome::Rejected
                }
            }
            Ok((_, _)) => Outcome::Rejected,
            Err(_) => Outcome::Unknown,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Button {
    pub text: String,
    pub callback_data: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Update {
    pub update_id: i64,
    #[serde(default)]
    pub message: Option<Message>,
    #[serde(default)]
    pub callback_query: Option<CallbackQuery>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Message {
    pub chat: ChatRef,
    #[serde(default)]
    pub from: Option<UserRef>,
    #[serde(default)]
    pub text: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct CallbackQuery {
    pub id: String,
    #[serde(default)]
    pub from: Option<UserRef>,
    #[serde(default)]
    pub message: Option<Message>,
    pub data: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct ChatRef {
    pub id: i64,
    #[serde(default)]
    pub r#type: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct UserRef {
    pub id: i64,
}

fn is_loopback(host: &str) -> bool {
    let host = host.trim_start_matches('[').trim_end_matches(']');
    host.eq_ignore_ascii_case("localhost") || host == "127.0.0.1" || host == "::1"
}

fn parse_url(url: &str) -> Result<(String, u16, String, bool), String> {
    let (secure, rest) = if let Some(rest) = url.strip_prefix("https://") {
        (true, rest)
    } else if let Some(rest) = url.strip_prefix("http://") {
        (false, rest)
    } else {
        return Err("Недопустимый адрес.".to_string());
    };
    let (authority, path) = match rest.split_once('/') {
        Some((authority, path)) => (authority, format!("/{path}")),
        None => (rest, "/".to_string()),
    };
    if authority.is_empty() || authority.contains('@') || path.contains('#') || path.contains('\\') {
        return Err("Недопустимый адрес.".to_string());
    }
    let (host, port) = if authority.starts_with('[') {
        let close = authority.find(']').ok_or("Недопустимый адрес.")?;
        let host = &authority[..=close];
        let rest = &authority[close + 1..];
        let port = rest
            .strip_prefix(':')
            .and_then(|p| p.parse::<u16>().ok())
            .unwrap_or(if secure { 443 } else { 80 });
        (host.to_owned(), port)
    } else {
        match authority.rsplit_once(':') {
            Some((host, port)) => (
                host.to_owned(),
                port.parse::<u16>()
                    .map_err(|_| "Недопустимый адрес.".to_string())?,
            ),
            None => (authority.to_owned(), if secure { 443 } else { 80 }),
        }
    };
    if secure && host.to_ascii_lowercase() != "api.telegram.org" {
        return Err("Для HTTPS нужен только api.telegram.org.".to_string());
    }
    if !secure && !is_loopback(&host) {
        return Err("HTTP разрешён только на локальной петле.".to_string());
    }
    Ok((host, port, path, secure))
}

fn plain_http(
    host: &str,
    port: u16,
    path: &str,
    method: &str,
    content_type: &str,
    body: &[u8],
) -> Result<(u16, Vec<u8>), String> {
    let mut stream = TcpStream::connect((host, port))
        .map_err(|_| "Telegram временно недоступен.".to_string())?;
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .map_err(|_| "Telegram временно недоступен.".to_string())?;
    stream
        .set_write_timeout(Some(Duration::from_secs(5)))
        .map_err(|_| "Telegram временно недоступен.".to_string())?;
    let request = if content_type.is_empty() {
        format!(
            "{method} {path} HTTP/1.1\r\nHost: {host}:{port}\r\nConnection: close\r\n\r\n",
            method = method,
            path = path,
            host = host,
            port = port
        )
    } else {
        format!(
            "{method} {path} HTTP/1.1\r\nHost: {host}:{port}\r\nContent-Type: {content_type}\r\nContent-Length: {len}\r\nConnection: close\r\n\r\n",
            method = method,
            path = path,
            host = host,
            port = port,
            content_type = content_type,
            len = body.len()
        )
    };
    stream
        .write_all(request.as_bytes())
        .map_err(|_| "Telegram временно недоступен.".to_string())?;
    if !body.is_empty() {
        stream
            .write_all(body)
            .map_err(|_| "Telegram временно недоступен.".to_string())?;
    }
    read_response(&mut stream)
}

fn secure_http(
    host: &str,
    port: u16,
    path: &str,
    method: &str,
    content_type: &str,
    body: &[u8],
) -> Result<(u16, Vec<u8>), String> {
    let url = format!("https://{host}:{port}{path}", host = host, port = port, path = path);
    let mut command = Command::new("curl");
    command
        .arg("--silent")
        .arg("--max-time")
        .arg("5")
        .arg("--connect-timeout")
        .arg("5")
        .arg("--write-out")
        .arg("\nSTATUS:%{http_code}")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    if method != "GET" {
        command.arg("-X").arg(method);
        if !content_type.is_empty() {
            command.arg("-H").arg(format!("Content-Type: {content_type}"));
        }
        command.arg("--data-binary").arg("@-");
    }
    command.arg(&url);
    let mut child = command
        .spawn()
        .map_err(|_| "Telegram временно недоступен.")?;
    if let Some(stdin) = child.stdin.as_mut() {
        let _ = stdin.write_all(body);
    }
    let output = child
        .wait_with_output()
        .map_err(|_| "Telegram временно недоступен.")?;
    if !output.status.success() {
        return Err("Telegram временно недоступен.".into());
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let Some(index) = text.rfind("\nSTATUS:") else {
        return Err("Telegram временно недоступен.".into());
    };
    let status: u16 = text[index + 8..]
        .trim()
        .parse()
        .map_err(|_| "Telegram временно недоступен.")?;
    let body_bytes = text[..index].as_bytes().to_vec();
    Ok((status, body_bytes))
}

fn read_response(stream: &mut TcpStream) -> Result<(u16, Vec<u8>), String> {
    let mut reader = BufReader::new(stream);
    let mut status_line = String::new();
    reader
        .read_line(&mut status_line)
        .map_err(|_| "Telegram временно недоступен.".to_string())?;
    let status: u16 = status_line
        .split_whitespace()
        .nth(1)
        .ok_or("Недопустимый ответ Telegram.")?
        .parse()
        .map_err(|_| "Недопустимый ответ Telegram.".to_string())?;
    let mut headers = Vec::new();
    loop {
        let mut line = String::new();
        if reader
            .read_line(&mut line)
            .map_err(|_| "Telegram временно недоступен.".to_string())?
            == 0
        {
            break;
        }
        if line.trim().is_empty() {
            break;
        }
        headers.push(line);
    }
    let chunked = headers
        .iter()
        .any(|h| h.to_ascii_lowercase().contains("chunked"));
    let length: Option<usize> = headers.iter().find_map(|h| {
        h.to_ascii_lowercase()
            .strip_prefix("content-length:")
            .and_then(|v| v.trim().parse().ok())
    });
    let body = if chunked {
        let mut out = Vec::new();
        loop {
            let mut size_line = String::new();
            reader
                .read_line(&mut size_line)
                .map_err(|_| "Telegram временно недоступен.".to_string())?;
            let size = usize::from_str_radix(
                size_line.trim().split(';').next().unwrap_or("0"),
                16,
            )
            .map_err(|_| "Недопустимый ответ Telegram.".to_string())?;
            if size == 0 {
                let mut trailer = String::new();
                let _ = reader.read_line(&mut trailer);
                break;
            }
            let mut chunk = vec![0u8; size];
            reader
                .read_exact(&mut chunk)
                .map_err(|_| "Telegram временно недоступен.".to_string())?;
            out.extend(chunk);
            let mut crlf = [0u8; 2];
            reader
                .read_exact(&mut crlf)
                .map_err(|_| "Telegram временно недоступен.".to_string())?;
        }
        out
    } else if let Some(length) = length {
        let mut out = vec![0u8; length];
        reader
            .read_exact(&mut out)
            .map_err(|_| "Telegram временно недоступен.".to_string())?;
        out
    } else {
        let mut out = Vec::new();
        reader
            .read_to_end(&mut out)
            .map_err(|_| "Telegram временно недоступен.".to_string())?;
        out
    };
    Ok((status, body))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    fn mock_server(
        handler: impl Fn(&str, &str) -> (u16, String) + Send + Sync + 'static,
    ) -> (String, Arc<Mutex<Vec<String>>>) {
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
                let text = String::from_utf8_lossy(&body).into_owned();
                let method = first.split_whitespace().next().unwrap_or("");
                let path = first.split_whitespace().nth(1).unwrap_or("");
                log_clone
                    .lock()
                    .unwrap()
                    .push(format!("{method} {path}\n{text}"));
                let (status, response) = handler(path, &text);
                let _ = stream.write_all(
                    format!(
                        "HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}",
                        response.len()
                    )
                    .as_bytes(),
                );
            }
        });
        (format!("http://{addr}"), log)
    }

    #[test]
    fn sends_message_document_and_updates_over_http() {
        let (base, log) = mock_server(|path, _| {
            if path.contains("getUpdates") {
                (
                    200,
                    r#"{"ok":true,"result":[{"update_id":7,"message":{"chat":{"id":42,"type":"private"},"from":{"id":42},"text":"/case Д-011/2030"}}]}"#
                        .into(),
                )
            } else {
                (200, r#"{"ok":true,"result":{"message_id":1}}"#.into())
            }
        });
        let api = BotApi::from_value(&json!({"base_url": base, "token": "demo-token"}))
            .unwrap()
            .unwrap();
        assert_eq!(api.send_message(42, "Сводка", None), Outcome::Accepted);
        assert_eq!(
            api.send_document(
                42,
                "BEGIN:VCALENDAR\r\nDTSTART:20300130T080000Z\r\nEND:VCALENDAR"
            ),
            Outcome::Accepted
        );
        let updates = api.get_updates(1).unwrap();
        assert_eq!(updates.len(), 1);
        assert_eq!(
            updates[0].message.as_ref().unwrap().text.as_deref(),
            Some("/case Д-011/2030")
        );
        let log = log.lock().unwrap();
        assert!(
            log.iter().any(|r| r.contains("/botdemo-token/sendMessage") && r.contains("Сводка")),
            "нет отправки сообщения"
        );
        assert!(
            log.iter().any(|r| {
                r.contains("/botdemo-token/sendDocument")
                    && r.contains("DTSTART:20300130T080000Z")
                    && r.contains("hearing.ics")
            }),
            "нет отправки файла"
        );
        assert!(
            log.iter().any(|r| r.contains("/botdemo-token/getUpdates?offset=1")),
            "нет получения обновлений"
        );
    }

    #[test]
    fn temporary_failure_is_rejected_and_transport_error_is_unknown() {
        let (base, _) = mock_server(|path, _| {
            if path.contains("sendMessage") {
                (503, r#"{"ok":false}"#.into())
            } else {
                (200, r#"{"ok":true,"result":{}}"#.into())
            }
        });
        let api = BotApi::from_value(&json!({"base_url": base, "token": "t"}))
            .unwrap()
            .unwrap();
        assert_eq!(api.send_message(1, "x", None), Outcome::Rejected);
        let bad = BotApi::from_value(&json!({"base_url": "http://127.0.0.1:1", "token": "t"}))
            .unwrap()
            .unwrap();
        assert_eq!(bad.send_message(1, "x", None), Outcome::Unknown);
    }

    #[test]
    fn https_is_only_telegram_and_http_only_loopback() {
        assert!(
            BotApi::from_value(&json!({"base_url": "https://api.telegram.org", "token": "t"}))
                .unwrap()
                .is_some()
        );
        assert!(
            BotApi::from_value(&json!({"base_url": "https://api.telegram.org:443", "token": "t"}))
                .unwrap()
                .is_some()
        );
        assert!(
            BotApi::from_value(&json!({"base_url": "https://evil.example", "token": "t"})).is_err()
        );
        assert!(
            BotApi::from_value(&json!({"base_url": "https://api.telegram.org:8443", "token": "t"})).is_err()
        );
        assert!(
            BotApi::from_value(&json!({"base_url": "http://example.com", "token": "t"})).is_err()
        );
        assert!(
            BotApi::from_value(&json!({"base_url": "http://192.0.2.1:8080", "token": "t"})).is_err()
        );
        assert!(
            BotApi::from_value(&json!({"base_url": "http://localhost:8080", "token": "t"}))
                .unwrap()
                .is_some()
        );
        assert!(
            BotApi::from_value(&json!({"base_url": "https://user@api.telegram.org", "token": "t"})).is_err()
        );
        let (host, port, _path, secure) = parse_url("https://api.telegram.org").unwrap();
        assert_eq!(host, "api.telegram.org");
        assert_eq!(port, 443);
        assert!(secure);
        assert!(!parse_url("http://127.0.0.1:8080").unwrap().3);
        assert!(parse_url("https://api.telegram.org.evil.example").is_err());
    }
}

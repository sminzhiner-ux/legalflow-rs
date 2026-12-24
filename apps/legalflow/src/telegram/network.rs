//! Вызов из отдельного работника, без открытой транзакции SQLite.
//! Сетевой сбой не доказывает, что Telegram не принял сообщение.
use legalflow_storage::{CaseSession, Outcome};
use serde_json::{Value, json};
use std::io::Write;
use std::process::{Command, Stdio};

pub(crate) struct Bot {
    token: String,
    base: String,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Incoming {
    Command(String),
    Button { token: String, callback: String },
}

/// Идентификаторы из обновления только сверяются с ранее подтверждённой
/// привязкой. Перед любым действием отдельно проверяются права на дело.
pub(crate) fn incoming(tx: &CaseSession<'_>, update: &Value) -> Option<Incoming> {
    let binding = tx.telegram_binding().ok().flatten()?;
    let (source, message) = if let Some(callback) = update.get("callback_query") {
        (callback, callback.get("message")?)
    } else {
        let message = update.get("message")?;
        (message, message)
    };
    if source["from"]["is_bot"] != false
        || source["from"]["id"].as_i64()? != binding.user_id
        || message["chat"]["id"].as_i64()? != binding.chat_id
        || message["chat"]["type"] != "private"
    {
        return None;
    }
    if update.get("callback_query").is_some() {
        let token = source["data"].as_str()?.strip_prefix("lf1:")?;
        if token.is_empty() || token.len() > 60 {
            return None;
        }
        let callback = source["id"].as_str()?;
        if callback.is_empty() || callback.len() > 256 {
            return None;
        }
        Some(Incoming::Button {
            token: token.into(),
            callback: callback.into(),
        })
    } else {
        let text = message["text"].as_str()?;
        if text.len() > 4096 {
            return None;
        }
        Some(Incoming::Command(text.into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read};
    use std::net::TcpListener;

    fn server(
        status: &'static str,
        response: &'static str,
    ) -> (u16, std::thread::JoinHandle<(String, Vec<u8>)>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(std::time::Duration::from_secs(10)))
                .unwrap();
            let mut reader = BufReader::new(socket.try_clone().unwrap());
            let mut request = String::new();
            reader.read_line(&mut request).unwrap();
            let mut length = 0;
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if line == "\r\n" {
                    break;
                }
                if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = value.trim().parse().unwrap();
                }
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            if !status.is_empty() {
                write!(
                    socket,
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    response.len(),
                    response
                )
                .unwrap();
            }
            (request, body)
        });
        (port, handle)
    }

    #[test]
    fn accepts_incoming_update_and_sends_a_real_calendar_document() {
        let (port, handle) = server("200 OK", r#"{"ok":true,"result":[{"update_id":7}]}"#);
        let bot = Bot::new("123:demo".into(), Some(port)).unwrap();
        assert_eq!(bot.updates(5).unwrap()[0]["update_id"], 7);
        let (request, body) = handle.join().unwrap();
        assert!(request.contains("/bot123:demo/getUpdates"));
        assert_eq!(serde_json::from_slice::<Value>(&body).unwrap()["offset"], 5);

        let (port, handle) = server("200 OK", r#"{"ok":true,"result":{"message_id":2}}"#);
        let bot = Bot::new("123:demo".into(), Some(port)).unwrap();
        let file = "BEGIN:VCALENDAR\r\nDTSTART:20300130T080000Z\r\nEND:VCALENDAR\r\n";
        assert_eq!(bot.document(101, file), Outcome::Accepted);
        let (request, body) = handle.join().unwrap();
        assert!(request.contains("/sendDocument"));
        let body = String::from_utf8(body).unwrap();
        assert!(body.contains("filename=\"hearing.ics\""));
        assert!(body.contains(file));
    }

    #[test]
    fn explicit_refusal_and_lost_confirmation_are_different() {
        let (port, handle) = server(
            "429 Too Many Requests",
            r#"{"ok":false,"error_code":429}"#,
        );
        let bot = Bot::new("123:demo".into(), Some(port)).unwrap();
        assert_eq!(bot.text(101, "Учебная сводка", None), Outcome::Rejected);
        let (request, body) = handle.join().unwrap();
        assert!(request.contains("/sendMessage"));
        assert_eq!(
            serde_json::from_slice::<Value>(&body).unwrap()["text"],
            "Учебная сводка"
        );

        let (port, handle) = server("", "");
        let bot = Bot::new("123:demo".into(), Some(port)).unwrap();
        assert_eq!(
            bot.document(101, "BEGIN:VCALENDAR\r\nEND:VCALENDAR\r\n"),
            Outcome::Unknown
        );
        handle.join().unwrap();
    }

    #[test]
    fn only_confirmed_private_sender_and_current_buttons_are_accepted() {
        let tmp = tempfile::tempdir().unwrap();
        let mut db = legalflow_storage::Store::open(&tmp.path().join("db")).unwrap();
        let tx = db.case_session().unwrap();
        let mut update = json!({"message":{"from":{"id":101,"is_bot":false},
            "chat":{"id":101,"type":"private"},"text":"/case Д-011/2030"}});
        assert!(incoming(&tx, &update).is_none());
        tx.telegram_bind(101, 101).unwrap();
        assert!(matches!(
            incoming(&tx, &update),
            Some(Incoming::Command(_))
        ));
        update["message"]["from"]["id"] = json!(102);
        assert!(incoming(&tx, &update).is_none());
        update["message"]["from"]["id"] = json!(101);
        update["message"]["chat"]["type"] = json!("group");
        assert!(incoming(&tx, &update).is_none());
        let callback = json!({"callback_query":{"id":"cb", "from":{"id":101,"is_bot":false},
            "message":{"chat":{"id":101,"type":"private"}},"data":"legacy:123"}});
        assert!(incoming(&tx, &callback).is_none());
        let mut current = callback;
        current["callback_query"]["data"] = json!("lf1:abc");
        assert_eq!(
            incoming(&tx, &current),
            Some(Incoming::Button {
                token: "abc".into(),
                callback: "cb".into()
            })
        );
        tx.telegram_revoke_binding().unwrap();
        assert!(incoming(&tx, &current).is_none());
        tx.finish().unwrap();
    }
}

impl Bot {
    pub fn new(token: String, local_port: Option<u16>) -> Option<Self> {
        if token.is_empty()
            || !token
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b':' | b'_' | b'-'))
        {
            return None;
        }
        let base = match local_port {
            Some(0) => return None,
            Some(port) => format!("http://127.0.0.1:{port}"),
            None => "https://api.telegram.org".into(),
        };
        Some(Self { token, base })
    }

    fn call(&self, method: &str, fields: Value) -> Value {
        let python = std::env::var_os("LEGALFLOW_PYTHON").unwrap_or_else(|| "python3".into());
        let child = Command::new(python)
            .arg("-c")
            .arg(include_str!("network.py"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn();
        let Ok(mut child) = child else {
            return json!({"state":"unknown"});
        };
        let request =
            json!({"token":self.token,"base":self.base,"method":method,"fields":fields});
        let sent = child
            .stdin
            .take()
            .is_some_and(|mut input| {
                serde_json::to_writer(&mut input, &request).is_ok() && input.flush().is_ok()
            });
        if !sent {
            let _ = child.kill();
        }
        let Ok(output) = child.wait_with_output() else {
            return json!({"state":"unknown"});
        };
        if !sent || !output.status.success() || output.stdout.len() > 1_048_576 {
            return json!({"state":"unknown"});
        }
        serde_json::from_slice(&output.stdout).unwrap_or_else(|_| json!({"state":"unknown"}))
    }

    pub fn updates(&self, offset: i64) -> Option<Vec<Value>> {
        let response = self.call("getUpdates", json!({"offset":offset,"timeout":0}));
        (response["state"] == "accepted")
            .then(|| response["result"].as_array().cloned())
            .flatten()
    }

    pub fn text(&self, chat: i64, body: &str, keyboard: Option<Value>) -> Outcome {
        let mut fields = json!({"chat_id":chat,"text":body});
        if let Some(keyboard) = keyboard {
            fields["reply_markup"] = keyboard;
        }
        Self::outcome(&self.call("sendMessage", fields))
    }

    pub fn document(&self, chat: i64, file: &str) -> Outcome {
        Self::outcome(&self.call("sendDocument", json!({"chat_id":chat,"document":file})))
    }

    pub fn answer(&self, callback: &str) -> Outcome {
        Self::outcome(&self.call("answerCallbackQuery", json!({"callback_query_id":callback})))
    }

    fn outcome(response: &Value) -> Outcome {
        match response["state"].as_str() {
            Some("accepted") => Outcome::Accepted,
            Some("rejected") => Outcome::Rejected,
            _ => Outcome::Unknown,
        }
    }
}

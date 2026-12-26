//! Только транспорт. Адрес рабочего API фиксирован. У локального сервера
//! отдельный конструктор без доступа к секрету. Ошибки HTTP не журналируем.
use legalflow_storage::Outcome;
use serde_json::{Value, json};
use std::time::Duration;

#[derive(Clone)]
pub(crate) struct Api {
    agent: ureq::Agent,
    base: String,
    timeout: u8,
}

impl Api {
    pub fn new(port: Option<u16>) -> Option<Self> {
        let base = match port {
            Some(port) => format!("http://127.0.0.1:{port}/botExample"),
            None => {
                let path = std::env::var_os("LEGALFLOW_BOT_TOKEN_FILE")?;
                let secret = std::fs::read_to_string(path).ok()?;
                let (id, key) = secret.trim().split_once(':')?;
                if id.parse::<u64>().is_err()
                    || key.is_empty()
                    || !key
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"-_".contains(&c))
                {
                    return None;
                }
                format!("https://api.telegram.org/bot{id}:{key}")
            }
        };
        let config = ureq::Agent::config_builder()
            .proxy(None)
            .max_redirects(0)
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(12)))
            .build();
        Some(Self {
            agent: config.into(),
            base,
            timeout: if port.is_some() { 0 } else { 2 },
        })
    }

    fn post(&self, method: &str, kind: &str, body: &str) -> Option<Value> {
        let mut response = self
            .agent
            .post(format!("{}/{method}", self.base))
            .header("Content-Type", kind)
            .send(body.as_bytes())
            .ok()?;
        let status = response.status();
        let data = response.body_mut().read_to_vec().ok()?;
        let value: Value = serde_json::from_slice(&data).ok()?;
        (status.is_success() || status.is_client_error() && value["ok"] == false).then_some(value)
    }

    pub fn updates(&self, offset: i64) -> Option<Vec<Value>> {
        let args = json!({
            "offset":offset, "timeout":self.timeout, "limit":20,
            "allowed_updates":["message","callback_query"]
        });
        let data = self.post("getUpdates", "application/json", &args.to_string())?;
        if data["ok"] != true {
            return None;
        }
        data["result"].as_array().cloned()
    }

    pub fn answer(&self, id: &str) {
        let args = json!({"callback_query_id":id});
        self.post("answerCallbackQuery", "application/json", &args.to_string());
    }

    pub fn text(&self, chat: i64, text: &str, rows: Vec<Value>) -> Outcome {
        self.text_id(chat, text, rows).0
    }

    pub fn text_id(&self, chat: i64, text: &str, rows: Vec<Value>) -> (Outcome, Option<i64>) {
        let mut args = json!({
            "chat_id":chat, "text":text,
            "link_preview_options":{"is_disabled":true}
        });
        if !rows.is_empty() {
            args["reply_markup"] = json!({"inline_keyboard":rows});
        }
        let reply = self.post("sendMessage", "application/json", &args.to_string());
        let id = reply
            .as_ref()
            .and_then(|v| v["result"]["message_id"].as_i64());
        let outcome = result(reply, chat);
        let id = id.filter(|id| *id > 0 && outcome == Outcome::Accepted);
        (outcome, id)
    }

    pub fn file(&self, chat: i64, file: &str) -> Outcome {
        let name = if file.contains("\r\nDTSTART;VALUE=DATE:") {
            "deadline.ics"
        } else {
            "hearing.ics"
        };
        let mut boundary = "LegalFlowCalendar".to_owned();
        while file.contains(&boundary) {
            boundary.push('X');
        }
        let body = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"chat_id\"\r\n\r\n{chat}\r\n\
             --{boundary}\r\nContent-Disposition: form-data; name=\"document\"; filename=\"{name}\"\r\n\
             Content-Type: text/calendar; charset=utf-8\r\n\r\n{file}\r\n--{boundary}--\r\n"
        );
        let kind = format!("multipart/form-data; boundary={boundary}");
        result(self.post("sendDocument", &kind, &body), chat)
    }
}

fn result(reply: Option<Value>, chat: i64) -> Outcome {
    let Some(value) = reply else {
        return Outcome::Unknown;
    };
    if value["ok"] == true
        && value["result"]["chat"]["id"] == chat
        && value["result"]["message_id"].is_i64()
    {
        Outcome::Accepted
    } else if value["ok"] == false && value["error_code"].is_i64() {
        Outcome::Rejected
    } else {
        Outcome::Unknown
    }
}

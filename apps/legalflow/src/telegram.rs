//! Оба канала возвращают только нормализованный исход каждой передачи.
pub(crate) mod api;

use crate::notifications::{Context, Part, Sender, attempt_view, authorized};
use legalflow_storage::{Outcome, Store};
use serde::Deserialize;
use serde_json::json;
use std::ffi::OsStr;
use std::path::Path;

#[derive(Deserialize)]
struct Scenario {
    #[serde(flatten)]
    context: Context,
    reply: Reply,
}

#[derive(Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reply {
    #[default]
    Accepted,
    Rejected,
    Lost,
    Interrupted,
    TextLost,
    FileRejected,
}

#[derive(Default)]
pub struct Telegram {
    pub text: String,
    pub files: Vec<String>,
}

impl Telegram {
    pub fn send(&mut self, reply: Reply, part: Part<'_>) -> Option<Outcome> {
        let result = match (reply, &part) {
            (Reply::Rejected, _) | (Reply::FileRejected, Part::File(_)) => {
                return Some(Outcome::Rejected);
            }
            (Reply::TextLost, Part::Text(..)) => Some(Outcome::Unknown),
            (_, Part::Text(_, true, _)) => Some(Outcome::Accepted),
            (Reply::Lost, _) => Some(Outcome::Unknown),
            (Reply::Interrupted, _) => None,
            _ => Some(Outcome::Accepted),
        };
        match part {
            Part::Text(body, _, _) => self.text = body.into(),
            Part::File(file) => self.files.push(file.into()),
        }
        result
    }

    pub fn received(&self) -> bool {
        !self.text.is_empty() || !self.files.is_empty()
    }
}

pub fn run(path: &OsStr, db: &Path) -> Result<String, String> {
    let file = std::fs::File::open(path).map_err(|_| "Не удалось открыть пример доставки.")?;
    let Scenario { context, reply } = serde_json::from_reader(std::io::BufReader::new(file))
        .map_err(|_| "Проверьте формат примера доставки.")?;
    let denied = || json!({"status":"Нет разрешения на отправку","received":[]}).to_string();
    if !context.permitted() {
        return Ok(denied());
    }
    let mut store = Store::open(db).map_err(|_| "Не удалось открыть учебную базу.")?;
    let mut chat = Telegram::default();
    let mut sender = Sender {
        chat: &context.chat,
        now: context.as_of,
        delayed: None,
        send: &mut |part| chat.send(reply, part),
    };
    let error = "Не удалось завершить доставку. Проверьте историю попыток.";
    sender
        .deliver(&mut store, &context, false)
        .map_err(|_| error)?;
    let tx = store.case_session().map_err(|_| error)?;
    if !authorized(&tx, &context.chat).map_err(|_| error)? {
        return Ok(denied());
    }
    let (state, history) = tx.hearing(&context.hearing).map_err(|_| error)?;
    let file_waiting = sender
        .waiting_file(&tx, &state, &history)
        .map_err(|_| error)?
        .is_some();
    let attempts = history
        .iter()
        .map(|a| attempt_view(&tx, a))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| error)?;
    let mut received = Vec::new();
    if chat.received() {
        received.push(json!({
            "recipient":context.chat.recipient, "text":chat.text, "ics":chat.files.first()
        }));
    }
    let waiting = tx.pending(&context.hearing).map_err(|_| error)?.len();
    let report = json!({
        "attempts":attempts, "waiting":waiting, "file_waiting":file_waiting, "received":received
    });
    serde_json::to_string_pretty(&report).map_err(|_| "Не удалось вывести отчёт.".into())
}

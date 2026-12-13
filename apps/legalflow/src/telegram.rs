//! Имитация личного чата. Список принятых передач относится только к этому запуску.
use crate::notifications::{self, Context, Message};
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

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Reply {
    Accepted,
    Rejected,
    Lost,
    Interrupted,
}

struct Telegram {
    reply: Reply,
    received: Vec<Message>,
}

impl Telegram {
    fn send(&mut self, message: Message) -> Option<Outcome> {
        let result = match self.reply {
            Reply::Accepted => Some(Outcome::Accepted),
            Reply::Lost => Some(Outcome::Unknown),
            Reply::Interrupted => None,
            Reply::Rejected => return Some(Outcome::Rejected),
        };
        self.received.push(message);
        result
    }
}

pub fn run(path: &OsStr, db: &Path) -> Result<String, String> {
    let file = std::fs::File::open(path).map_err(|_| "Не удалось открыть пример доставки.")?;
    let Scenario { context, reply } = serde_json::from_reader(std::io::BufReader::new(file))
        .map_err(|_| "Проверьте формат примера доставки.")?;
    let mut chat = Telegram {
        reply,
        received: Vec::new(),
    };
    if !context.permitted() {
        return Ok(json!({"status": "Нет разрешения на отправку", "received": []}).to_string());
    }
    let mut store = Store::open(db).map_err(|_| "Не удалось открыть учебную базу.")?;
    notifications::deliver(&mut store, &context, |message| chat.send(message))
        .map_err(|_| "Не удалось завершить доставку. Проверьте историю попыток.")?;
    let batch = store
        .delivery(&context.hearing)
        .map_err(|_| "Не удалось прочитать историю попыток.")?;
    let attempts: Vec<_> = batch
        .attempts()
        .iter()
        .map(|a| {
            let result = match a.outcome {
                Outcome::Accepted => "Принято",
                Outcome::Rejected => "Временный отказ",
                Outcome::Unknown => "Результат неизвестен",
            };
            json!({
                "job": a.job, "recipient": a.recipient, "at": a.at,
                "summary": a.summary, "result": result
            })
        })
        .collect();
    let report = json!({
        "attempts": attempts,
        "waiting": batch.pending().len(),
        "received": chat.received
    });
    serde_json::to_string_pretty(&report).map_err(|_| "Не удалось вывести отчёт.".into())
}

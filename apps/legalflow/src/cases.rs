//! Общий сценарий добавления дела, разового запроса и проверки выбранного источника.
mod card;
mod history;
mod schedule;
mod summary;

use crate::notifications::{Chat, source_name};
use card::{Profile, valid_link, valid_number};
use chrono::{DateTime, Utc};
use history::{Page, Stream};
use legalflow_hearings::Source;
use legalflow_storage::{CaseSession, Store};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::ffi::OsStr;
use std::path::Path;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Action {
    Open,
    Monitor,
    Poll,
    Schedule,
    Mail,
}

#[derive(Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Mode {
    MailOnly,
    Monitor,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    action: Action,
    #[serde(default)]
    query: String,
    restore: Option<DateTime<Utc>>,
    client: Option<String>,
    mode: Option<Mode>,
    as_of: DateTime<Utc>,
    chat: Chat,
    #[serde(default)]
    known_clients: Vec<String>,
    cards: Vec<Value>,
}

#[derive(Deserialize)]
struct Card {
    #[serde(flatten)]
    profile: Profile,
    #[serde(default)]
    kad: Value,
    #[serde(default)]
    mail: Value,
}

#[derive(Serialize)]
struct Receipt {
    recipient: String,
    text: String,
    files: Vec<String>,
}

#[derive(Deserialize, Serialize)]
struct Confirmation {
    at: DateTime<Utc>,
    text: String,
    attachments: usize,
}

#[derive(Deserialize, Serialize)]
struct Case {
    confirmed: Vec<Confirmation>,
    profile: Profile,
    client: String,
    mode: Option<Mode>,
    kad: Stream,
    mail: Stream,
}

impl Case {
    fn read(tx: &CaseSession<'_>, link: &str) -> Result<Option<Self>> {
        Ok(tx
            .load(link)?
            .map(|s| serde_json::from_str(&s))
            .transpose()?)
    }

    fn view(&self) -> Value {
        let warnings: Vec<_> = [self.kad.warning(), self.mail.warning()]
            .into_iter()
            .flatten()
            .collect();
        let mut view = json!({
            "link": self.profile.link(), "card": self.heading(),
            "client": self.client, "mode": self.mode,
            "kad_count": self.kad.len(), "mail_count": self.mail.len(),
            "kad_success": self.kad.success(), "mail_success": self.mail.success(),
            "warning": (!warnings.is_empty()).then(|| warnings.join("\n")),
            "confirmed": self.confirmed, "deadlines": self.deadlines(),
        });
        if self.mode.is_none() {
            view["modes"] = json!(["Только почта", "Взять на контроль"]);
        }
        view
    }
}

impl Request {
    fn receipt(&self, text: String, files: Vec<String>) -> Receipt {
        Receipt {
            recipient: self.chat.recipient.clone(),
            text,
            files,
        }
    }

    fn choose(&self, p: &Profile) -> Value {
        let suggested = p.suggest(&self.known_clients);
        let prompt = match suggested {
            Some(party) => format!("Представляем {}?", party.name),
            None => "Чьи интересы мы представляем?".into(),
        };
        json!({
            "link": p.link(), "number": p.number, "court": p.court, "title": p.title,
            "stage": p.stage, "parties": p.parties, "prompt": prompt,
            "suggested": suggested.map(|party| &party.id),
        })
    }

    fn process(
        &self,
        store: &mut Store,
        calls: &mut Vec<&str>,
        received: &mut Vec<Receipt>,
    ) -> Result<Value> {
        let tx = store.case_session()?;
        let (source, saved) = match self.action {
            Action::Open => (Source::Kad, None),
            action => {
                let Some(case) = Case::read(&tx, &self.query)? else {
                    return Ok(json!({"warning": "Сначала выберите дело и клиента."}));
                };
                let controlled = case.mode == Some(Mode::Monitor);
                if (action == Action::Poll && !controlled)
                    || (action == Action::Monitor && controlled && case.kad.success().is_some())
                    || (action == Action::Mail && case.mode.is_none())
                {
                    return Ok(case.view());
                }
                let source = if action == Action::Mail {
                    Source::Mail
                } else {
                    Source::Kad
                };
                (source, Some(case))
            }
        };
        if source == Source::Kad
            && let Some(since) = tx.paused_since()?
        {
            return Ok(json!({"paused_since": since, "warning": schedule::PAUSED}));
        }
        calls.push(source_name(source));
        let matches = self.lookup(&self.query)?;
        if source == Source::Kad && matches.iter().any(Card::challenge) {
            self.pause(tx, received)?;
            return Ok(json!({"paused_since": self.as_of, "warning": schedule::PAUSED}));
        }
        if matches.iter().any(|c| c.profile.validate().is_err()) {
            return Ok(json!({"warning": "Проверьте реквизиты найденных производств."}));
        }
        let [card] = matches.as_slice() else {
            let choices: Vec<_> = matches
                .iter()
                .map(|c| {
                    let p = &c.profile;
                    json!({"link": p.link(), "court": p.court, "title": p.title,
                        "stage": p.stage, "parties": p.parties})
                })
                .collect();
            let prompt = if choices.is_empty() {
                "Карточка не найдена."
            } else {
                "Выберите производство."
            };
            return Ok(json!({"prompt": prompt, "choices": choices}));
        };
        let profile = &card.profile;
        let key = profile.link();
        let existing = match saved {
            Some(case) => Some(case),
            None => Case::read(&tx, &key)?,
        };
        let mut case = match existing {
            Some(mut case) => {
                if !case.profile.same_case(profile) {
                    return Ok(json!({"warning": "Реквизиты дела различаются. Требуется сверка."}));
                }
                if self.action == Action::Open {
                    if case.mode.is_none() {
                        case.mode = self.mode;
                    } else if case.mode != Some(Mode::Monitor) || case.kad.success().is_some() {
                        return Ok(case.view());
                    }
                } else if self.action == Action::Monitor {
                    case.mode = Some(Mode::Monitor);
                }
                case
            }
            None => {
                let Some(client) = self.client.as_ref() else {
                    return Ok(self.choose(profile));
                };
                if !profile.parties.iter().any(|p| p.id == *client) {
                    return Ok(self.choose(profile));
                }
                Case {
                    confirmed: Vec::new(),
                    profile: profile.clone(),
                    client: client.clone(),
                    mode: self.mode,
                    kad: Stream::default(),
                    mail: Stream::default(),
                }
            }
        };
        if source == Source::Mail || case.mode == Some(Mode::Monitor) {
            case.process_page(&tx, self, card, source, received)?;
        }
        case.save(tx, self, received)?;
        Ok(case.view())
    }

    // Учебный источник не открывает URL и не обращается к сети.
    fn lookup(&self, query: &str) -> Result<Vec<Card>> {
        let by_link = valid_link(query);
        let mut matches = Vec::new();
        for raw in &self.cards {
            let card: Card = match serde_json::from_value(raw.clone()) {
                Ok(card) => card,
                Err(_) if self.action == Action::Schedule => continue,
                Err(e) => return Err(e.into()),
            };
            if (by_link && card.profile.link() == query)
                || (!by_link && card.profile.number == query)
            {
                matches.push(card);
            }
        }
        Ok(matches)
    }
}

impl Card {
    fn challenge(&self) -> bool {
        self.kad["confirmation_required"] == true
    }
}

impl Case {
    fn save(&mut self, tx: CaseSession<'_>, req: &Request, messages: &[Receipt]) -> Result<()> {
        for message in messages {
            self.confirmed.push(Confirmation {
                at: req.as_of,
                text: message.text.clone(),
                attachments: message.files.len(),
            });
        }
        tx.save(&self.profile.link(), &serde_json::to_string(self)?)
    }

    fn process_page(
        &mut self,
        tx: &CaseSession<'_>,
        req: &Request,
        card: &Card,
        source: Source,
        received: &mut Vec<Receipt>,
    ) -> Result<()> {
        let first = source == Source::Kad && self.kad.success().is_none();
        let (raw, stream) = if source == Source::Kad {
            (&card.kad, &mut self.kad)
        } else {
            (&card.mail, &mut self.mail)
        };
        let page: Page = serde_json::from_value(raw.clone())?;
        let name = source_name(source);
        if !stream.advance(&page, source, req.as_of)? {
            return Ok(());
        }
        let notices = self.accept(tx, source, &page, req.as_of)?;
        if source == Source::Kad {
            self.profile = card.profile.clone();
        }
        if first {
            received.push(self.summary(tx, req)?);
            return Ok(());
        }
        for event in notices {
            let date = event.date.format("%d.%m.%Y");
            let text = format!("{}\n{name} · {date} · {}", self.heading(), event.title);
            received.push(req.receipt(text, Vec::new()));
        }
        self.deliver(tx, req, received)
    }
}

pub fn run(path: &OsStr, db: &Path) -> std::result::Result<String, String> {
    let file = std::fs::File::open(path).map_err(|_| "Не удалось открыть пример дела.")?;
    let req: Request = serde_json::from_reader(std::io::BufReader::new(file))
        .map_err(|_| "Проверьте формат примера дела.")?;
    if req.action == Action::Schedule && req.chat.permitted() {
        let mut store = Store::open(db).map_err(|_| "Не удалось открыть учебную базу.")?;
        let report = req
            .schedule(&mut store)
            .map_err(|e| format!("Не удалось завершить обход. {e}"))?;
        return serde_json::to_string_pretty(&report)
            .map_err(|_| "Не удалось вывести отчёт.".into());
    }
    let mut calls = Vec::new();
    let mut received = Vec::new();
    let number = req.action == Action::Open && valid_number(&req.query);
    let mut result = if !req.chat.permitted() {
        json!({"warning": "Нет разрешения на отправку."})
    } else if !number && !valid_link(&req.query) {
        json!({"warning": "Проверьте номер или ссылку на карточку КАД."})
    } else {
        let mut store = Store::open(db).map_err(|_| "Не удалось открыть учебную базу.")?;
        req.process(&mut store, &mut calls, &mut received)
            .map_err(|e| format!("Не удалось обработать дело. {e}"))?
    };
    result["calls"] = json!(calls);
    result["received"] = json!(received);
    serde_json::to_string_pretty(&result).map_err(|_| "Не удалось вывести отчёт.".into())
}

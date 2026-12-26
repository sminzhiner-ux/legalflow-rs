//! Кнопки хранят только назначение. Дату и адресата заново читаем из карточки.
use super::{Case, Channel, Command, Request, Result, State, Task, authorized, result};
use crate::cases::documents::deadlines::Order;
use chrono::{DateTime, Utc};
use legalflow_storage::{CaseSession, Outcome, Store};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub(super) enum Screen {
    Summary(usize),
    Dispatch(i64),
}

fn short(order: &Order) -> String {
    let action: String = order.source.action.chars().take(24).collect();
    let date = order
        .source
        .day
        .map_or_else(|| "сверка".into(), |day| day.format("%d.%m.%Y").to_string());
    format!("{date} · {action}")
}

#[derive(Clone, Serialize, Deserialize)]
pub(super) enum Choice {
    Page(usize, Option<String>),
    Hidden(String, bool),
    File(String, String),
}

impl Choice {
    pub(super) fn deferred(&self) -> Option<String> {
        match self {
            Self::File(ticket, _) | Self::Hidden(ticket, true) => Some(ticket.clone()),
            _ => None,
        }
    }

    pub(super) fn file_request(&self, key: &str) -> Option<Command> {
        if let Self::File(ticket, _) = self {
            Some(Command::Deadlines(Self::File(ticket.clone(), key.into())))
        } else {
            None
        }
    }
}

pub(super) fn query(text: &str) -> Option<(&str, Command)> {
    let (case, request) = match text.trim().strip_prefix("/lf40 ") {
        Some(tail) => match tail.trim().split_once(' ') {
            None => return Some((tail.trim(), Command::Open)),
            Some(pair) => pair,
        },
        None => ("", text.trim()),
    };
    let request = request.to_lowercase();
    let role = match request.trim() {
        "все сроки" | "покажи все сроки" => None,
        "покажи сроки ответчика" => Some("ответчик"),
        "покажи сроки истца" => Some("истец"),
        "покажи сроки заявителя" => Some("заявитель"),
        "покажи сроки третьего лица" => Some("третье лицо"),
        "покажи сроки кредитора" => Some("кредитор"),
        "покажи сроки должника" => Some("должник"),
        _ => return None,
    };
    let action = Choice::Page(0, role.map(str::to_owned));
    Some((case, Command::Deadlines(action)))
}

impl State {
    fn add(&mut self, link: &str, text: &str, choice: Choice) -> Value {
        self.button(link, text, Command::Deadlines(choice))
    }

    fn actions(&mut self, rows: &mut Vec<Value>, link: &str, o: &Order, detail: bool) {
        if !o.active {
            return;
        }
        if o.source.day.is_some() {
            let label = format!("В календарь · {}", short(o));
            let action = Choice::File(o.ticket(), String::new());
            rows.push(self.add(link, &label, action));
        }
        if o.personal() {
            let text = if o.hidden {
                "Вернуть"
            } else {
                "Скрыть из плана"
            };
            let label: String = if detail {
                text.into()
            } else {
                format!("{text} · {}", short(o))
            };
            let action = Choice::Hidden(o.ticket(), !o.hidden);
            rows.push(self.add(link, &label, action));
        }
    }

    pub(super) fn order_buttons(
        &mut self,
        tx: &CaseSession<'_>,
        rows: &mut Vec<Value>,
        case: &Case,
        now: DateTime<Utc>,
        screen: Screen,
    ) -> Result<()> {
        let link = case.profile.link();
        let orders = case.orders(now);
        if orders.iter().any(|o| o.proceeding.is_some()) {
            rows.push(self.add(&link, "Все сроки", Choice::Page(0, None)));
        }
        let mut shown = Vec::new();
        for (index, o) in orders.iter().filter(|o| o.visible()).enumerate() {
            let selected = match screen {
                Screen::Summary(n) => index < n,
                Screen::Dispatch(id) => tx
                    .order_delivery(&link, &o.ticket())?
                    .is_some_and(|d| d.dispatch == Some(id)),
            };
            if selected {
                shown.push((short(o), o));
            }
        }
        for (label, o) in shown.iter().take(4) {
            if shown.iter().filter(|(s, _)| s == label).count() == 1 {
                self.actions(rows, &link, o, false);
            }
        }
        Ok(())
    }

    fn page(
        &mut self,
        case: &Case,
        orders: &[Order],
        page: usize,
        role: &Option<String>,
        rows: &mut Vec<Value>,
    ) -> String {
        let link = case.profile.link();
        let items: Vec<_> = orders
            .iter()
            .filter(|o| o.proceeding.is_some() && role.as_ref().is_none_or(|r| *r == o.source.role))
            .collect();
        let title = role.as_ref().map_or("Все сроки", String::as_str);
        let n = items.len();
        let Some(o) = items.get(page) else {
            return format!("{}\n{title}\nНет распоряжений для показа.", case.heading());
        };
        let status = if o.party.is_none() {
            "Сверьте адресата"
        } else if !o.active {
            "Дата прошла"
        } else if o.hidden {
            "Скрыто из плана"
        } else if o.ours {
            "Наш клиент"
        } else {
            "Другой участник"
        };
        self.actions(rows, &link, o, true);
        for (label, target) in [
            ("Назад", page.checked_sub(1)),
            ("Дальше", page.checked_add(1)),
        ] {
            if let Some(i) = target.filter(|i| *i < n) {
                rows.push(self.add(&link, label, Choice::Page(i, role.clone())));
            }
        }
        if role.is_some() {
            rows.push(self.add(&link, "Все сроки", Choice::Page(0, None)));
        }
        let quote: String = o.source.quote.chars().take(800).collect();
        let tail = if quote.len() < o.source.quote.len() {
            "…"
        } else {
            ""
        };
        format!(
            "{}\n{title} · {} из {n}\n{status}\nАкт {} · {}\n«{quote}{tail}»",
            case.heading(),
            page + 1,
            o.event,
            o.in_plan(orders)
        )
    }

    pub(super) fn deadlines(
        &mut self,
        db: &mut Store,
        req: &Request,
        channel: &Channel,
        task: &Task,
        choice: &Choice,
    ) -> Result<()> {
        let link = &task.link;
        let now = channel.at();
        let blocked = if let Choice::File(ticket, _) = choice {
            super::super::calendar::Target::order(link, ticket, false)
                .blocked(db, &req.chat, now)?
        } else {
            false
        };
        let tx = db.case_session()?;
        let Some(mut case) = Case::read(&tx, link)? else {
            self.pending = None;
            return self.save(tx);
        };
        if case.as_of(now) > now || !channel.current(link, false) {
            return Ok(());
        }
        let orders = case.orders(now);
        let find = |ticket: &str| {
            orders
                .iter()
                .find(|o| o.proceeding.is_some() && o.ticket() == ticket)
        };
        let mut rows = Vec::new();
        let mut file = None;
        let mut call = None;
        let unavailable = if blocked {
            "Сверьте срок по акту. Не удалось подтвердить оригинал."
        } else {
            "Сверьте срок по акту. Подтверждённой даты для выдачи сейчас нет."
        };
        self.pending = None;
        let body = match choice {
            Choice::Page(index, role) => self.page(&case, &orders, *index, role, &mut rows),
            Choice::Hidden(ticket, hidden) => {
                if let Some(o) = find(ticket).filter(|o| o.personal()) {
                    case.set_hidden(&tx, o, now, *hidden)?;
                    rows.push(self.add(link, "Все сроки", Choice::Page(0, None)));
                    let message = if *hidden {
                        "Скрыто из плана. Запись в календаре не меняется."
                    } else {
                        "Возвращено в план."
                    };
                    format!("{}\n{}\n{message}", case.heading(), o.label())
                } else {
                    unavailable.into()
                }
            }
            Choice::File(ticket, key) => {
                let event = find(ticket)
                    .filter(|_| !blocked)
                    .and_then(|o| o.event(&case));
                let delivery = tx.order_delivery(link, ticket)?;
                let waiting = delivery.as_ref().is_some_and(|d| {
                    !d.skipped
                        && (matches!(d.text, None | Some(Outcome::Rejected))
                            || d.text == Some(Outcome::Accepted)
                                && matches!(d.file, None | Some(Outcome::Rejected)))
                });
                let auto = event.is_some()
                    && waiting
                    && channel.policy.allows(link, true)
                    && authorized(&tx, &req.chat)?;
                let request = if event.is_none() { unavailable } else { ticket };
                if self.used.get(key).is_some_and(|used| used == request) {
                    let lost = delivery.is_some_and(|d| d.text == Some(Outcome::Unknown))
                        && self.awaiting_text.remove(key).is_some();
                    if !lost {
                        return self.save(tx);
                    }
                }
                self.used.insert(key.clone(), request.into());
                if auto {
                    self.awaiting_text.insert(key.clone(), 0);
                    return self.save(tx);
                }
                if let Some(event) = event {
                    let target = super::super::calendar::Target::order(link, ticket, false);
                    file = target.file(&tx, &req.chat, event, now)?;
                    if file.is_none() {
                        return self.park(tx, task, key);
                    }
                }
                call = Some((self.requests.len(), key));
                self.requests.push(json!({
                    "ticket":ticket, "at":now, "file":file.is_some(),
                    "result":result(Outcome::Unknown),
                }));
                unavailable.into()
            }
        };
        let prior = self.uncertain;
        self.uncertain = true;
        self.save(tx)?;
        let chat = channel.policy.owner;
        let outcome = if !channel.current(link, false) || !req.can_view(db) {
            Outcome::Rejected
        } else if let Some(file) = file {
            if let Some(file) = file.checked(db, &req.chat)?
                && req.can_view(db)
                && channel.current(link, false)
            {
                channel.api.file(chat, &file)
            } else if let Some((index, key)) = call {
                self.requests[index]["file"] = json!(false);
                let verify = "Сверьте срок по акту. Оригинал или дата не подтверждены.";
                self.used.insert(key.clone(), verify.into());
                self.save(db.case_session()?)?;
                if req.can_view(db) && channel.current(link, false) {
                    channel.api.text(chat, verify, Vec::new())
                } else {
                    Outcome::Rejected
                }
            } else {
                Outcome::Rejected
            }
        } else {
            channel.api.text(chat, &body, rows)
        };
        self.uncertain = prior || outcome == Outcome::Unknown;
        if let Some((index, key)) = call {
            self.requests[index]["result"] = json!(result(outcome));
            if outcome == Outcome::Rejected {
                return self.park(db.case_session()?, task, key);
            }
        }
        if outcome == Outcome::Rejected {
            self.pending = Some(task.clone());
        }
        self.save(db.case_session()?)
    }
}

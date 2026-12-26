//! Ответ принимаем только к подсказке для одного заседания и одной версии.
//! В чате нет собственного алгоритма выбора времени или часового пояса.
use super::{Case, Channel, Command, Request, Result, State, Task, authorized};
use chrono::{DateTime, NaiveDateTime, Utc};
use legalflow_hearings::{Action, Edit, Fact, Identity, Status};
use legalflow_matching::{Entry, History, Link};
use legalflow_storage::{CaseSession, Outcome, Store};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeSet;

const FORM: &str =
    "Нажмите «Ответить» на это сообщение и укажите дату и время суда в формате ДД.ММ.ГГГГ ЧЧ:ММ.";
const STALE: &str =
    "Сведения изменились. Откройте дело заново и сверьте заседание. Правка не применена.";

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Ticket {
    id: Identity,
    version: i64,
}

#[derive(Clone, Serialize, Deserialize)]
pub(super) enum Choice {
    Ask(Ticket),
    Invalid(Ticket),
    Apply(Ticket, Action),
    Receipt { ticket: Ticket, saved: bool },
}

impl Choice {
    pub(super) fn deferred(&self) -> Option<String> {
        match self {
            Self::Apply(ticket, _) => Some(ticket.id.key()),
            _ => None,
        }
    }
}

fn origin(history: &History) -> Option<(&str, String)> {
    let hearing = history.hearing();
    let order = hearing.current_order()?;
    let acts: BTreeSet<_> = history
        .records()
        .filter(|(record, link)| {
            record.order == Some(order) && matches!(link, Link::Confirmed { .. })
        })
        .filter_map(|(record, _)| record.act_id.as_deref())
        .collect();
    if acts.len() != 1 || hearing.order_warning().is_some() {
        return None;
    }
    let label = match hearing.status() {
        Status::Scheduled(slot) => slot.label(),
        Status::Review => {
            let mut variants = BTreeSet::new();
            for (fact, _, _) in hearing.current_facts() {
                let Fact::Scheduled(slot) = fact else {
                    return None;
                };
                variants.insert(slot.label());
            }
            if variants.is_empty() {
                return None;
            }
            variants.into_iter().take(4).collect::<Vec<_>>().join("\n")
        }
        _ => return None,
    };
    Some((acts.into_iter().next()?, label))
}

impl State {
    pub(super) fn correction_button(
        &mut self,
        tx: &CaseSession<'_>,
        link: &str,
        history: &History,
    ) -> Result<Option<Value>> {
        let hearing = history.hearing();
        if origin(history).is_none() {
            return Ok(None);
        }
        let id = hearing.identity();
        let when = match hearing.status() {
            Status::Scheduled(slot) => slot.local().format("%d.%m.%Y %H:%M").to_string(),
            Status::Review => "сверка".into(),
            _ => return Ok(None),
        };
        let label = format!("Исправить · {when} · {}", id.hearing_id);
        let ticket = Ticket {
            id: id.clone(),
            version: tx.hearing_version(id)?,
        };
        let action = Command::Correction(Choice::Ask(ticket));
        Ok(Some(self.button(link, &label, action)))
    }

    pub(super) fn review_buttons(
        &mut self,
        tx: &CaseSession<'_>,
        case: &Case,
        now: DateTime<Utc>,
        dispatch: i64,
        rows: &mut Vec<Value>,
    ) -> Result<()> {
        for id in case.hearings(tx)? {
            let (history, attempts) = tx.hearing(&id)?;
            if attempts.last().and_then(|a| a.dispatch) == Some(dispatch)
                && case.delay(&history, now).is_none()
                && let Some(edit) = self.correction_button(tx, &case.profile.link(), &history)?
            {
                rows.push(edit);
            }
        }
        Ok(())
    }

    pub(super) fn reply(&mut self, msg: &Value, date: i64) -> Option<Task> {
        let reply = &msg["reply_to_message"];
        if reply["chat"]["id"] != msg["chat"]["id"] || reply["from"]["is_bot"] != true {
            return None;
        }
        let key = reply["message_id"].as_i64()?;
        let task = self.prompts.get(&key)?;
        let Command::Correction(Choice::Ask(ticket)) = &task.command else {
            return None;
        };
        if date < self.policy.as_ref()?.cases.get(&task.link)?.since {
            return None;
        }
        let text = msg["text"].as_str()?.trim();
        let fmt = "%d.%m.%Y %H:%M";
        let action = match NaiveDateTime::parse_from_str(text, fmt) {
            Ok(local) if local.format(fmt).to_string() == text => {
                Choice::Apply(ticket.clone(), Action::Manual { local })
            }
            _ => Choice::Invalid(ticket.clone()),
        };
        let link = task.link.clone();
        self.clear_menu(&link);
        Some(Task {
            link,
            command: Command::Correction(action),
        })
    }

    pub(super) fn correct(
        &mut self,
        db: &mut Store,
        req: &Request,
        channel: &Channel,
        task: &Task,
        choice: &Choice,
    ) -> Result<()> {
        let ticket = match choice {
            Choice::Ask(t) | Choice::Invalid(t) | Choice::Apply(t, _) => t,
            Choice::Receipt { ticket, .. } => ticket,
        };
        let id = &ticket.id;
        let link = &task.link;
        let now = channel.at();
        let tx = db.case_session()?;
        self.pending = None;
        let Some(case) = Case::read(&tx, link)? else {
            return self.save(tx);
        };
        if case.profile.key() != id.case_key() {
            return self.save(tx);
        }
        let (mut history, _) = tx.hearing(id)?;
        // Сбой чтения прав или изменение другого дела не должны снять
        // сохранённую команду. Подтверждённый отзыв обработает synchronize.
        if !channel.current(link, false) {
            return Err("Сверьте права перед правкой.".into());
        }
        let mut saved = matches!(choice, Choice::Receipt { saved: true, .. });
        let mut body = if saved {
            "Правка сохранена. Сведения изменились. Сверьте заседание в карточке.".into()
        } else {
            STALE.to_owned()
        };
        let mut prompt = false;
        let mut rows = Vec::new();
        if case.as_of(now) <= now
            && case.delay(&history, now).is_none()
            && tx.hearing_version(id)? == ticket.version
            && let Some((act, label)) = origin(&history)
        {
            let heading = format!(
                "{}\nЗаседание {} · акт {act}",
                case.heading(),
                id.hearing_id
            );
            if let Choice::Apply(_, action) = choice {
                let edit = Edit {
                    act_id: act.into(),
                    author: "Владелец".into(),
                    edited_at: now,
                    action: *action,
                };
                let selection = history.apply(Entry::Edit(edit.clone()));
                match selection {
                    Err(reason) => body = format!("{heading}\nПравка не применена. {reason}."),
                    Ok(change) => {
                        let notify =
                            channel.policy.allows(link, true) && authorized(&tx, &req.chat)?;
                        if !channel.current(link, false) {
                            return Err("Сверьте права перед записью правки.".into());
                        }
                        tx.record_edit(id, edit, notify)?;
                        if notify && change.is_some() {
                            // Одно уведомление и файл отправит общая очередь.
                            return self.save(tx);
                        }
                        saved = true;
                    }
                }
            } else if matches!(choice, Choice::Receipt { .. }) {
                body = format!("{heading}\nПравка не применена. Сверьте заседание в карточке.");
            } else {
                prompt = true;
                let hint = match choice {
                    Choice::Invalid(_) => "Проверьте дату и время. ",
                    _ => "",
                };
                body = format!("{heading}\n{label}\n{hint}{FORM}");
                if history.hearing().selected().is_some() {
                    for (text, action) in [
                        ("Отменить правку", Action::Undo {}),
                        ("Выбирать автоматически", Action::Automatic {}),
                    ] {
                        let apply = Choice::Apply(ticket.clone(), action);
                        rows.push(self.button(link, text, Command::Correction(apply)));
                    }
                }
            }
            if saved {
                let status = match history.hearing().status() {
                    Status::Scheduled(slot) if slot.start <= now => {
                        format!(
                            "{}. Указанное время уже прошло. Новый файл не выдаётся.",
                            slot.label()
                        )
                    }
                    Status::Scheduled(slot) => slot.label(),
                    _ => "Нужна сверка. Файл приостановлен.".into(),
                };
                body = format!("{heading}\nВыбор сохранён. {status}");
                rows = self.calendar(&tx, &case, now)?;
            }
        }
        // Повтор подтверждает ровно то решение, которое уже записано.
        // Новый акт не меняет версию первоначального ответа.
        let retry = if prompt || matches!(choice, Choice::Receipt { .. }) {
            choice.clone()
        } else {
            let ticket = Ticket {
                id: id.clone(),
                version: tx.hearing_version(id)?,
            };
            Choice::Receipt { ticket, saved }
        };
        let prior = self.uncertain;
        self.uncertain = true;
        self.save(tx)?;
        let (outcome, message_id) = if req.can_view(db) && channel.current(link, false) {
            channel.api.text_id(channel.policy.owner, &body, rows)
        } else {
            (Outcome::Rejected, None)
        };
        if prompt && let Some(key) = message_id {
            self.prompts.insert(
                key,
                Task {
                    link: link.clone(),
                    command: Command::Correction(Choice::Ask(ticket.clone())),
                },
            );
        }
        if outcome == Outcome::Rejected {
            self.pending = Some(Task {
                link: link.clone(),
                command: Command::Correction(retry),
            });
        }
        self.uncertain = prior || outcome == Outcome::Unknown;
        self.save(db.case_session()?)
    }
}

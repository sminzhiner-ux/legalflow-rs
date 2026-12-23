//! Обработка обновлений Telegram Bot API. Права берутся только из
//! доверенной привязки и политики в базе, а не из текста сообщения или кнопки.
use super::{Case, Mode, Result};
use crate::notifications::{Chat, binding_active};
use crate::telegram_bot::{BotApi, Button, Update};
use chrono::{DateTime, Utc};
use legalflow_storage::{CaseSession, Store};
use legalflow_kad::CARD;

pub(super) fn poll(store: &mut Store, api: &BotApi, template: &Chat, now: DateTime<Utc>) -> Result<()> {
    let offset = {
        let tx = store.case_session()?;
        let offset = tx.last_update_id()? + 1;
        tx.finish()?;
        offset
    };
    for update in api.get_updates(offset).map_err(|_| "Telegram временно недоступен.".into())? {
        process(store, api, &update, template, now)?;
    }
    Ok(())
}

fn authorized(store: &mut Store, chat_id: i64, user_id: i64, template: &Chat) -> Result<bool> {
    let tx = store.case_session()?;
    let chat = Chat {
        recipient: template.recipient.clone(),
        chat_id: Some(chat_id),
        user_id: Some(user_id),
        confirmed_private_chat: template.confirmed_private_chat,
        access: template.access,
        subscribed: template.subscribed,
        channel_allowed: template.channel_allowed,
    };
    let ok = binding_active(&tx, &chat)? && crate::notifications::authorized(&tx, &chat)?;
    tx.finish()?;
    Ok(ok)
}

fn policy_chat(store: &mut Store) -> Result<Option<Chat>> {
    let tx = store.case_session()?;
    let record = tx.demo_access()?;
    tx.finish()?;
    Ok(record.and_then(|data| serde_json::from_str::<Chat>(&data).ok()))
}

fn send(store: &mut Store, api: &BotApi, chat_id: i64, text: &str, keyboard: Option<Vec<Vec<Button>>>) {
    let _ = api.send_message(chat_id, text, keyboard);
}

fn find_case(tx: &CaseSession<'_>, query: &str) -> Result<Option<Case>> {
    if let Some(case) = Case::read(tx, query)? {
        return Ok(Some(case));
    }
    for key in tx.keys()? {
        if let Some(case) = Case::read(tx, &key)?
            && case.profile.number == query
        {
            return Ok(Some(case));
        }
    }
    Ok(None)
}

fn case_by_key(tx: &CaseSession<'_>, key: &str) -> Result<Option<Case>> {
    Case::read(tx, &format!("{CARD}{key}"))
}

fn set_subscribed(store: &mut Store, subscribed: bool) -> Result<()> {
    let Some(mut policy) = policy_chat(store)? else {
        return Ok(());
    };
    policy.subscribed = subscribed;
    let tx = store.case_session()?;
    tx.set_demo_access(&serde_json::to_string(&policy)?)?;
    tx.finish()?;
    Ok(())
}

pub(super) fn process(store: &mut Store, api: &BotApi, update: &Update, template: &Chat, now: DateTime<Utc>) -> Result<()> {
    let (chat_id, user_id, chat_type) = match (&update.message, &update.callback_query) {
        (Some(message), _) => (
            message.chat.id,
            message.from.as_ref().map(|u| u.id),
            message.chat.r#type.clone(),
        ),
        (None, Some(callback)) => (
            callback.message.as_ref().map(|m| m.chat.id),
            callback.from.as_ref().map(|u| u.id),
            callback.message.as_ref().map(|m| m.chat.r#type.clone()),
        ),
        _ => return Ok(()),
    };
    let Some(chat_id) = chat_id else { return Ok(()); };
    let Some(user_id) = user_id else { return Ok(()); };
    {
        let tx = store.case_session()?;
        if !tx.mark_update(update.update_id, &now.to_rfc3339())? {
            tx.finish()?;
            return Ok(());
        }
        tx.finish()?;
    }
    if chat_type.as_deref() != Some("private") {
        return Ok(());
    }
    if !authorized(store, chat_id, user_id, template)? {
        return Ok(());
    }
    if let Some(message) = &update.message {
        return handle_message(store, api, chat_id, message.text.as_deref().unwrap_or(""), now);
    }
    let Some(callback) = &update.callback_query else { return Ok(()) };
    let Some(data) = callback.data.strip_prefix("lf:") else {
        // Кнопки прежней версии не исполняем.
        return Ok(());
    };
    handle_callback(store, api, chat_id, data, &callback.id, now)
}

fn handle_message(store: &mut Store, api: &BotApi, chat_id: i64, text: &str, now: DateTime<Utc>) -> Result<()> {
    let mut parts = text.split_whitespace();
    let command = parts.next().unwrap_or("");
    match command {
        "/start" => {
            send(store, api, chat_id, "Чат подтверждён доверенным источником. Укажите номер дела или ссылку: /case <номер>.", None);
        }
        "/status" => {
            let subscribed = policy_chat(store)?.is_some_and(|c| c.subscribed);
            send(store, api, chat_id, &format!("Чат подтверждён. Уведомления: {}. Контроль дел продолжается независимо от подписки.", if subscribed { "включены" } else { "отключены" }), None);
        }
        "/unsubscribe" => {
            set_subscribed(store, false)?;
            send(store, api, chat_id, "Уведомления отключены. Контроль дела продолжается.", None);
        }
        "/subscribe" => {
            set_subscribed(store, true)?;
            send(store, api, chat_id, "Уведомления включены.", None);
        }
        "/revoke" => {
            let tx = store.case_session()?;
            tx.revoke_chat(chat_id, &now.to_rfc3339())?;
            tx.finish()?;
            send(store, api, chat_id, "Привязка отозвана. Кнопки и очередь больше не выдадут сведения.", None);
        }
        "/case" => {
            let query = parts.collect::<Vec<_>>().join(" ");
            if query.is_empty() {
                send(store, api, chat_id, "Укажите номер дела или ссылку.", None);
                return Ok(());
            }
            let tx = store.case_session()?;
            let Some(case) = find_case(&tx, &query)? else {
                tx.finish()?;
                send(store, api, chat_id, "Дело не найдено в учебных данных.", None);
                return Ok(());
            };
            let summary = case.summary(&tx, now)?;
            let hearings = case.hearings(&tx)?;
            tx.finish()?;
            let key = case.profile.key();
            let mut keyboard = Vec::new();
            keyboard.push(case.profile.parties.iter().map(|p| Button {
                text: format!("Сторона: {}", p.name),
                callback_data: format!("lf:side:{key}|{}", p.id),
            }).collect());
            keyboard.push(vec![
                Button { text: "Взять на контроль".into(), callback_data: format!("lf:mode:{key}|monitor") },
                Button { text: "Только почта".into(), callback_data: format!("lf:mode:{key}|mail_only") },
            ]);
            if !hearings.is_empty() {
                keyboard.push(hearings.iter().map(|id| Button {
                    text: "В календарь".into(),
                    callback_data: format!("lf:cal:{}", id.key()),
                }).collect());
            }
            send(store, api, chat_id, &summary.body, Some(keyboard));
        }
        _ => {
            send(store, api, chat_id, "Команда не поддерживается. Используйте /case <номер>.", None);
        }
    }
    Ok(())
}

fn handle_callback(store: &mut Store, api: &BotApi, chat_id: i64, data: &str, callback_id: &str, now: DateTime<Utc>) -> Result<()> {
    let (kind, rest) = data.split_once(':').ok_or("Недопустимая кнопка.")?;
    match kind {
        "side" => {
            let Some((key, party)) = rest.split_once('|') else { return Ok(()) };
            let tx = store.case_session()?;
            let Some(mut case) = case_by_key(&tx, key)? else { tx.finish()?; return Ok(()) };
            if !case.profile.parties.iter().any(|p| p.id == party) {
                tx.finish()?;
                return Ok(());
            }
            case.client = party.to_owned();
            case.put(&tx)?;
            tx.finish()?;
            api.answer_callback_query(callback_id, Some("Сторона изменена."));
            send(store, api, chat_id, "Сторона изменена.", None);
        }
        "mode" => {
            let Some((key, mode)) = rest.split_once('|') else { return Ok(()) };
            let mode = match mode {
                "monitor" => Mode::Monitor,
                "mail_only" => Mode::MailOnly,
                _ => return Ok(()),
            };
            let tx = store.case_session()?;
            let Some(mut case) = case_by_key(&tx, key)? else { tx.finish()?; return Ok(()) };
            let was_monitor = case.mode == Some(Mode::Monitor);
            case.mode = Some(mode);
            case.put(&tx)?;
            if mode == Mode::Monitor && !was_monitor {
                tx.queue_notice(&case.profile.link(), None)?;
            }
            tx.finish()?;
            api.answer_callback_query(callback_id, Some("Режим изменён."));
            send(store, api, chat_id, "Режим изменён.", None);
        }
        "cal" => {
            let parts: Vec<_> = rest.split('.').collect();
            if parts.len() != 4 {
                api.answer_callback_query(callback_id, Some("Файл недоступен."));
                return Ok(());
            }
            let tx = store.case_session()?;
            let Some(case) = case_by_key(&tx, &parts[0..3].join("."))? else {
                tx.finish()?;
                api.answer_callback_query(callback_id, Some("Файл недоступен."));
                return Ok(());
            };
            let id = case.profile.identity(parts[3]);
            let (history, _) = tx.hearing(&id)?;
            let hearing = history.hearing();
            let Some(slot) = hearing.calendar_slot(now) else {
                tx.finish()?;
                api.answer_callback_query(callback_id, Some("Файл недоступен."));
                return Ok(());
            };
            let file = hearing.calendar(now).unwrap_or_default();
            let key = format!("cal:{chat_id}:{}:{}", id.key(), slot.label());
            let seen = tx.action_seen(&key)?;
            tx.finish()?;
            if seen {
                api.answer_callback_query(callback_id, Some("Файл уже выдан."));
                return Ok(());
            }
            if api.send_document(chat_id, &file) == legalflow_storage::Outcome::Accepted {
                let tx = store.case_session()?;
                tx.mark_action(&key, &now.to_rfc3339())?;
                tx.finish()?;
                api.answer_callback_query(callback_id, Some("Файл отправлен."));
            } else {
                api.answer_callback_query(callback_id, Some("Файл не отправлен. Повторите позже."));
            }
        }
        _ => {}
    }
    Ok(())
}


#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    fn mock() -> (String, Arc<Mutex<Vec<String>>>) {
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
                    if line.trim().is_empty() { break; }
                    headers.push(line);
                }
                let len: usize = headers.iter().find_map(|h| h.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse().ok())).unwrap_or(0);
                let mut body = vec![0u8; len];
                let _ = reader.read_exact(&mut body);
                log_clone.lock().unwrap().push(format!("{} {}", first.split_whitespace().nth(1).unwrap_or(""), String::from_utf8_lossy(&body)));
                let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 24\r\nConnection: close\r\n\r\n{\"ok\":true,\"result\":{}}");
            }
        });
        (format!("http://{addr}"), log)
    }

    fn seeded() -> (tempfile::TempDir, Store, super::super::Request) {
        let tmp = tempfile::tempdir().unwrap();
        let mut db = Store::open(&tmp.path().join("bot.sqlite")).unwrap();
        let req: super::super::Request = serde_json::from_str(include_str!("../../../../examples/case.json")).unwrap();
        let mut req = req;
        req.chat.chat_id = Some(42);
        req.chat.user_id = Some(42);
        req.accept_source(&mut db, &mut Vec::new(), |_| unreachable!()).unwrap();
        let tx = db.case_session().unwrap();
        tx.bind_chat(42, 42, "2030-01-15T06:00:00Z").unwrap();
        tx.finish().unwrap();
        (tmp, db, req)
    }

    fn api(base: &str) -> BotApi {
        BotApi::from_value(&serde_json::json!({"base_url": base, "token": "demo-token"})).unwrap().unwrap()
    }

    fn update(id: i64, kind: &str, data: &str) -> Update {
        let raw = match kind {
            "msg" => serde_json::json!({"update_id": id, "message": {"chat": {"id": 42, "type": "private"}, "from": {"id": 42}, "text": data}}),
            "group" => serde_json::json!({"update_id": id, "message": {"chat": {"id": -1, "type": "supergroup"}, "from": {"id": 42}, "text": data}}),
            "other" => serde_json::json!({"update_id": id, "message": {"chat": {"id": 42, "type": "private"}, "from": {"id": 99}, "text": data}}),
            "cal" => serde_json::json!({"update_id": id, "callback_query": {"id": format!("cb{id}"), "from": {"id": 42}, "message": {"chat": {"id": 42, "type": "private"}}, "data": data}}),
            "legacy" => serde_json::json!({"update_id": id, "callback_query": {"id": format!("cb{id}"), "from": {"id": 42}, "message": {"chat": {"id": 42, "type": "private"}}, "data": data}}),
            _ => panic!("kind"),
        };
        serde_json::from_value(raw).unwrap()
    }

    #[test]
    fn bound_case_sends_one_summary_and_duplicate_update_is_ignored() {
        let (base, log) = mock();
        let (_, mut db, req) = seeded();
        let api = api(&base);
        let now: DateTime<Utc> = "2030-01-15T06:00:00Z".parse().unwrap();
        process(&mut db, &api, &update(1, "msg", "/case Д-011/2030"), &req.chat, now).unwrap();
        process(&mut db, &api, &update(1, "msg", "/case Д-011/2030"), &req.chat, now).unwrap();
        let log = log.lock().unwrap();
        assert_eq!(log.iter().filter(|r| r.contains("/sendMessage")).count(), 1);
        assert!(log.iter().any(|r| r.contains("Д-011/2030") && r.contains("lf:side:") && r.contains("lf:cal:")));
    }

    #[test]
    fn unbound_user_group_and_legacy_callbacks_send_nothing() {
        let (base, log) = mock();
        let (_, mut db, req) = seeded();
        let api = api(&base);
        let now: DateTime<Utc> = "2030-01-15T06:00:00Z".parse().unwrap();
        process(&mut db, &api, &update(2, "other", "/case Д-011/2030"), &req.chat, now).unwrap();
        process(&mut db, &api, &update(3, "group", "/case Д-011/2030"), &req.chat, now).unwrap();
        process(&mut db, &api, &update(4, "legacy", "calendar"), &req.chat, now).unwrap();
        assert!(log.lock().unwrap().is_empty());
    }

    #[test]
    fn calendar_button_sends_one_file_and_revoke_blocks_it() {
        let (base, log) = mock();
        let (_, mut db, req) = seeded();
        let api = api(&base);
        let now: DateTime<Utc> = "2030-01-15T06:00:00Z".parse().unwrap();
        let data = "lf:cal:romashka11.first.demo.session";
        process(&mut db, &api, &update(5, "cal", data), &req.chat, now).unwrap();
        process(&mut db, &api, &update(6, "cal", data), &req.chat, now).unwrap();
        let log = log.lock().unwrap();
        assert_eq!(log.iter().filter(|r| r.contains("/sendDocument")).count(), 1);
        assert!(log.iter().any(|r| r.contains("DTSTART:20300128T080000Z")));
        drop(log);
        let tx = db.case_session().unwrap();
        tx.revoke_chat(42, &now.to_rfc3339()).unwrap();
        tx.finish().unwrap();
        process(&mut db, &api, &update(7, "cal", data), &req.chat, now).unwrap();
        assert_eq!(log.lock().unwrap().iter().filter(|r| r.contains("/sendDocument")).count(), 1);
    }

    #[test]
    fn unsubscribe_keeps_monitoring() {
        let (base, log) = mock();
        let (_, mut db, req) = seeded();
        let api = api(&base);
        let now: DateTime<Utc> = "2030-01-15T06:00:00Z".parse().unwrap();
        process(&mut db, &api, &update(8, "msg", "/unsubscribe"), &req.chat, now).unwrap();
        assert!(log.lock().unwrap().iter().any(|r| r.contains("Уведомления отключены")));
        let tx = db.case_session().unwrap();
        let case = Case::read(&tx, &format!("{CARD}romashka11.first.demo")).unwrap().unwrap();
        assert_eq!(case.mode, Some(Mode::Monitor));
        tx.finish().unwrap();
    }
}

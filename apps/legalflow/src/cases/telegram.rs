//! Обработка обновлений Telegram Bot API. Права берутся только из
//! доверенной привязки и политики в базе, а не из текста сообщения или кнопки.
use super::{Card, Case, Mode, Result};
use crate::notifications::{Chat, binding_active, owner};
use crate::telegram_bot::{BotApi, Button, Update};
use chrono::{DateTime, Utc};
use legalflow_storage::{CaseSession, Outcome, Store};
use legalflow_kad::CARD;
use serde_json::Value;

pub(super) fn poll(
    store: &mut Store,
    api: &BotApi,
    template: &Chat,
    now: DateTime<Utc>,
    cards: Option<&Vec<Value>>,
) -> Result<()> {
    let offset = {
        let tx = store.case_session()?;
        let offset = tx.last_update_id()? + 1;
        tx.finish()?;
        offset
    };
    let mut deferred = Vec::new();
    for update in api
        .get_updates(offset)
        .map_err(|_| "Telegram временно недоступен.".to_string())?
    {
        if is_calendar_callback(&update) {
            deferred.push(update);
        } else {
            process(store, api, &update, template, now, cards)?;
        }
    }
    for update in deferred {
        process(store, api, &update, template, now, cards)?;
    }
    Ok(())
}

fn is_calendar_callback(update: &Update) -> bool {
    update
        .callback_query
        .as_ref()
        .is_some_and(|callback| callback.data.starts_with("lf:cal:"))
}

fn interactive_authorized(
    store: &mut Store,
    chat_id: i64,
    user_id: i64,
    template: &Chat,
) -> Result<bool> {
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
    let ok = binding_active(&tx, &chat)? && owner(&tx, &chat)?.is_some();
    tx.finish()?;
    Ok(ok)
}

fn policy_chat(store: &mut Store) -> Result<Option<Chat>> {
    let tx = store.case_session()?;
    let record = tx.demo_access()?;
    tx.finish()?;
    Ok(record.and_then(|data| serde_json::from_str::<Chat>(&data).ok()))
}

fn send(
    store: &mut Store,
    api: &BotApi,
    chat_id: i64,
    user_id: i64,
    template: &Chat,
    text: &str,
    keyboard: Option<Vec<Vec<Button>>>,
) -> Outcome {
    if !interactive_authorized(store, chat_id, user_id, template).unwrap_or(false) {
        return Outcome::Rejected;
    }
    api.send_message(chat_id, text, keyboard)
}

fn answer(
    store: &mut Store,
    api: &BotApi,
    chat_id: i64,
    user_id: i64,
    template: &Chat,
    callback_id: &str,
    text: &str,
) {
    if !interactive_authorized(store, chat_id, user_id, template).unwrap_or(false) {
        return;
    }
    api.answer_callback_query(callback_id, Some(text));
}

fn find_cases(tx: &CaseSession<'_>, query: &str) -> Result<Vec<Case>> {
    if let Some(case) = Case::read(tx, query)? {
        return Ok(vec![case]);
    }
    let mut found = Vec::new();
    for key in tx.keys()? {
        if let Some(case) = Case::read(tx, &key)?
            && case.profile.number == query
        {
            found.push(case);
        }
    }
    Ok(found)
}

fn find_cards(cards: Option<&Vec<Value>>, query: &str) -> Vec<Card> {
    let Some(cards) = cards else {
        return Vec::new();
    };
    cards
        .iter()
        .filter_map(|value| serde_json::from_value::<Card>(value.clone()).ok())
        .filter(|card| {
            card.profile.number == query
                || card.profile.link() == query
                || format!("{CARD}{}", card.profile.key()) == query
        })
        .collect()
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

fn send_summary(
    store: &mut Store,
    api: &BotApi,
    chat_id: i64,
    user_id: i64,
    template: &Chat,
    case: &Case,
    now: DateTime<Utc>,
) -> Result<()> {
    let tx = store.case_session()?;
    let summary = case.summary(&tx, now)?;
    let hearings = case.hearings(&tx)?;
    tx.finish()?;
    let key = case.profile.key();
    let mut keyboard = Vec::new();
    keyboard.push(
        case.profile
            .parties
            .iter()
            .map(|p| Button {
                text: format!("Сторона: {}", p.name),
                callback_data: format!("lf:side:{key}|{}", p.id),
            })
            .collect(),
    );
    keyboard.push(vec![
        Button {
            text: "Взять на контроль".into(),
            callback_data: format!("lf:mode:{key}|monitor"),
        },
        Button {
            text: "Только почта".into(),
            callback_data: format!("lf:mode:{key}|mail_only"),
        },
    ]);
    if !hearings.is_empty() {
        keyboard.push(
            hearings
                .iter()
                .map(|id| Button {
                    text: "В календарь".into(),
                    callback_data: format!("lf:cal:{}", id.key()),
                })
                .collect(),
        );
    }
    send(store, api, chat_id, user_id, template, &summary.body, Some(keyboard));
    Ok(())
}

fn send_choices(
    store: &mut Store,
    api: &BotApi,
    chat_id: i64,
    user_id: i64,
    template: &Chat,
    keys: Vec<(String, String, String)>,
) {
    let text = format!(
        "Выберите производство:\n{}",
        keys
            .iter()
            .map(|(_, court, stage)| format!("- {court} · {stage}"))
            .collect::<Vec<_>>()
            .join("\n")
    );
    let keyboard = keys
        .iter()
        .map(|(key, court, stage)| Button {
            text: format!("{court} · {stage}"),
            callback_data: format!("lf:open:{key}"),
        })
        .collect::<Vec<_>>()
        .into_iter()
        .map(|button| vec![button])
        .collect();
    send(store, api, chat_id, user_id, template, &text, Some(keyboard));
}

fn open_new_case(
    store: &mut Store,
    api: &BotApi,
    chat_id: i64,
    user_id: i64,
    template: &Chat,
    card: &Card,
    now: DateTime<Utc>,
) -> Result<()> {
    if card.profile.validate().is_err() {
        send(
            store,
            api,
            chat_id,
            user_id,
            template,
            "Проверьте реквизиты найденного дела.",
            None,
        );
        return Ok(());
    }
    let client = card
        .profile
        .parties
        .first()
        .map(|party| party.id.clone())
        .unwrap_or_default();
    let case = Case::initial(&card.profile, client, None);
    let tx = store.case_session()?;
    if case_by_key(&tx, &card.profile.key())?.is_none() {
        case.put(&tx)?;
    }
    tx.finish()?;
    let tx = store.case_session()?;
    let Some(case) = case_by_key(&tx, &card.profile.key())? else {
        tx.finish()?;
        return Ok(());
    };
    tx.finish()?;
    send_summary(store, api, chat_id, user_id, template, &case, now)
}

pub(super) fn process(
    store: &mut Store,
    api: &BotApi,
    update: &Update,
    template: &Chat,
    now: DateTime<Utc>,
    cards: Option<&Vec<Value>>,
) -> Result<()> {
    let (chat_id, user_id, chat_type) = match (&update.message, &update.callback_query) {
        (Some(message), _) => (
            Some(message.chat.id),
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
    let Some(chat_id) = chat_id else { return Ok(()) };
    let Some(user_id) = user_id else { return Ok(()) };
    {
        let tx = store.case_session()?;
        if !tx.mark_update(update.update_id, &now.to_rfc3339())? {
            tx.finish()?;
            return Ok(());
        }
        tx.finish()?;
    }
    let result = process_claimed(store, api, update, template, now, chat_id, user_id, cards);
    if result.is_err() {
        if let Ok(tx) = store.case_session() {
            let _ = tx.unmark_update(update.update_id);
            let _ = tx.finish();
        }
    }
    result
}

fn process_claimed(
    store: &mut Store,
    api: &BotApi,
    update: &Update,
    template: &Chat,
    now: DateTime<Utc>,
    chat_id: i64,
    user_id: i64,
    cards: Option<&Vec<Value>>,
) -> Result<()> {
    let chat_type = match (&update.message, &update.callback_query) {
        (Some(message), _) => message.chat.r#type.clone(),
        (None, Some(callback)) => callback.message.as_ref().map(|m| m.chat.r#type.clone()),
        _ => None,
    };
    if chat_type.as_deref() != Some("private") {
        return Ok(());
    }
    if !interactive_authorized(store, chat_id, user_id, template)? {
        return Ok(());
    }
    if let Some(message) = &update.message {
        return handle_message(
            store,
            api,
            chat_id,
            user_id,
            template,
            message.text.as_deref().unwrap_or(""),
            now,
            cards,
        );
    }
    let Some(callback) = &update.callback_query else { return Ok(()) };
    let Some(data) = callback.data.strip_prefix("lf:") else {
        // Кнопки прежней версии не исполняем.
        return Ok(());
    };
    handle_callback(
        store,
        api,
        chat_id,
        user_id,
        template,
        data,
        &callback.id,
        now,
        cards,
    )
}

fn handle_message(
    store: &mut Store,
    api: &BotApi,
    chat_id: i64,
    user_id: i64,
    template: &Chat,
    text: &str,
    now: DateTime<Utc>,
    cards: Option<&Vec<Value>>,
) -> Result<()> {
    let mut parts = text.split_whitespace();
    let command = parts.next().unwrap_or("");
    match command {
        "/start" => {
            send(
                store,
                api,
                chat_id,
                user_id,
                template,
                "Чат подтверждён доверенным источником. Укажите номер дела или ссылку: /case <номер>.",
                None,
            );
        }
        "/status" => {
            let subscribed = policy_chat(store)?.is_some_and(|c| c.subscribed);
            send(
                store,
                api,
                chat_id,
                user_id,
                template,
                &format!(
                    "Чат подтверждён. Уведомления: {}. Контроль дел продолжается независимо от подписки.",
                    if subscribed { "включены" } else { "отключены" }
                ),
                None,
            );
        }
        "/unsubscribe" => {
            set_subscribed(store, false)?;
            send(
                store,
                api,
                chat_id,
                user_id,
                template,
                "Уведомления отключены. Контроль дела продолжается. Разовый просмотр и календарь остаются доступны.",
                None,
            );
        }
        "/subscribe" => {
            set_subscribed(store, true)?;
            send(
                store,
                api,
                chat_id,
                user_id,
                template,
                "Уведомления включены.",
                None,
            );
        }
        "/revoke" => {
            let tx = store.case_session()?;
            tx.revoke_chat(chat_id, &now.to_rfc3339())?;
            tx.finish()?;
            let _ = api.send_message(
                chat_id,
                "Привязка отозвана. Кнопки и очередь больше не выдадут сведения.",
                None,
            );
        }
        "/case" => {
            let query = parts.collect::<Vec<_>>().join(" ");
            if query.is_empty() {
                send(
                    store,
                    api,
                    chat_id,
                    user_id,
                    template,
                    "Укажите номер дела или ссылку.",
                    None,
                );
                return Ok(());
            }
            let tx = store.case_session()?;
            let cases = find_cases(&tx, &query)?;
            tx.finish()?;
            return match cases.as_slice() {
                [case] => send_summary(store, api, chat_id, user_id, template, &case, now),
                [] => {
                    let found = find_cards(cards, &query);
                    match found.as_slice() {
                        [card] => {
                            open_new_case(store, api, chat_id, user_id, template, card, now)
                        }
                        [] => {
                            send(
                                store,
                                api,
                                chat_id,
                                user_id,
                                template,
                                "Дело не найдено в учебных данных.",
                                None,
                            );
                            Ok(())
                        }
                        _ => {
                            send_choices(
                                store,
                                api,
                                chat_id,
                                user_id,
                                template,
                                found
                                    .iter()
                                    .map(|card| {
                                        (
                                            card.profile.key(),
                                            card.profile.court.clone(),
                                            card.profile.stage.clone(),
                                        )
                                    })
                                    .collect(),
                            );
                            Ok(())
                        }
                    }
                }
                _ => {
                    send_choices(
                        store,
                        api,
                        chat_id,
                        user_id,
                        template,
                        cases
                            .iter()
                            .map(|case| {
                                (
                                    case.profile.key(),
                                    case.profile.court.clone(),
                                    case.profile.stage.clone(),
                                )
                            })
                            .collect(),
                    );
                    Ok(())
                }
            }
        }
        _ => {
            send(
                store,
                api,
                chat_id,
                user_id,
                template,
                "Команда не поддерживается. Используйте /case <номер>.",
                None,
            );
        }
    }
    Ok(())
}

fn handle_callback(
    store: &mut Store,
    api: &BotApi,
    chat_id: i64,
    user_id: i64,
    template: &Chat,
    data: &str,
    callback_id: &str,
    now: DateTime<Utc>,
    cards: Option<&Vec<Value>>,
) -> Result<()> {
    let (kind, rest) = data.split_once(':').ok_or("Недопустимая кнопка.")?;
    match kind {
        "side" => {
            let Some((key, party)) = rest.split_once('|') else { return Ok(()) };
            if !interactive_authorized(store, chat_id, user_id, template)? {
                return Ok(());
            }
            let tx = store.case_session()?;
            let Some(mut case) = case_by_key(&tx, key)? else {
                tx.finish()?;
                return Ok(());
            };
            if !case.profile.parties.iter().any(|p| p.id == party) {
                tx.finish()?;
                return Ok(());
            }
            case.client = party.to_owned();
            case.put(&tx)?;
            tx.finish()?;
            answer(store, api, chat_id, user_id, template, callback_id, "Сторона изменена.");
            send(store, api, chat_id, user_id, template, "Сторона изменена.", None);
        }
        "mode" => {
            let Some((key, mode)) = rest.split_once('|') else { return Ok(()) };
            let mode = match mode {
                "monitor" => Mode::Monitor,
                "mail_only" => Mode::MailOnly,
                _ => return Ok(()),
            };
            if !interactive_authorized(store, chat_id, user_id, template)? {
                return Ok(());
            }
            let tx = store.case_session()?;
            let Some(mut case) = case_by_key(&tx, key)? else {
                tx.finish()?;
                return Ok(());
            };
            let was_monitor = case.mode == Some(Mode::Monitor);
            case.mode = Some(mode);
            case.put(&tx)?;
            if mode == Mode::Monitor && !was_monitor {
                tx.queue_notice(&case.profile.link(), None)?;
            }
            tx.finish()?;
            answer(store, api, chat_id, user_id, template, callback_id, "Режим изменён.");
            send(store, api, chat_id, user_id, template, "Режим изменён.", None);
        }
        "cal" => handle_calendar(
            store,
            api,
            chat_id,
            user_id,
            template,
            rest,
            callback_id,
            now,
        )?,
        "open" => {
            let tx = store.case_session()?;
            let Some(case) = case_by_key(&tx, rest)? else {
                tx.finish()?;
                let found = find_cards(cards, &format!("{CARD}{rest}"))
                    .into_iter()
                    .find(|card| card.profile.key() == rest);
                if let Some(card) = found {
                    open_new_case(store, api, chat_id, user_id, template, &card, now)?;
                }
                return Ok(());
            };
            tx.finish()?;
            send_summary(store, api, chat_id, user_id, template, &case, now)?;
        }
        _ => {}
    }
    Ok(())
}

fn handle_calendar(
    store: &mut Store,
    api: &BotApi,
    chat_id: i64,
    user_id: i64,
    template: &Chat,
    rest: &str,
    callback_id: &str,
    now: DateTime<Utc>,
) -> Result<()> {
    let parts: Vec<_> = rest.split('.').collect();
    if parts.len() != 4 {
        answer(
            store,
            api,
            chat_id,
            user_id,
            template,
            callback_id,
            "Файл недоступен.",
        );
        return Ok(());
    }
    let tx = store.case_session()?;
    let Some(case) = case_by_key(&tx, &parts[0..3].join("."))? else {
        tx.finish()?;
        answer(
            store,
            api,
            chat_id,
            user_id,
            template,
            callback_id,
            "Файл недоступен.",
        );
        return Ok(());
    };
    let id = case.profile.identity(parts[3]);
    let (history, _) = tx.hearing(&id)?;
    let hearing = history.hearing();
    let Some(slot) = hearing.calendar_slot(now) else {
        tx.finish()?;
        answer(
            store,
            api,
            chat_id,
            user_id,
            template,
            callback_id,
            "Файл недоступен.",
        );
        return Ok(());
    };
    let key = format!("cal:{chat_id}:{}:{}", id.key(), slot.label());
    let seen = tx.action_seen(&key)?;
    let unknown_seen = tx.action_seen(&format!("{key}:unknown"))?;
    tx.finish()?;
    if seen {
        answer(
            store,
            api,
            chat_id,
            user_id,
            template,
            callback_id,
            "Файл уже выдан.",
        );
        return Ok(());
    }
    if unknown_seen {
        answer(
            store,
            api,
            chat_id,
            user_id,
            template,
            callback_id,
            "Результат неизвестен. Сверьте файл с чатом.",
        );
        return Ok(());
    }
    // Повторная проверка перед файлом: права, чат и актуальное дело.
    if !interactive_authorized(store, chat_id, user_id, template)? {
        answer(
            store,
            api,
            chat_id,
            user_id,
            template,
            callback_id,
            "Файл недоступен.",
        );
        return Ok(());
    }
    let tx = store.case_session()?;
    let Some(case) = case_by_key(&tx, &parts[0..3].join("."))? else {
        tx.finish()?;
        answer(
            store,
            api,
            chat_id,
            user_id,
            template,
            callback_id,
            "Файл недоступен.",
        );
        return Ok(());
    };
    let id = case.profile.identity(parts[3]);
    let (history, _) = tx.hearing(&id)?;
    let Some(_) = history.hearing().calendar_slot(now) else {
        tx.finish()?;
        answer(
            store,
            api,
            chat_id,
            user_id,
            template,
            callback_id,
            "Файл недоступен.",
        );
        return Ok(());
    };
    let file = history.hearing().calendar(now).unwrap_or_default();
    tx.finish()?;
    match api.send_document(chat_id, &file) {
        Outcome::Accepted => {
            let tx = store.case_session()?;
            tx.mark_action(&key, &now.to_rfc3339())?;
            tx.finish()?;
            answer(
                store,
                api,
                chat_id,
                user_id,
                template,
                callback_id,
                "Файл отправлен.",
            );
        }
        Outcome::Rejected => {
            answer(
                store,
                api,
                chat_id,
                user_id,
                template,
                callback_id,
                "Файл не отправлен. Повторите позже.",
            );
        }
        Outcome::Unknown => {
            let tx = store.case_session()?;
            tx.mark_action(&format!("{key}:unknown"), &now.to_rfc3339())?;
            tx.finish()?;
            answer(
                store,
                api,
                chat_id,
                user_id,
                template,
                callback_id,
                "Результат неизвестен. Сверьте файл с чатом.",
            );
        }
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
                log_clone
                    .lock()
                    .unwrap()
                    .push(format!(
                        "{} {}",
                        first.split_whitespace().nth(1).unwrap_or(""),
                        String::from_utf8_lossy(&body)
                    ));
                let _ = stream.write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 24\r\nConnection: close\r\n\r\n{\"ok\":true,\"result\":{}}",
                );
            }
        });
        (format!("http://{addr}"), log)
    }

    fn seeded() -> (tempfile::TempDir, Store, super::super::Request) {
        let tmp = tempfile::tempdir().unwrap();
        let mut db = Store::open(&tmp.path().join("bot.sqlite")).unwrap();
        let req: super::super::Request =
            serde_json::from_str(include_str!("../../../../examples/case.json")).unwrap();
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
        BotApi::from_value(&serde_json::json!({"base_url": base, "token": "demo-token"}))
            .unwrap()
            .unwrap()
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
        process(&mut db, &api, &update(1, "msg", "/case Д-011/2030"), &req.chat, now, None)
            .unwrap();
        process(&mut db, &api, &update(1, "msg", "/case Д-011/2030"), &req.chat, now, None)
            .unwrap();
        let log = log.lock().unwrap();
        assert_eq!(log.iter().filter(|r| r.contains("/sendMessage")).count(), 1);
        assert!(
            log.iter().any(|r| {
                r.contains("Д-011/2030") && r.contains("lf:side:") && r.contains("lf:cal:")
            }),
            "нет сводки с кнопками"
        );
    }

    #[test]
    fn unbound_user_group_and_legacy_callbacks_send_nothing() {
        let (base, log) = mock();
        let (_, mut db, req) = seeded();
        let api = api(&base);
        let now: DateTime<Utc> = "2030-01-15T06:00:00Z".parse().unwrap();
        process(&mut db, &api, &update(2, "other", "/case Д-011/2030"), &req.chat, now, None)
            .unwrap();
        process(&mut db, &api, &update(3, "group", "/case Д-011/2030"), &req.chat, now, None)
            .unwrap();
        process(&mut db, &api, &update(4, "legacy", "calendar"), &req.chat, now, None)
            .unwrap();
        assert!(log.lock().unwrap().is_empty());
    }

    #[test]
    fn calendar_button_sends_one_file_and_revoke_blocks_it() {
        let (base, log) = mock();
        let (_, mut db, req) = seeded();
        let api = api(&base);
        let now: DateTime<Utc> = "2030-01-15T06:00:00Z".parse().unwrap();
        let data = "lf:cal:romashka11.first.demo.session";
        process(&mut db, &api, &update(5, "cal", data), &req.chat, now, None).unwrap();
        process(&mut db, &api, &update(6, "cal", data), &req.chat, now, None).unwrap();
        let guard = log.lock().unwrap();
        assert_eq!(guard.iter().filter(|r| r.contains("/sendDocument")).count(), 1);
        assert!(
            guard.iter().any(|r| r.contains("DTSTART:20300128T080000Z")),
            "нет файла на 28 января"
        );
        drop(guard);
        let tx = db.case_session().unwrap();
        tx.revoke_chat(42, &now.to_rfc3339()).unwrap();
        tx.finish().unwrap();
        process(&mut db, &api, &update(7, "cal", data), &req.chat, now, None).unwrap();
        assert_eq!(log.lock().unwrap().iter().filter(|r| r.contains("/sendDocument")).count(), 1);
    }

    #[test]
    fn unsubscribe_keeps_monitoring_view_and_calendar() {
        let (base, log) = mock();
        let (_, mut db, req) = seeded();
        let api = api(&base);
        let now: DateTime<Utc> = "2030-01-15T06:00:00Z".parse().unwrap();
        process(&mut db, &api, &update(8, "msg", "/unsubscribe"), &req.chat, now, None).unwrap();
        assert!(
            log.lock().unwrap().iter().any(|r| r.contains("Уведомления отключены")),
            "нет подтверждения отписки"
        );
        let tx = db.case_session().unwrap();
        let case = Case::read(&tx, &format!("{CARD}romashka11.first.demo")).unwrap().unwrap();
        assert_eq!(case.mode, Some(Mode::Monitor));
        tx.finish().unwrap();
        process(
            &mut db,
            &api,
            &update(9, "msg", "/case Д-011/2030"),
            &req.chat,
            now,
            None,
        )
        .unwrap();
        assert!(
            log.lock().unwrap().iter().filter(|r| r.contains("Д-011/2030")).count() >= 1,
            "просмотр после отписки недоступен"
        );
        process(
            &mut db,
            &api,
            &update(10, "cal", "lf:cal:romashka11.first.demo.session"),
            &req.chat,
            now,
            None,
        )
        .unwrap();
        assert_eq!(log.lock().unwrap().iter().filter(|r| r.contains("/sendDocument")).count(), 1);
        process(&mut db, &api, &update(11, "msg", "/subscribe"), &req.chat, now, None).unwrap();
        let tx = db.case_session().unwrap();
        let policy: Chat = serde_json::from_str(tx.demo_access().unwrap().unwrap()).unwrap();
        assert!(policy.subscribed);
        tx.finish().unwrap();
    }

    #[test]
    fn revoke_between_summary_and_calendar_blocks_file() {
        let (base, log) = mock();
        let (tmp, mut db, req) = seeded();
        let api = api(&base);
        let now: DateTime<Utc> = "2030-01-15T06:00:00Z".parse().unwrap();
        process(
            &mut db,
            &api,
            &update(12, "msg", "/case Д-011/2030"),
            &req.chat,
            now,
            None,
        )
        .unwrap();
        process(&mut db, &api, &update(13, "msg", "/revoke"), &req.chat, now, None).unwrap();
        process(
            &mut db,
            &api,
            &update(14, "cal", "lf:cal:romashka11.first.demo.session"),
            &req.chat,
            now,
            None,
        )
        .unwrap();
        assert_eq!(log.lock().unwrap().iter().filter(|r| r.contains("/sendDocument")).count(), 0);
        // Перезапуск: привязка остаётся отозванной.
        drop(db);
        let mut reopened = Store::open(&tmp.path().join("bot.sqlite")).unwrap();
        let tx = reopened.case_session().unwrap();
        assert!(tx.binding(42).unwrap().is_some_and(|b| b.revoked));
        tx.finish().unwrap();
    }

    #[test]
    fn failed_update_can_be_retried() {
        let (base, log) = mock();
        let (_, mut db, req) = seeded();
        let api = api(&base);
        let now: DateTime<Utc> = "2030-01-15T06:00:00Z".parse().unwrap();
        assert!(
            process(&mut db, &api, &update(20, "cal", "lf:bad"), &req.chat, now, None).is_err()
        );
        process(
            &mut db,
            &api,
            &update(20, "cal", "lf:cal:romashka11.first.demo.session"),
            &req.chat,
            now,
            None,
        )
        .unwrap();
        assert_eq!(log.lock().unwrap().iter().filter(|r| r.contains("/sendDocument")).count(), 1);
    }

    #[test]
    fn case_opens_new_case_from_card() {
        let (base, log) = mock();
        let tmp = tempfile::tempdir().unwrap();
        let mut db = Store::open(&tmp.path().join("new.sqlite")).unwrap();
        let input: serde_json::Value =
            serde_json::from_str(include_str!("../../../../examples/case.json")).unwrap();
        let cards = input["cards"].as_array().unwrap().clone();
        let tx = db.case_session().unwrap();
        tx.bind_chat(42, 42, "2030-01-15T06:00:00Z").unwrap();
        tx.finish().unwrap();
        let api = api(&base);
        let now: DateTime<Utc> = "2030-01-15T06:00:00Z".parse().unwrap();
        let template = Chat {
            recipient: "owner".into(),
            chat_id: Some(42),
            user_id: Some(42),
            confirmed_private_chat: true,
            access: true,
            subscribed: true,
            channel_allowed: true,
        };
        // Политика владельца должна существовать для интерактивных прав.
        let tx = db.case_session().unwrap();
        tx.set_demo_access(&serde_json::to_string(&template).unwrap()).unwrap();
        tx.finish().unwrap();
        process(
            &mut db,
            &api,
            &update(21, "msg", "/case Д-011/2030"),
            &template,
            now,
            Some(&cards),
        )
        .unwrap();
        let tx = db.case_session().unwrap();
        assert!(Case::read(&tx, &format!("{CARD}romashka11.first.demo")).unwrap().is_some());
        tx.finish().unwrap();
        assert!(
            log.lock().unwrap().iter().any(|r| r.contains("lf:side:") && r.contains("lf:mode:")),
            "нет кнопок нового дела"
        );
    }

    #[test]
    fn ambiguous_number_asks_for_choice_instead_of_first() {
        let (base, log) = mock();
        let (_, mut db, req) = seeded();
        let api = api(&base);
        let now: DateTime<Utc> = "2030-01-15T06:00:00Z".parse().unwrap();
        let tx = db.case_session().unwrap();
        let mut second = Case::read(&tx, &format!("{CARD}romashka11.first.demo")).unwrap().unwrap();
        second.profile.proceeding_id = "second".into();
        second.put(&tx).unwrap();
        tx.finish().unwrap();
        process(
            &mut db,
            &api,
            &update(22, "msg", "/case Д-011/2030"),
            &req.chat,
            now,
            None,
        )
        .unwrap();
        let guard = log.lock().unwrap();
        assert_eq!(guard.iter().filter(|r| r.contains("/sendMessage")).count(), 1);
        assert!(
            guard.iter().any(|r| r.contains("Выберите производство") && r.contains("lf:open:romashka11.second.demo")),
            "нет уточнения"
        );
        drop(guard);
        process(
            &mut db,
            &api,
            &update(23, "cal", "lf:open:romashka11.second.demo"),
            &req.chat,
            now,
            None,
        )
        .unwrap();
        assert_eq!(log.lock().unwrap().iter().filter(|r| r.contains("/sendMessage")).count(), 2);
    }
}

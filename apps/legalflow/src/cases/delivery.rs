//! В транзакции приёма остаются только задания. Сводку и отдельные
//! уведомления собираем по свежей карточке, в том числе после перезапуска.
use super::{Action, Case, Receipt, Request, Result, orders};
use crate::notifications::outstanding_file;
use crate::notifications::{Chat, Context, Part, Sender, attempt_view, authorized, owner, result};
use crate::telegram::Telegram;
use chrono::{DateTime, Utc};
use legalflow_hearings::Identity;
use legalflow_storage::{CaseSession, Outcome, Store};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Serialize, Deserialize)]
pub(super) enum Alert {
    Pause(String),
    Elapsed(String),
}

/// Сверяем оставшиеся назначения, в том числе отложенные. Это не проверка
/// прав и не прогноз отправки. Время открытия копии на результат не влияет.
pub(super) fn outstanding(tx: &CaseSession<'_>, copy_retry: bool) -> Result<Value> {
    let mut text = tx.pending_messages()? || copy_retry;
    let mut hearing_files = 0_usize;
    let mut order_files = 0;
    for link in tx.keys()? {
        let case = Case::read(tx, &link)?.ok_or("Не удалось прочитать дело")?;
        let (assigned, files) = orders::outstanding(tx, &case)?;
        // Между приёмом письма с UID и окончанием чтения PDF текст ещё
        // хранится в карточке. Позже он может войти в сообщение о заседании.
        text |= assigned || !case.mail_updates.is_empty();
        order_files += files;
    }
    // Один обход, включая учебные заседания без карточки дела.
    for id in tx.identities("")? {
        let (history, attempts) = tx.hearing(&id)?;
        if let Some(last) = attempts.last()
            && outstanding_file(tx, &history, last, None)?.is_some()
        {
            hearing_files += 1;
        }
    }
    Ok(json!({
        "есть_задания_на_текст":text,
        "файлы_заседаний":hearing_files,
        "файлы_поручений":order_files
    }))
}

pub(super) fn service_history(store: &mut Store) -> Result<Value> {
    let tx = store.case_session()?;
    let history: Vec<_> = tx
        .dispatches("")?
        .into_iter()
        .map(|d| {
            json!({
                "at":d.at, "text":d.body, "result":result(d.outcome),
                "check":(d.outcome == Outcome::Unknown).then_some("Сверьте сообщение с чатом."),
            })
        })
        .collect();
    Ok(json!(history))
}

impl Case {
    pub(super) fn context(&self, hearing: Identity, as_of: DateTime<Utc>, chat: &Chat) -> Context {
        Context {
            hearing,
            as_of,
            parties: self.parties(),
            title: format!("{} · {}", self.profile.title, self.profile.stage),
            link: Some(self.profile.court_link()),
            chat: chat.clone(),
        }
    }

    pub(super) fn delivery_log(&self, tx: &CaseSession<'_>, view: &mut Value) -> Result<()> {
        let mut confirmed = json!(self.confirmed);
        let mut history = Vec::new();
        for d in tx.dispatches(&self.profile.link())? {
            if d.outcome == Outcome::Accepted {
                confirmed.as_array_mut().unwrap().push(json!({
                    "at":d.at, "text":d.body, "attachments":d.attachments,
                }));
            }
            history.push(json!({
                "dispatch":d.id, "at":d.at, "text":d.body, "result":result(d.outcome),
                "check":(d.outcome == Outcome::Unknown).then_some("Сверьте сообщение с чатом."),
            }));
        }
        let mut attempts = Vec::new();
        for id in self.hearings(tx)? {
            for attempt in tx.hearing(&id)?.1 {
                let mut entry = attempt_view(tx, &attempt)?;
                entry["hearing"] = json!(id.hearing_id);
                attempts.push(entry);
            }
        }
        view["confirmed"] = confirmed;
        view["delivery"] = json!(history);
        view["attempts"] = json!(attempts);
        let mut calls = Vec::new();
        for call in tx.order_calls(&self.profile.link())? {
            calls.push(json!({
                "ticket":call.ticket, "dispatch":call.dispatch, "at":call.at,
                "result":result(call.outcome),
                "check":(call.outcome == Outcome::Unknown)
                    .then_some("Сверьте файл срока с чатом и записью в календаре."),
            }));
        }
        view["order_files"] = json!(calls);
        Ok(())
    }
}

impl Request {
    fn transmit(&self, demo: &mut Telegram, link: &str, part: Part<'_>) -> Option<Outcome> {
        match &self.network {
            Some(channel) => Some(channel.send(self, link, part).unwrap_or(Outcome::Rejected)),
            None => demo.send(self.reply, part),
        }
    }

    pub(super) fn can_view(&self, store: &mut Store) -> bool {
        store
            .case_session()
            .and_then(|tx| owner(&tx, &self.chat))
            .is_ok_and(|grant| grant.is_some())
    }

    // Перерыв КАД касается владельца даже при отключённых новостях дела.
    pub(super) fn alerts(&self, store: &mut Store) -> Result<Vec<Receipt>> {
        let tx = store.case_session()?;
        if owner(&tx, &self.chat)?.is_none() {
            return Ok(Vec::new());
        }
        if let Some(start) = tx.paused_since()?
            && !tx.take_alerts()?.is_empty()
        {
            tx.queue_notice("", Some(&serde_json::to_string(&Alert::Pause(start))?))?;
        }
        let jobs = tx.notices("")?;
        tx.finish()?;
        let mut received = Vec::new();
        for job in jobs {
            let tx = store.case_session()?;
            if owner(&tx, &self.chat)?.is_none() {
                break;
            }
            let Some(notice) = tx.notices("")?.into_iter().find(|n| n.id == job.id) else {
                continue;
            };
            let data = notice.body.ok_or("Нет текста предупреждения")?;
            let elapsed = "Срок ожидания КАД истёк. Запросите «Проверки» для сверки пропусков.";
            let body = match serde_json::from_str(&data)? {
                Alert::Pause(start) if tx.paused_since()?.as_ref() == Some(&start) => {
                    self.pause_notice(&tx)?
                }
                // В том числе при отказе Telegram до обновления с версии 22.
                // Сверяем завершённый перерыв по идентификатору самой попытки.
                Alert::Pause(start) => {
                    if !super::recovery::Recovery::expired(&tx, &start)? {
                        tx.dismiss(job.id)?;
                        tx.finish()?;
                        continue;
                    }
                    elapsed.into()
                }
                // В старом тексте могут быть числа по уже отозванным делам.
                Alert::Elapsed(_) if self.chat.network => elapsed.into(),
                Alert::Elapsed(text) => text,
            };
            let dispatch = tx.begin_text(
                "",
                Some(job.id),
                &self.chat.recipient,
                &self.as_of.to_rfc3339(),
                &body,
            )?;
            tx.finish()?;
            let mut telegram = Telegram::default();
            let mut sender = Sender {
                chat: &self.chat,
                now: self.as_of,
                delayed: self.delayed.as_ref(),
                send: &mut |part| self.transmit(&mut telegram, "", part),
            };
            sender.text(store, dispatch, &body, false)?;
            if telegram.received() {
                received.push(self.receipt(telegram.text, telegram.files));
            }
        }
        Ok(received)
    }

    // Вызывается после фиксации приёма. Не отправляем из разового
    // просмотра, фонового загрузчика или запроса с устаревшим временем.
    pub(super) fn dispatch(
        &self,
        store: &mut Store,
        view: &mut Value,
        received: &mut Vec<Receipt>,
    ) -> Result<()> {
        let Some(link) = view["link"].as_str().map(str::to_owned) else {
            return Ok(());
        };
        if self.intake_only
            || self.background
            || self.action == Action::Stop
            || !self.chat.permitted()
        {
            return Ok(());
        }
        let tx = store.case_session()?;
        let Some(case) = Case::read(&tx, &link)? else {
            return Ok(());
        };
        if !authorized(&tx, &self.chat)? {
            if owner(&tx, &self.chat)?.is_none() {
                *view = super::denied();
            }
            return Ok(());
        }
        let files = matches!(
            self.action,
            Action::Inbox | Action::MailFiles | Action::Documents
        );
        let now = case.as_of(self.as_of);
        if case.mode.is_none() || files && now > self.as_of || view["superseded"] == true {
            return Ok(());
        }
        let notices = tx.notices(&link)?;
        tx.retry_orders(&link)?;
        let mut ids = Vec::new();
        for id in case.hearings(&tx)? {
            // Обновление другого источника не сдвигает время чтения PDF
            // или ручной правки для запроса, пришедшего раньше них.
            if now > self.as_of {
                let (history, _) = tx.hearing(&id)?;
                if case.delay(&history, self.as_of).is_some() {
                    continue;
                }
            }
            ids.push(id);
        }
        tx.finish()?;

        // При восстановлении отдаём только недостающие файлы принятого сообщения.
        self.order_delivery(store, &link, now, received, true)?;
        let mut summary = false;
        for notice in notices {
            let mut telegram = Telegram::default();
            let mut sender = Sender {
                chat: &self.chat,
                now,
                delayed: self.delayed.as_ref(),
                send: &mut |part| self.transmit(&mut telegram, &link, part),
            };
            summary |= notice.body.is_none();
            self.notice(store, &mut sender, &link, notice.id)?;
            if telegram.received() {
                received.push(self.receipt(telegram.text, telegram.files));
            }
        }
        if !summary {
            for id in ids {
                let mut telegram = Telegram::default();
                let mut sender = Sender {
                    chat: &self.chat,
                    now,
                    delayed: self.delayed.as_ref(),
                    send: &mut |part| self.transmit(&mut telegram, &link, part),
                };
                let context = case.context(id, now, &self.chat);
                sender.deliver(store, &context, files)?;
                if telegram.received() {
                    received.push(self.receipt(telegram.text, telegram.files));
                }
            }
        }
        self.order_delivery(store, &link, now, received, false)?;
        let tx = store.case_session()?;
        if let Some(current) = Case::read(&tx, &link)? {
            current.delivery_log(&tx, view)?;
            current.add_plan(&tx, self.as_of, view)?;
        }
        Ok(())
    }

    fn order_delivery(
        &self,
        store: &mut Store,
        link: &str,
        now: DateTime<Utc>,
        received: &mut Vec<Receipt>,
        restore: bool,
    ) -> Result<()> {
        let mut telegram = Telegram::default();
        let mut sender = Sender {
            chat: &self.chat,
            now,
            delayed: self.delayed.as_ref(),
            send: &mut |part| self.transmit(&mut telegram, link, part),
        };
        if restore {
            orders::files(store, &mut sender, link, None)?;
        } else {
            orders::remaining(store, &mut sender, link)?;
        }
        if telegram.received() {
            received.push(self.receipt(telegram.text, telegram.files));
        }
        Ok(())
    }

    pub(super) fn notice(
        &self,
        store: &mut Store,
        sender: &mut Sender<'_>,
        link: &str,
        job: i64,
    ) -> Result<()> {
        let tx = store.case_session()?;
        let Some(notice) = tx.notices(link)?.into_iter().find(|n| n.id == job) else {
            return Ok(());
        };
        let Some(case) = Case::read(&tx, link)? else {
            return Ok(());
        };
        if !authorized(&tx, sender.chat)?
            || case.kad.success().max(case.mail.success()) > Some(sender.now)
        {
            return Ok(());
        }
        let (mut body, members, scope) = match notice.body {
            Some(text) => (
                text,
                Vec::new(),
                orders::Scope::Event(notice.event.as_deref()),
            ),
            None => {
                let summary = case.summary(&tx, sender.now)?;
                (
                    summary.body,
                    summary.members,
                    orders::Scope::Summary(summary.shown),
                )
            }
        };
        let pending = orders::Pending::append(&tx, link, sender.now, &mut body, scope)?;
        let dispatch = tx.begin_text(
            link,
            Some(job),
            &sender.chat.recipient,
            &sender.now.to_rfc3339(),
            &body,
        )?;
        for (id, label) in &members {
            tx.include(dispatch, id, "Первая сводка", label.as_deref())?;
        }
        pending.include(&tx, link, dispatch)?;
        tx.finish()?;
        let files = pending.files || members.iter().any(|(_, label)| label.is_some());
        sender.text(store, dispatch, &body, files)?;
        for (id, label) in members {
            if label.is_some() && !sender.file(store, &id, Some(dispatch))? {
                return Ok(());
            }
        }
        orders::files(store, sender, link, Some(dispatch))
    }
}

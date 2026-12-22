//! В транзакции приёма остаются только задания. Сводку и отдельные
//! уведомления собираем по свежей карточке, в том числе после перезапуска.
use super::{Action, Case, Receipt, Request, Result};
use crate::notifications::{Chat, Context, Sender, attempt_view, authorized, owner, result};
use crate::telegram::Telegram;
use chrono::{DateTime, Utc};
use legalflow_hearings::Identity;
use legalflow_storage::{CaseSession, Outcome, Store};
use serde_json::{Value, json};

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
        Ok(())
    }
}

impl Request {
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
        for message in tx.take_alerts()? {
            tx.queue_notice("", Some(&message))?;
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
            let body = notice.body.ok_or("Нет текста предупреждения")?;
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
                send: &mut |part| telegram.send(self.reply, part),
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
        if self.background || self.action == Action::Stop || !self.chat.permitted() {
            return Ok(());
        }
        let tx = store.case_session()?;
        let Some(case) = Case::read(&tx, &link)? else {
            return Ok(());
        };
        if !authorized(&tx, &self.chat)? {
            *view = json!({"warning":"Нет разрешения на отправку."});
            return Ok(());
        }
        if case.mode.is_none()
            || case.kad.success().max(case.mail.success()) > Some(self.as_of)
            || view["superseded"] == true
        {
            return Ok(());
        }
        let notices = tx.notices(&link)?;
        let ids = case.hearings(&tx)?;
        tx.finish()?;

        let mut summary = false;
        for notice in notices {
            let mut telegram = Telegram::default();
            let mut sender = Sender {
                chat: &self.chat,
                now: self.as_of,
                send: &mut |part| telegram.send(self.reply, part),
            };
            summary |= notice.body.is_none();
            self.notice(store, &mut sender, &link, notice.id)?;
            if telegram.received() {
                received.push(self.receipt(telegram.text, telegram.files));
            }
        }
        if !summary {
            let files = matches!(
                self.action,
                Action::Inbox | Action::MailFiles | Action::Documents
            );
            for id in ids {
                let mut telegram = Telegram::default();
                let mut sender = Sender {
                    chat: &self.chat,
                    now: self.as_of,
                    send: &mut |part| telegram.send(self.reply, part),
                };
                let context = case.context(id, self.as_of, &self.chat);
                sender.deliver(store, &context, files)?;
                if telegram.received() {
                    received.push(self.receipt(telegram.text, telegram.files));
                }
            }
        }
        let tx = store.case_session()?;
        if let Some(current) = Case::read(&tx, &link)? {
            current.delivery_log(&tx, view)?;
            current.add_plan(&tx, self.as_of, view)?;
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
        let (body, members) = match notice.body {
            Some(text) => (text, Vec::new()),
            None => {
                let summary = case.summary(&tx, sender.now)?;
                (summary.body, summary.members)
            }
        };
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
        tx.finish()?;
        let files = members.iter().any(|(_, label)| label.is_some());
        sender.text(store, dispatch, &body, files)?;
        for (id, label) in members {
            if label.is_some() {
                sender.file(store, &id, Some(dispatch))?;
            }
        }
        Ok(())
    }
}

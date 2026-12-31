//! Один порядок отправки. Под блокировкой выбираем актуальное содержание
//! и фиксируем попытку. Канал не получает транзакцию или доступ к базе.
use super::{Chat, Context, Correction, Result, invitations, message, pending_details};
use crate::cases::{calendar::Target, orders, output};
use chrono::{DateTime, Utc};
use legalflow_hearings::{Identity, Slot};
use legalflow_matching::{Entry, History};
use legalflow_storage::{Attempt, CaseSession, Outcome, Store};
use serde_json::{Value, json};

pub enum Part<'a> {
    Text(&'a str, bool, i64),
    File(&'a str),
}

pub struct Sender<'a> {
    pub chat: &'a Chat,
    pub now: DateTime<Utc>,
    pub delayed: Option<&'a std::cell::RefCell<Vec<i64>>>,
    pub send: &'a mut dyn FnMut(Part<'_>) -> Option<Outcome>,
}

// Запрос может ограничить доступ, но не предоставить его. В учебном
// пилоте одна привязка владельца на базу. Нет достоверной записи - нет отправки.
pub fn authorized(tx: &CaseSession<'_>, chat: &Chat) -> Result<bool> {
    Ok(chat.permitted() && owner(tx, chat)?.is_some_and(|current| current.permitted()))
}

// При потере связи с источником прав во время приёма акта сохраняем
// задание. Отправить его можно только после положительной проверки.
pub fn queue_updates(tx: &CaseSession<'_>, chat: &Chat) -> Result<bool> {
    // Явный отзыв доступа прекращает подписку даже при старом флаге.
    let Some(current) = policy(tx)? else {
        return Ok(chat.permitted());
    };
    let subscribed = current.recipient == chat.recipient && current.access && current.subscribed;
    Ok(chat.permitted() && subscribed)
}

fn policy(tx: &CaseSession<'_>) -> Result<Option<Chat>> {
    let record = tx.demo_access()?;
    Ok(record.and_then(|data| serde_json::from_str(&data).ok()))
}

impl Chat {
    // Недоступность записи не отменяет уже установленное наблюдение.
    // Для вывода, ручного восстановления и отправки по-прежнему нужен owner.
    pub fn can_collect(&self, tx: &CaseSession<'_>) -> Result<bool> {
        Ok(self.owner_channel() && (policy(tx)?.is_none() || owner(tx, self)?.is_some()))
    }
}

pub fn owner(tx: &CaseSession<'_>, chat: &Chat) -> Result<Option<Chat>> {
    if tx.telegram()?.is_some() != chat.network {
        return Ok(None);
    }
    Ok(policy(tx)?.filter(|current| {
        chat.owner_channel() && current.owner_channel() && current.recipient == chat.recipient
    }))
}

pub enum Selection {
    Wait,
    Retire,
    Send(String),
}

// Сведения из почтового вложения заменяют общую новость только тогда,
// когда уже выбрано более точное сообщение.
pub fn select(
    tx: &CaseSession<'_>,
    history: &History,
    attempts: &[Attempt],
    job: i64,
    now: DateTime<Utc>,
    files_only: bool,
) -> Result<Selection> {
    let hearing = history.hearing();
    if output::delayed(tx, history, now)? {
        return Ok(Selection::Wait);
    }
    let entry = tx.entry(hearing.identity(), job)?;
    if files_only
        && (matches!(entry, Entry::Edit(_)) || history.records().any(|(r, _)| r.received_at > now))
    {
        return Ok(Selection::Wait);
    }
    // Для уже переданного акта меняется выбор юриста. Если сообщение о
    // переносе ещё не было принято, сохраняем обе даты судебного переноса.
    let mut correction = None;
    if let Entry::Edit(edit) = entry {
        let mut announced = false;
        if let Some(sent) = attempts
            .iter()
            .rev()
            .find(|a| a.outcome == Outcome::Accepted)
        {
            let old = tx.history_at(hearing.identity(), sent.job)?;
            announced = old.hearing().current_order() == hearing.current_order();
        }
        let prior = tx.history_at(hearing.identity(), job - 1)?;
        correction = Some(Correction {
            action: edit.action,
            before: prior.hearing().status(),
            announced,
        });
    }
    Ok(
        match pending_details(hearing, attempts, job, now, correction) {
            Some(title) => Selection::Send(title),
            None => Selection::Retire,
        },
    )
}

/// Для сверки берём время сохранённого сообщения. Для выдачи обязательно
/// проверяем текущее время и готовность сведений по делу.
pub fn outstanding_file(
    tx: &CaseSession<'_>,
    history: &History,
    attempt: &Attempt,
    send_at: Option<DateTime<Utc>>,
) -> Result<Option<Slot>> {
    let hearing = history.hearing();
    let id = hearing.identity();
    if attempt.outcome != Outcome::Accepted
        || !matches!(attempt.file, None | Some(Outcome::Rejected))
        || attempt.planned.is_none()
        || tx.skipped(attempt.id)?
        || !tx.pending(id)?.is_empty()
    {
        return Ok(None);
    }
    let now = match send_at {
        Some(at) if output::delayed(tx, history, at)? => return Ok(None),
        Some(at) => at,
        None => attempt.at.parse()?,
    };
    let Some(slot) = hearing.calendar_slot(now) else {
        return Ok(None);
    };
    let original = tx.history_at(id, attempt.job)?;
    let changed = invitations::changed(hearing, original.hearing(), slot.start, now);
    Ok((!changed).then_some(slot))
}

impl Sender<'_> {
    pub fn text(
        &mut self,
        store: &mut Store,
        dispatch: i64,
        body: &str,
        attachments: bool,
    ) -> Result<()> {
        if let Some(reply) = (self.send)(Part::Text(body, attachments, dispatch)) {
            // Учебный канал вернёт подтверждение после следующего приёма актов.
            if let Some(queue) = self.delayed
                && reply == Outcome::Accepted
            {
                queue.borrow_mut().push(dispatch);
                return Ok(());
            }
            store.case_session()?.text_reply(dispatch, reply)?;
        }
        Ok(())
    }

    pub fn deliver(
        &mut self,
        store: &mut Store,
        context: &Context,
        files_only: bool,
    ) -> Result<()> {
        let id = &context.hearing;
        let tx = store.case_session()?;
        let link = output::link(id);
        if !authorized(&tx, self.chat)? || tx.notices(&link)?.iter().any(|n| n.body.is_none()) {
            return Ok(());
        }
        let Some(&job) = tx.pending(id)?.last() else {
            tx.finish()?;
            self.file(store, id, None)?;
            return Ok(());
        };
        let (history, attempts) = tx.hearing(id)?;
        let title = match select(&tx, &history, &attempts, job, self.now, files_only)? {
            Selection::Wait => return Ok(()),
            Selection::Retire => {
                tx.retire(id)?;
                return tx.finish();
            }
            Selection::Send(title) => title,
        };
        let hearing = history.hearing();
        let date = invitations::label(hearing, &attempts, self.now, |job| tx.history_at(id, job))?;
        let current = output::context(&tx, context)?;
        let mut body = message(current.as_ref().unwrap_or(context), hearing, &title);
        let pending = orders::Pending::append(
            &tx,
            &link,
            self.now,
            &mut body,
            orders::Scope::Hearing(&history),
        )?;
        let dispatch = tx.begin_text(
            &link,
            None,
            &self.chat.recipient,
            &self.now.to_rfc3339(),
            &body,
        )?;
        tx.include(dispatch, id, &title, date.as_deref())?;
        pending.include(&tx, &link, dispatch)?;
        tx.finish()?;
        self.text(store, dispatch, &body, date.is_some() || pending.files)?;
        if date.is_some() && !self.file(store, id, Some(dispatch))? {
            return Ok(());
        }
        orders::files(store, self, &link, Some(dispatch))
    }

    pub fn waiting_file(
        &self,
        tx: &CaseSession<'_>,
        history: &History,
        attempts: &[Attempt],
    ) -> Result<Option<Slot>> {
        let Some(attempt) = attempts.last() else {
            return Ok(None);
        };
        let id = history.hearing().identity();
        if self.chat.deferred_hearing.as_ref() == Some(&id.key())
            || attempt.recipient != self.chat.recipient
        {
            return Ok(None);
        }
        outstanding_file(tx, history, attempt, Some(self.now))
    }

    pub fn file(
        &mut self,
        store: &mut Store,
        id: &Identity,
        dispatch: Option<i64>,
    ) -> Result<bool> {
        let tx = store.case_session()?;
        if !authorized(&tx, self.chat)? {
            return Ok(true);
        }
        let (history, attempts) = tx.hearing(id)?;
        let Some(attempt) = attempts.last() else {
            return Ok(true);
        };
        if dispatch.is_some() && dispatch != attempt.dispatch {
            return Ok(true);
        }
        let Some(slot) = self.waiting_file(&tx, &history, &attempts)? else {
            return Ok(true);
        };
        let Some(event) = history.hearing().event(self.now) else {
            return Ok(true);
        };
        let Some(file) = Target::hearing(id, true).file(&tx, self.chat, event, self.now)? else {
            tx.finish()?;
            return Ok(true);
        };
        let mut selected = tx;
        if self.chat.runtime.is_some() {
            selected.finish()?;
            if file.blocked(store, self.chat)? {
                return Ok(true);
            }
            selected = store.case_session()?;
            let (latest, pending) = selected.hearing(id)?;
            if pending.last().is_none_or(|a| a.id != attempt.id)
                || self.waiting_file(&selected, &latest, &pending)?.is_none()
                || !file.current(&selected, self.chat)?
            {
                return Ok(true);
            }
        }
        let call = selected.begin_file(attempt.id, &self.now.to_rfc3339(), &slot.label())?;
        selected.finish()?;
        let Some(file) = file.checked(store, self.chat)? else {
            store.case_session()?.file_reply(call, Outcome::Rejected)?;
            return Ok(true);
        };
        if let Some(reply) = (self.send)(Part::File(&file)) {
            store.case_session()?.file_reply(call, reply)?;
            Ok(true)
        } else {
            Ok(false)
        }
    }
}

pub fn result(outcome: Outcome) -> &'static str {
    match outcome {
        Outcome::Accepted => "Принято",
        Outcome::Rejected => "Временный отказ",
        Outcome::Unknown => "Результат неизвестен",
    }
}

pub fn attempt_view(tx: &CaseSession<'_>, a: &Attempt) -> Result<Value> {
    let files: Vec<_> = tx
        .file_history(a.id)?
        .into_iter()
        .map(|(at, outcome)| json!({"at":at, "result":result(outcome)}))
        .collect();
    let check = if a.outcome == Outcome::Unknown {
        Some("Сверьте сообщение с чатом.")
    } else if a.file == Some(Outcome::Unknown) {
        Some("Сверьте файл с чатом и записью в календаре.")
    } else {
        None
    };
    Ok(json!({
        "job":a.job, "recipient":a.recipient, "at":a.at, "summary":a.summary,
        "dispatch":a.dispatch, "text":result(a.outcome), "file":a.file.map(result),
        "calendar":a.calendar_label, "planned":a.planned, "files":files, "check":check,
        "result":result(a.file.unwrap_or(a.outcome)),
    }))
}

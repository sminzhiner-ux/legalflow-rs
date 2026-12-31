//! Срок остаётся самостоятельным, даже когда его сообщаем вместе с заседанием.
use super::{Case, Result, documents::deadlines::Order};
use crate::notifications::{Part, Sender, authorized};
use chrono::{DateTime, Utc};
use legalflow_calendar::{Event, Start};
use legalflow_matching::{History, Link};
use legalflow_storage::{CaseSession, OrderDelivery, Outcome, Store};
use serde::{Deserialize, Serialize};

#[derive(Deserialize, Serialize)]
pub(super) struct Visibility {
    key: String,
    at: DateTime<Utc>,
    hidden: bool,
}

impl Order {
    pub(super) fn ticket(&self) -> String {
        let version = self
            .source
            .day
            .map_or_else(|| "check".to_string(), |day| day.to_string());
        format!("{}.{}", self.key, version)
    }

    pub(super) fn event(&self, case: &Case) -> Option<Event> {
        let profile = &case.profile;
        let s = &self.source;
        let key = self.proceeding.as_ref()?;
        if !self.active
            || *key != profile.key()
            || self.party.is_none()
            || self.path.is_none()
            || s.reason.is_some()
            || s.condition.is_some()
        {
            return None;
        }
        Some(Event {
            key: format!("{key}.order.{}", self.key),
            sequence: 0,
            start: Start::Day(s.day?),
            summary: format!("{} · {}", profile.number, s.action),
            location: None,
            description: format!(
                "{} · {}\n{} · стр. {}\n{}",
                profile.court, s.role, self.basis, s.page, s.quote
            ),
        })
    }
}

impl Case {
    pub(super) fn hidden(&self, key: &str) -> bool {
        self.visibility
            .iter()
            .rfind(|entry| entry.key == key)
            .is_some_and(|entry| entry.hidden)
    }

    pub(super) fn set_hidden(
        &mut self,
        tx: &CaseSession<'_>,
        order: &Order,
        at: DateTime<Utc>,
        hidden: bool,
    ) -> Result<()> {
        if order.personal() && order.hidden != hidden {
            self.visibility.push(Visibility {
                key: order.key.clone(),
                at,
                hidden,
            });
            if hidden {
                tx.skip_order(&self.profile.link(), &order.ticket())?;
            }
            self.put(tx)?;
        }
        Ok(())
    }

    pub(super) fn queue_orders(
        &self,
        tx: &CaseSession<'_>,
        now: DateTime<Utc>,
        notify: bool,
    ) -> Result<()> {
        if self.mode.is_some() {
            for order in self.orders(now) {
                if order.ours && order.active {
                    tx.queue_order(
                        &self.profile.link(),
                        &order.ticket(),
                        !notify || order.hidden,
                    )?;
                }
            }
        }
        Ok(())
    }
}

// Оставляем место для пояснения о непоказанных пунктах. В полном перечне
// сохраняются все цитаты, в очереди остаются не вошедшие в сообщение сроки.
pub(super) fn append_line(body: &mut String, label: &str) -> bool {
    if body.encode_utf16().count() + label.encode_utf16().count() > 4000 {
        return false;
    }
    if !body.ends_with('\n') {
        body.push('\n');
    }
    body.push_str(&format!("Срок · {label}\n"));
    true
}

pub(crate) enum Scope<'a> {
    Summary(usize),
    Event(Option<&'a str>),
    Hearing(&'a History),
    Remaining,
}

impl Scope<'_> {
    fn includes(&self, index: usize, event: &str) -> bool {
        match self {
            Self::Summary(shown) => index < *shown,
            Self::Event(act) => *act == Some(event),
            Self::Hearing(history) => history.records().any(|(record, link)| {
                matches!(link, Link::Confirmed { .. })
                    && record.act_id.as_deref() == Some(event)
                    && record.order == history.hearing().current_order()
            }),
            Self::Remaining => true,
        }
    }
}

#[derive(Default)]
pub(crate) struct Pending {
    tickets: Vec<String>,
    pub files: bool,
}

impl Pending {
    pub fn append(
        tx: &CaseSession<'_>,
        link: &str,
        now: DateTime<Utc>,
        body: &mut String,
        scope: Scope<'_>,
    ) -> Result<Self> {
        let mut current = Self::default();
        let Some(case) = Case::read(tx, link)? else {
            return Ok(current);
        };
        if case.mode.is_none() || case.as_of(now) != now {
            return Ok(current);
        }
        let orders = case.orders(now);
        let visible = orders.iter().filter(|o| o.visible());
        for (index, order) in visible.enumerate() {
            if !scope.includes(index, &order.event) {
                continue;
            }
            let ticket = order.ticket();
            if tx
                .order_delivery(link, &ticket)?
                .is_some_and(|d| d.dispatch.is_none() && !d.skipped)
            {
                let shown = matches!(scope, Scope::Summary(_));
                if !shown && !append_line(body, &order.in_plan(&orders)) {
                    continue;
                }
                current.files |= order.event(&case).is_some();
                current.tickets.push(ticket);
            }
        }
        Ok(current)
    }

    pub fn include(&self, tx: &CaseSession<'_>, link: &str, dispatch: i64) -> Result<()> {
        for ticket in &self.tickets {
            tx.include_order(dispatch, link, ticket)?;
        }
        Ok(())
    }
}

pub(super) fn remaining(store: &mut Store, sender: &mut Sender<'_>, link: &str) -> Result<()> {
    let tx = store.case_session()?;
    if !authorized(&tx, sender.chat)? || tx.notices(link)?.iter().any(|n| n.body.is_none()) {
        return Ok(());
    }
    let Some(case) = Case::read(&tx, link)? else {
        return Ok(());
    };
    let mut body = format!("Поручения суда\n{}", case.heading());
    let pending = Pending::append(&tx, link, sender.now, &mut body, Scope::Remaining)?;
    if pending.tickets.is_empty() {
        return Ok(());
    }
    let dispatch = tx.begin_text(
        link,
        None,
        &sender.chat.recipient,
        &sender.now.to_rfc3339(),
        &body,
    )?;
    pending.include(&tx, link, dispatch)?;
    tx.finish()?;
    sender.text(store, dispatch, &body, pending.files)?;
    files(store, sender, link, Some(dispatch))
}

fn outstanding_file(d: &OrderDelivery) -> bool {
    !d.skipped
        && d.text == Some(Outcome::Accepted)
        && matches!(d.file, None | Some(Outcome::Rejected))
}

pub(super) fn outstanding(tx: &CaseSession<'_>, case: &Case) -> Result<(bool, usize)> {
    let link = case.profile.link();
    let mut text = false;
    let mut files = 0;
    for order in case.recorded_orders().iter().filter(|o| o.visible()) {
        let Some(d) = tx.order_delivery(&link, &order.ticket())? else {
            continue;
        };
        // После отказа retry_orders освободит назначение только на следующем проходе.
        text |= !d.skipped && (d.dispatch.is_none() || d.text == Some(Outcome::Rejected));
        if outstanding_file(&d) && order.event(case).is_some() {
            files += 1;
        }
    }
    Ok((text, files))
}

pub(crate) fn files(
    store: &mut Store,
    sender: &mut Sender<'_>,
    link: &str,
    dispatch: Option<i64>,
) -> Result<()> {
    let tx = store.case_session()?;
    let Some(case) = Case::read(&tx, link)? else {
        return Ok(());
    };
    let mut tickets = Vec::new();
    for order in case.orders(sender.now) {
        let ticket = order.ticket();
        if order.visible()
            && sender.chat.deferred_order.as_ref() != Some(&ticket)
            && order.source.day.is_some()
            && let Some(d) = tx.order_delivery(link, &ticket)?
            && outstanding_file(&d)
            && (dispatch.is_none() || dispatch == d.dispatch)
        {
            tickets.push(ticket);
        }
    }
    tx.finish()?;
    for ticket in tickets {
        let tx = store.case_session()?;
        if !authorized(&tx, sender.chat)? {
            break;
        }
        let Some(case) = Case::read(&tx, link)? else {
            break;
        };
        if case.mode.is_none() || case.as_of(sender.now) != sender.now {
            break;
        }
        let Some(event) = case
            .orders(sender.now)
            .into_iter()
            .find(|o| o.visible() && o.ticket() == ticket)
            .and_then(|o| o.event(&case))
        else {
            continue;
        };
        let target = super::calendar::Target::order(link, &ticket, true);
        let Some(file) = target.file(&tx, sender.chat, event, sender.now)? else {
            tx.finish()?;
            continue;
        };
        let mut selected = tx;
        if sender.chat.runtime.is_some() {
            selected.finish()?;
            if file.blocked(store, sender.chat)? {
                continue;
            }
            selected = store.case_session()?;
            if !file.current(&selected, sender.chat)? {
                continue;
            }
        }
        let Some(call) = selected.begin_order_file(
            link,
            &ticket,
            &sender.chat.recipient,
            &sender.now.to_rfc3339(),
        )?
        else {
            continue;
        };
        selected.finish()?;
        let Some(file) = file.checked(store, sender.chat)? else {
            store
                .case_session()?
                .order_file_reply(call, Outcome::Rejected)?;
            continue;
        };
        let Some(reply) = (sender.send)(Part::File(&file)) else {
            break;
        };
        store.case_session()?.order_file_reply(call, reply)?;
    }
    Ok(())
}

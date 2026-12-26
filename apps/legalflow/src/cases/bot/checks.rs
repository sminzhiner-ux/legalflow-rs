//! Личный отчёт из сохранённых отметок. Запрос не запускает обход.
use super::{Case, Channel, Command, Mode, Request, Result, State, Task};
use crate::cases::{recovery::moscow, schedule::latest_round};
use chrono::{DateTime, Utc};
use legalflow_storage::{CaseSession, Outcome, Store};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::fmt::Write;
use std::sync::atomic::Ordering;

const PAGE: usize = 4;

pub(super) fn query(text: &str, date: i64) -> Option<Task> {
    let (case, request) = text.trim().strip_prefix("/lf40 ")?.trim().split_once(' ')?;
    (request.trim().to_lowercase() == "проверки").then(|| Task {
        link: case.into(),
        command: Command::Checks(0, date),
    })
}

// Даже при недоступности источника ссылку и неоднозначность номера
// определяем в той же базе, что и общий отчёт. Запрос в очередь не пишем.
pub(super) fn resolve(
    task: Option<Task>,
    tx: &CaseSession<'_>,
    channel: &Channel,
) -> Result<Option<Task>> {
    let Some(Task {
        link: query,
        command: Command::Checks(0, date),
    }) = &task
    else {
        return Ok(task);
    };
    if query.is_empty() || *date == 0 {
        return Ok(task);
    }
    let mut found = None;
    for link in tx.keys()? {
        if !channel.report_allowed(&link, *date) {
            continue;
        }
        let Some(case) = Case::read(tx, &link)? else {
            continue;
        };
        let p = case.profile;
        if case.mode.is_some()
            && link == p.link()
            && (*query == p.number || *query == p.court_link() || *query == link)
        {
            if found.is_some() {
                return Ok(None);
            }
            found = Some(Task {
                link,
                command: Command::Checks(0, *date),
            });
        }
    }
    Ok(found)
}

fn note(title: &str) -> String {
    let mut chars = title.chars().filter(|c| !c.is_control());
    let mut label: String = chars.by_ref().take(62).collect();
    if chars.next().is_some() {
        label.push('…');
    }
    label
}

// Не спутать разные производства с одинаковым длинным началом ключа.
fn proceeding(key: String) -> String {
    if key.len() <= 128 {
        return key;
    }
    let id = format!("{:x}", Sha256::digest(key.as_bytes()));
    format!("{} · {}", note(&key), &id[..12])
}

fn stamp(time: Option<DateTime<Utc>>) -> String {
    time.map_or_else(|| "нет отметки".into(), moscow)
}

fn range(start: Option<DateTime<Utc>>, end: DateTime<Utc>) -> String {
    if let Some(at) = start.filter(|at| *at <= end) {
        format!("с {} по {}", moscow(at), moscow(end))
    } else {
        format!("по {}, начало неизвестно", moscow(end))
    }
}

impl Case {
    fn checks(&self, now: DateTime<Utc>, gap: bool, mail_failed: bool) -> Result<String> {
        let mut text = format!(
            "\n\n{} · {}\n{}",
            note(&self.profile.number),
            note(&self.profile.stage),
            proceeding(self.profile.key())
        );
        if self.mode == Some(Mode::Monitor) {
            write!(
                text,
                "\nКАД · последняя успешная проверка - {}",
                stamp(self.kad.success())
            )?;
            if gap {
                write!(
                    text,
                    "\nКАД не проверен {}",
                    range(self.kad.gap_start(), self.kad.gap_end(now))
                )?;
            }
        } else {
            text.push_str("\nТолько почта");
        }
        write!(
            text,
            "\nПочта · последняя успешная проверка - {}",
            stamp(self.mail.success())
        )?;
        if mail_failed || self.mail.warning().is_some() || self.mail.success().is_none() {
            write!(
                text,
                "\nПочта не проверена {}",
                range(self.mail.gap_start(), self.mail.gap_end(now))
            )?;
        }
        if !self.archive.bound() {
            text.push_str("\nПапка дела не назначена.");
        }
        let count = self.archive.unverified();
        if count > 0 {
            write!(
                text,
                "\nПроверьте получение и чтение оригиналов. Пропусков или ожидающих сверки - {count}."
            )?;
        }
        if self.archive.manual_review() {
            text.push_str("\nОткройте оригинал. Текст или привязка требуют сверки.");
        }
        Ok(text)
    }
}

impl Channel {
    pub(in crate::cases) fn report_allowed(&self, key: &str, at: i64) -> bool {
        self.policy.allows(key, false) && self.policy.cases.get(key).is_some_and(|g| g.since <= at)
    }
}

impl State {
    pub(super) fn checks_button(&mut self, link: &str) -> Value {
        self.button(link, "Проверки", Command::Checks(0, 0))
    }

    pub(super) fn checks(
        &mut self,
        db: &mut Store,
        req: &Request,
        channel: &Channel,
        task: &Task,
        page: usize,
        asked: i64,
    ) -> Result<()> {
        let link = &task.link;
        let now = channel.at();
        let round = latest_round(now)?;
        let runtime = req.chat.runtime.as_ref().ok_or("Нет службы.")?;
        let mail_failed = runtime.mail_failed.load(Ordering::Relaxed);
        let tx = db.case_session()?;
        self.pending = None;
        let mut cases = Vec::new();
        let mut missing = 0;
        let mut monitored = 0;
        for key in tx.keys()? {
            if !link.is_empty() && key != *link {
                continue;
            }
            let at = if link.is_empty() {
                asked.min(now.timestamp())
            } else {
                now.timestamp()
            };
            if !channel.report_allowed(&key, at) {
                continue;
            }
            let Some(case) = Case::read(&tx, &key)? else {
                continue;
            };
            if case.mode.is_none() || case.profile.link() != key {
                continue;
            }
            let active = case.mode == Some(Mode::Monitor);
            let gap = case.kad_gap(round);
            monitored += usize::from(active);
            missing += usize::from(gap);
            cases.push((!gap, key, case.checks(now, gap, mail_failed)?));
        }
        cases.sort();
        let pages = cases.len().div_ceil(PAGE).max(1);
        let start = page.min(pages - 1);
        let mut body = format!("Проверки на {}", moscow(now));
        if cases.is_empty() {
            body.push_str("\nНет доступных дел с включённым наблюдением.");
        } else {
            if monitored > 0 {
                write!(body, "\nКАД · не проверено {missing} из {monitored}.")?;
                if let Some(since) = tx.paused_since()? {
                    write!(body, " Пауза с {}.", moscow(since.parse()?))?;
                }
            }
            if mail_failed {
                body.push_str("\nНет подтверждения последнего приёма почты.");
            }
            if pages > 1 {
                write!(body, "\nСтраница {} из {pages}", start + 1)?;
            }
        }
        if link.is_empty()
            && let Some((status, _)) = super::copies::status(now)
        {
            body.push_str(&status);
        }
        for (_, _, line) in cases.iter().skip(start * PAGE).take(PAGE) {
            body.push_str(line);
        }
        self.buttons
            .retain(|_, t| t.link != *link || !matches!(t.command, Command::Checks(..)));
        let mut rows = Vec::new();
        if start > 0 {
            rows.push(self.button(link, "Назад", Command::Checks(start - 1, asked)));
        }
        if start + 1 < pages {
            rows.push(self.button(link, "Дальше", Command::Checks(start + 1, asked)));
        }
        let prior = self.uncertain;
        self.uncertain = true;
        self.save(tx)?;
        let outcome = if req.can_view(db) && channel.current(link, false) {
            channel.api.text(channel.policy.owner, &body, rows)
        } else {
            Outcome::Rejected
        };
        if outcome == Outcome::Rejected {
            self.pending = Some(task.clone());
        }
        self.uncertain = prior || outcome == Outcome::Unknown;
        self.save(db.case_session()?)
    }
}

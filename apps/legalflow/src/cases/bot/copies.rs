//! Только отметки времени и состояние. Доступ к самим копиям боту не нужен.
use super::{Channel, Outcome, Request, Result, State, Store};
use crate::cases::recovery::moscow;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::io::Read;
use std::path::Path;

#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub(super) enum Problem {
    Older,
    Current,
}

#[derive(Serialize, Deserialize)]
pub(super) struct Warning {
    problem: Problem,
    retry: Option<i64>,
}

impl Warning {
    pub(super) fn waiting(&self) -> bool {
        self.retry.is_some()
    }
}

#[test]
fn handover_separates_rejected_and_unconfirmed_copy_warnings() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("db");
    let mut db = Store::open(&path)?;
    for (retry, uncertain) in [(Some(300), false), (None, true), (None, false)] {
        let state = State {
            mock: true,
            uncertain,
            copy_warning: Some(Warning {
                problem: Problem::Current,
                retry,
            }),
            ..State::default()
        };
        state.save(db.case_session()?)?;
        let info = crate::cases::service::information(&path)?;
        assert_eq!(info["чат"]["без_подтверждения"], uncertain);
        assert_eq!(
            info["автоматическая_доставка"]["есть_задания_на_текст"],
            retry.is_some()
        );
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Health {
    Waiting,
    Ok,
    Error,
    Damaged,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Report {
    state: Health,
    latest: Option<DateTime<Utc>>,
    checked: DateTime<Utc>,
    id: Option<String>,
    external: bool,
}

impl Report {
    fn read() -> Option<Self> {
        let file = Path::new("/notice/last.json");
        let info = file.symlink_metadata().ok()?;
        if !info.is_file() || info.len() > 1024 {
            return None;
        }
        let mut data = Vec::new();
        std::fs::File::open(file)
            .ok()?
            .take(1025)
            .read_to_end(&mut data)
            .ok()?;
        let row: Self = serde_json::from_slice(&data).ok()?;
        let code = row
            .id
            .as_deref()
            .is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()));
        if row.latest > Some(row.checked)
            || row.latest.is_some() != code
            || row.id.is_some() != code
            || row.external
        {
            return None;
        }
        Some(row)
    }
}

pub(super) fn status(now: DateTime<Utc>) -> Option<(String, Option<Problem>)> {
    std::env::var_os("LEGALFLOW_DAILY_COPY")?;
    let data = Report::read();
    let mut issue = Some(Problem::Current);
    let mut text = String::from("\nМестная копия не подтверждена.");
    if let Some(row) = data {
        if let Some(latest) = row.latest {
            text = format!(
                "\nПоследняя проверенная местная копия от {}.",
                moscow(latest)
            );
        }
        let age = now.signed_duration_since(row.checked).num_seconds();
        if (-2..300).contains(&age) {
            let day = |at: DateTime<Utc>| (at.timestamp() + 10800).div_euclid(86400);
            let current = row.latest.is_some_and(|at| day(at) == day(row.checked));
            match row.state {
                Health::Ok if current => issue = None,
                Health::Waiting if row.latest.is_none() => {
                    text = "\nКопирования ещё не было. Ожидается первое дело.".into();
                    issue = None;
                }
                Health::Damaged => {
                    text.push_str(" Обнаружена повреждённая копия.");
                    if current {
                        issue = Some(Problem::Older);
                    }
                }
                _ => (),
            }
        }
    }
    if issue == Some(Problem::Current) {
        text.push_str(" Копия за текущие сутки не подтверждена.");
    }
    if issue.is_some() {
        text.push_str(" Проверьте ежедневное копирование и носитель.");
    }
    text.push_str(" Внешняя копия не подтверждена.");
    Some((text, issue))
}

impl Channel {
    pub(super) fn warn_copy(&self, req: &Request, db: &mut Store) -> Result<bool> {
        let now = self.at();
        let Some((text, issue)) = status(now) else {
            return Ok(false);
        };
        let tx = db.case_session()?;
        let mut state = State::load(&tx)?;
        let Some(problem) = issue else {
            if state.copy_warning.take().is_some() {
                state.save(tx)?;
            }
            return Ok(false);
        };
        // Повторный сигнал нужен, если вместо повреждения старой версии
        // теперь не подтверждена текущая. Не дублируем тот же сбой.
        if let Some(old) = &state.copy_warning
            && old.problem == problem
            && old.retry.is_none_or(|next| next > now.timestamp())
        {
            return Ok(false);
        }
        state.copy_warning = Some(Warning {
            problem,
            retry: None,
        });
        let previous = state.uncertain;
        state.uncertain = true;
        state.save(tx)?;
        let outcome = if req.can_view(db) && self.current("", false) {
            self.api.text(self.policy.owner, text.trim(), Vec::new())
        } else {
            Outcome::Rejected
        };
        if outcome == Outcome::Rejected {
            state.copy_warning = Some(Warning {
                problem,
                retry: Some(now.timestamp().saturating_add(300)),
            });
        }
        state.uncertain = previous || outcome == Outcome::Unknown;
        state.save(db.case_session()?)?;
        Ok(state.uncertain)
    }
}

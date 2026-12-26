//! Только отметки времени и состояние. Доступ к самим копиям боту не нужен.
use super::{Channel, Outcome, Request, Result, State, Store};
use crate::cases::recovery::moscow;
use chrono::{DateTime, Utc};
use serde::Deserialize;
use std::io::Read;
use std::path::Path;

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
        if row.latest > Some(row.checked) || row.latest.is_some() != code || row.external {
            return None;
        }
        Some(row)
    }
}

pub(super) fn status(now: DateTime<Utc>) -> Option<(String, bool)> {
    if std::env::var_os("LEGALFLOW_DAILY_COPY").is_none() {
        return None;
    }
    let data = Report::read();
    let mut issue = true;
    let mut text = String::from("\nМестная копия не подтверждена.");
    if let Some(row) = data {
        if let Some(latest) = row.latest {
            text = format!("\nПоследняя проверенная местная копия от {}.", moscow(latest));
        }
        let age = now.signed_duration_since(row.checked).num_seconds();
        if (-2..300).contains(&age) {
            match row.state {
                Health::Ok => {
                    let day = |at: DateTime<Utc>| (at.timestamp() + 10800).div_euclid(86400);
                    issue = row.latest.is_none_or(|at| day(at) != day(row.checked));
                }
                Health::Waiting if row.latest.is_none() => {
                    text = "\nКопирования ещё не было. Ожидается первое дело.".into();
                    issue = false;
                }
                Health::Damaged => text.push_str(" Обнаружена повреждённая копия."),
                _ => (),
            }
        }
    }
    if issue {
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
        if !issue {
            if state.copy_warning.take().is_some() {
                state.save(tx)?;
            }
            return Ok(false);
        }
        // Ноль отмечает начатую или принятую отправку. Не повторяем её
        // после перезапуска при неизвестном результате.
        if let Some(next) = state.copy_warning
            && (next == 0 || next > now.timestamp())
        {
            return Ok(false);
        }
        state.copy_warning = Some(0);
        let previous = state.uncertain;
        state.uncertain = true;
        state.save(tx)?;
        let outcome = if req.can_view(db) && self.current("", false) {
            self.api.text(self.policy.owner, text.trim(), Vec::new())
        } else {
            Outcome::Rejected
        };
        if outcome == Outcome::Rejected {
            state.copy_warning = Some(now.timestamp().saturating_add(300));
        }
        state.uncertain = previous || outcome == Outcome::Unknown;
        state.save(db.case_session()?)?;
        Ok(state.uncertain)
    }
}

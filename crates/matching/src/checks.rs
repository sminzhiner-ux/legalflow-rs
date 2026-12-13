//! Результат одной проверки вымышленного источника.
use crate::{Entry, Source};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Check {
    pub source: Source,
    pub at: DateTime<Utc>,
    pub reports: Option<Vec<Entry>>,
    pub error: Option<String>,
}

#[derive(Serialize, Deserialize)]
pub struct Progress {
    pub attempted: DateTime<Utc>,
    pub success: Option<DateTime<Utc>>,
    pub error: Option<String>,
}

impl Check {
    pub fn advance(&self, old: Option<&Progress>) -> Result<Option<Progress>, &'static str> {
        if !matches!(self.source, Source::Kad | Source::Mail) {
            return Err("Проверить можно только КАД или почту");
        }
        let valid = |reason: &str| !reason.trim().is_empty() && !reason.contains(char::is_control);
        let success = match (&self.reports, &self.error) {
            (Some(entries), None) if entries.iter().all(|e| e.source() == Some(self.source)) => {
                Some(self.at)
            }
            (None, Some(reason)) if valid(reason) => old.and_then(|p| p.success),
            _ => return Err("Укажите записи одного источника или причину сбоя"),
        };
        if let Some(previous) = old {
            if self.at < previous.attempted {
                // Поздний сбой не отменяет ответ, запись которого прервалась.
                if self.reports.is_none() || previous.success > Some(self.at) {
                    return Ok(None);
                }
                return Ok(Some(Progress {
                    attempted: previous.attempted,
                    success,
                    error: previous.error.clone(),
                }));
            }
            if self.at == previous.attempted && self.error != previous.error {
                return Err("Противоречивые результаты одной проверки");
            }
        }
        Ok(Some(Progress {
            attempted: self.at,
            success,
            error: self.error.clone(),
        }))
    }
}

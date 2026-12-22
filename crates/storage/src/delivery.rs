//! Очередь и попытки одного заседания. Состав сообщения выбирает вызывающий сценарий.
use super::{Result, Store, restore};
use legalflow_hearings::Identity;
use legalflow_matching::History;
use rusqlite::Connection;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Outcome {
    Unknown,
    Accepted,
    Rejected,
}

pub struct Attempt {
    pub id: i64,
    pub job: i64,
    pub recipient: String,
    pub at: String,
    pub summary: String,
    pub calendar_label: Option<String>,
    pub outcome: Outcome,
    pub planned: Option<String>,
    pub file: Option<Outcome>,
    pub dispatch: Option<i64>,
}

/// Одна согласованная выборка без удержания транзакции.
pub struct Delivery {
    history: History,
    pending: Vec<i64>,
    attempts: Vec<Attempt>,
}

impl Store {
    pub fn delivery(&mut self, id: &Identity) -> Result<Delivery> {
        let tx = self.0.transaction()?;
        let key = id.key();
        let (history, _) = restore(&tx, id, &key)?;
        let pending = pending(&tx, &key)?;
        let attempts = attempts(&tx, &key)?;
        tx.commit()?;
        Ok(Delivery {
            history,
            pending,
            attempts,
        })
    }
}

pub(super) fn pending(db: &Connection, key: &str) -> Result<Vec<i64>> {
    let pending = db
        .prepare(
            "SELECT p.report_id FROM pending p JOIN reports r ON r.id=p.report_id
             WHERE r.hearing=?1 ORDER BY p.report_id",
        )?
        .query_map([key], |row| row.get(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(pending)
}

pub(super) fn attempts(db: &Connection, key: &str) -> Result<Vec<Attempt>> {
    let mut attempts = Vec::new();
    {
        let version: i64 = db.pragma_query_value(None, "user_version", |r| r.get(0))?;
        let sql = if version < 14 {
            "SELECT a.id,a.report_id,a.recipient,a.attempted_at,a.summary,
                    a.calendar_label,a.outcome,NULL,NULL,NULL
             FROM attempts a JOIN reports r ON r.id=a.report_id
             WHERE r.hearing=?1 ORDER BY a.id"
        } else {
            "SELECT a.id, a.report_id, a.recipient, a.attempted_at, a.summary,
                    a.calendar_label, a.outcome, m.planned, m.dispatch,
                    (SELECT outcome FROM file_calls WHERE attempt=a.id ORDER BY id DESC LIMIT 1)
             FROM attempts a JOIN reports r ON r.id=a.report_id
             LEFT JOIN members m ON m.attempt=a.id
             WHERE r.hearing=?1 ORDER BY a.id"
        };
        let mut statement = db.prepare(sql)?;
        let mut rows = statement.query([key])?;
        while let Some(row) = rows.next()? {
            let outcome = Outcome::read(row.get(6)?)?;
            let calendar_label: Option<String> = row.get(5)?;
            let dispatch: Option<i64> = row.get(8)?;
            let file = if dispatch.is_none() {
                calendar_label.as_ref().map(|_| outcome)
            } else {
                row.get::<_, Option<String>>(9)?
                    .map(Outcome::read)
                    .transpose()?
            };
            attempts.push(Attempt {
                id: row.get(0)?,
                job: row.get(1)?,
                recipient: row.get(2)?,
                at: row.get(3)?,
                summary: row.get(4)?,
                calendar_label,
                outcome,
                planned: row.get(7)?,
                dispatch,
                file,
            });
        }
    }
    Ok(attempts)
}

pub(super) fn remove_pending(db: &Connection, key: &str) -> Result<()> {
    db.execute(
        "DELETE FROM pending WHERE report_id IN (SELECT id FROM reports WHERE hearing=?1)",
        [key],
    )?;
    Ok(())
}

impl Delivery {
    pub fn history(&self) -> &History {
        &self.history
    }

    pub fn pending(&self) -> &[i64] {
        &self.pending
    }

    pub fn attempts(&self) -> &[Attempt] {
        &self.attempts
    }
}

impl Outcome {
    pub(super) fn read(value: String) -> Result<Self> {
        match value.as_str() {
            "accepted" => Ok(Self::Accepted),
            "rejected" => Ok(Self::Rejected),
            "unknown" => Ok(Self::Unknown),
            _ => Err("Неизвестный результат доставки".into()),
        }
    }

    pub(super) fn value(self) -> &'static str {
        match self {
            Self::Accepted => "accepted",
            Self::Rejected => "rejected",
            Self::Unknown => "unknown",
        }
    }
}

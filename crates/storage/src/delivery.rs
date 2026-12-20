//! Очередь и попытки одного заседания. Состав сообщения выбирает вызывающий сценарий.
use super::{Result, Store, restore};
use legalflow_hearings::Identity;
use legalflow_matching::History;
use rusqlite::{Connection, Transaction, TransactionBehavior, params};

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
}

/// Одна согласованная выборка под блокировкой записи.
pub struct Delivery<'a> {
    tx: Transaction<'a>,
    history: History,
    pending: Vec<i64>,
    attempts: Vec<Attempt>,
}

impl Store {
    pub fn delivery(&mut self, id: &Identity) -> Result<Delivery<'_>> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let key = id.key();
        let (history, _) = restore(&tx, id, &key)?;
        let pending = pending(&tx, &key)?;
        let attempts = attempts(&tx, &key)?;
        Ok(Delivery {
            tx,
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
        let mut statement = db.prepare(
            "SELECT a.id, a.report_id, a.recipient, a.attempted_at, a.summary,
                    a.calendar_label, a.outcome
             FROM attempts a JOIN reports r ON r.id=a.report_id
             WHERE r.hearing=?1 ORDER BY a.id",
        )?;
        let mut rows = statement.query([key])?;
        while let Some(row) = rows.next()? {
            attempts.push(Attempt {
                id: row.get(0)?,
                job: row.get(1)?,
                recipient: row.get(2)?,
                at: row.get(3)?,
                summary: row.get(4)?,
                calendar_label: row.get(5)?,
                outcome: match row.get::<_, String>(6)?.as_str() {
                    "accepted" => Outcome::Accepted,
                    "rejected" => Outcome::Rejected,
                    "unknown" => Outcome::Unknown,
                    _ => return Err("Неизвестный результат доставки".into()),
                },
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

impl Delivery<'_> {
    pub fn load_case(&self, key: &str) -> Result<Option<String>> {
        super::cases::payload(&self.tx, key)
    }

    pub fn history_at(&self, job: i64) -> Result<History> {
        super::cases::history_at(&self.tx, self.history.hearing().identity(), job)
    }

    pub fn history(&self) -> &History {
        &self.history
    }

    pub fn pending(&self) -> &[i64] {
        &self.pending
    }

    pub fn attempts(&self) -> &[Attempt] {
        &self.attempts
    }

    fn remove_pending(&self) -> Result<()> {
        remove_pending(&self.tx, &self.history.hearing().identity().key())
    }

    pub fn retire(self) -> Result<()> {
        self.remove_pending()?;
        self.tx.commit()?;
        Ok(())
    }

    /// Заменить выбранную очередь одной попыткой до обращения к каналу.
    pub fn start(
        self,
        job: i64,
        recipient: &str,
        at: &str,
        summary: &str,
        calendar_label: Option<&str>,
    ) -> Result<i64> {
        if !self.pending.contains(&job) {
            return Err("Задание отсутствует в очереди заседания".into());
        }
        self.remove_pending()?;
        self.tx.execute(
            "INSERT INTO attempts(report_id, recipient, attempted_at, summary, calendar_label, outcome)
             VALUES (?1, ?2, ?3, ?4, ?5, 'unknown')",
            params![job, recipient, at, summary, calendar_label],
        )?;
        let attempt = self.tx.last_insert_rowid();
        self.tx.commit()?;
        Ok(attempt)
    }

    /// Граница фиксации ответа. При потере транзакции остаётся неизвестный исход.
    pub fn finish(
        self,
        id: i64,
        outcome: Outcome,
        summary: &str,
        calendar_label: Option<&str>,
    ) -> Result<()> {
        let attempt = self
            .attempts
            .last()
            .filter(|a| a.id == id && a.outcome == Outcome::Unknown)
            .ok_or("Попытка не найдена или уже завершена")?;
        let value = match outcome {
            Outcome::Accepted => "accepted",
            Outcome::Rejected => {
                self.tx
                    .execute("INSERT INTO pending(report_id) VALUES (?1)", [attempt.job])?;
                "rejected"
            }
            Outcome::Unknown => "unknown",
        };
        self.tx.execute(
            "UPDATE attempts SET outcome=?2, summary=?3, calendar_label=?4 WHERE id=?1",
            params![id, value, summary, calendar_label],
        )?;
        self.tx.commit()?;
        Ok(())
    }
}

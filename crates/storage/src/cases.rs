//! Карточка, история источников и подтверждение учебной сводки под одной блокировкой.
use super::{Attempt, Result, Store, apply_check, delivery, restore};
use legalflow_hearings::Identity;
use legalflow_matching::{Check, History};
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};

pub struct CaseSession<'a>(Transaction<'a>);

impl Store {
    pub fn case_session(&mut self) -> Result<CaseSession<'_>> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        Ok(CaseSession(tx))
    }
}

impl CaseSession<'_> {
    pub fn load(&self, key: &str) -> Result<Option<String>> {
        Ok(self
            .0
            .query_row("SELECT payload FROM cases WHERE key=?1", [key], |row| {
                row.get(0)
            })
            .optional()?)
    }

    pub fn check(&self, id: &Identity, check: &Check) -> Result<()> {
        apply_check(&self.0, id, check)?;
        Ok(())
    }

    pub fn hearing(&self, id: &Identity) -> Result<(History, Vec<Attempt>)> {
        let key = id.key();
        let (history, _) = restore(&self.0, id, &key)?;
        Ok((history, delivery::attempts(&self.0, &key)?))
    }

    /// Сценарий включил итог заседания в сводку. Запись доступна обычной доставке.
    pub fn include(
        &self,
        id: &Identity,
        recipient: &str,
        at: &str,
        calendar_label: Option<&str>,
    ) -> Result<()> {
        let key = id.key();
        delivery::remove_pending(&self.0, &key)?;
        self.0.execute(
            "INSERT INTO attempts(report_id, recipient, attempted_at, summary, calendar_label, outcome)
             SELECT id, ?2, ?3, 'Первая сводка', ?4, 'accepted'
             FROM reports WHERE hearing=?1 ORDER BY id DESC LIMIT 1",
            params![key, recipient, at, calendar_label],
        )?;
        Ok(())
    }

    pub fn save(self, key: &str, payload: &str) -> Result<()> {
        self.0.execute(
            "INSERT INTO cases(key, payload) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET payload=excluded.payload",
            params![key, payload],
        )?;
        self.0.commit()?;
        Ok(())
    }
}

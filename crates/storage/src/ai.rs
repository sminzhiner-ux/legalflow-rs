//! Метаданные заданий ИИ. Сырые ответы и запросы не сохраняются.
use super::{CaseSession, Result, Store};
use rusqlite::OptionalExtension;

impl CaseSession<'_> {
    pub fn ai_job(&self, key: &str) -> Result<Option<String>> {
        Ok(self
            .0
            .query_row("SELECT data FROM ai_jobs WHERE key=?1", [key], |r| r.get(0))
            .optional()?)
    }

    pub fn save_ai_job(&self, key: &str, data: &str) -> Result<()> {
        self.0.execute(
            "INSERT INTO ai_jobs(key,data) VALUES(?1,?2)
             ON CONFLICT(key) DO UPDATE SET data=excluded.data",
            [key, data],
        )?;
        Ok(())
    }
}

impl Store {
    pub fn ai_jobs(&self) -> Result<Vec<String>> {
        let mut q = self.0.prepare("SELECT data FROM ai_jobs ORDER BY key")?;
        Ok(q.query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    }
}

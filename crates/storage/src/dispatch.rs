//! Сначала записываем попытку и освобождаем SQLite. Для ответа нужен
//! только её номер. Карточка и очередь более новых актов не заменяются.
use super::{CaseSession, Outcome, Result};
use legalflow_hearings::Identity;
use rusqlite::{OptionalExtension, params};

pub struct Notice {
    pub id: i64,
    pub body: Option<String>,
    pub event: Option<String>,
}

pub struct Dispatch {
    pub id: i64,
    pub at: String,
    pub body: String,
    pub outcome: Outcome,
    pub attachments: i64,
}

impl CaseSession<'_> {
    pub fn telegram(&self) -> Result<Option<String>> {
        Ok(self
            .0
            .query_row("SELECT state FROM telegram WHERE id=1", [], |r| r.get(0))
            .optional()?)
    }

    pub fn save_telegram(&self, state: &str) -> Result<()> {
        self.0.execute(
            "INSERT INTO telegram VALUES(1,?1) ON CONFLICT(id) DO UPDATE SET state=excluded.state",
            [state],
        )?;
        Ok(())
    }

    pub fn skip_files(&self, link: &str) -> Result<()> {
        self.0
            .execute("UPDATE order_notices SET skipped=1 WHERE card=?1", [link])?;
        self.0.execute(
            "INSERT OR IGNORE INTO skipped_files
             SELECT attempt FROM members m JOIN dispatches d ON d.id=m.dispatch
             WHERE d.card=?1 AND m.planned IS NOT NULL",
            [link],
        )?;
        Ok(())
    }

    pub fn skipped(&self, attempt: i64) -> Result<bool> {
        Ok(self.0.query_row(
            "SELECT EXISTS(SELECT 1 FROM skipped_files WHERE attempt=?1)",
            [attempt],
            |r| r.get(0),
        )?)
    }

    /// Задания по актам, сводкам и предупреждениям, включая паузу до
    /// создания уведомления. Несколько заданий могут войти в один текст.
    pub fn pending_messages(&self) -> Result<bool> {
        Ok(self.0.query_row(
            "SELECT EXISTS(SELECT 1 FROM pending)
             OR EXISTS(SELECT 1 FROM notices WHERE pending=1)
             OR EXISTS(SELECT 1 FROM kad_pauses WHERE pending=1)",
            [],
            |r| r.get(0),
        )?)
    }

    pub fn uncertain(&self) -> Result<bool> {
        Ok(self.0.query_row(
            "SELECT EXISTS(SELECT 1 FROM dispatches WHERE outcome='unknown')
             OR EXISTS(SELECT 1 FROM file_calls WHERE outcome='unknown')
             OR EXISTS(SELECT 1 FROM order_calls WHERE outcome='unknown')",
            [],
            |r| r.get(0),
        )?)
    }

    pub fn demo_access(&self) -> Result<Option<String>> {
        Ok(self
            .0
            .query_row("SELECT policy FROM demo_access WHERE id=1", [], |r| {
                r.get(0)
            })
            .optional()?)
    }

    pub fn set_demo_access(&self, policy: &str) -> Result<()> {
        self.0
            .execute("UPDATE demo_access SET policy=?1 WHERE id=1", [policy])?;
        Ok(())
    }

    pub fn queue_notice(&self, card: &str, body: Option<&str>) -> Result<()> {
        self.0.execute(
            "INSERT INTO notices(card,body) VALUES (?1,?2)",
            params![card, body],
        )?;
        Ok(())
    }

    pub fn dismiss(&self, id: i64) -> Result<()> {
        self.0
            .execute("UPDATE notices SET pending=0 WHERE id=?1", [id])?;
        Ok(())
    }

    pub fn queue_event(&self, card: &str, event: &str, body: &str) -> Result<()> {
        self.0.execute(
            "INSERT INTO notices(card,event,body) VALUES (?1,?2,?3)",
            params![card, event, body],
        )?;
        Ok(())
    }

    pub fn notices(&self, card: &str) -> Result<Vec<Notice>> {
        let mut stmt = self.0.prepare(
            "SELECT id,body,event FROM notices
             WHERE card=?1 AND pending=1 ORDER BY id",
        )?;
        let rows = stmt.query_map([card], |row| {
            Ok(Notice {
                id: row.get(0)?,
                body: row.get(1)?,
                event: row.get(2)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn dispatches(&self, card: &str) -> Result<Vec<Dispatch>> {
        let mut stmt = self.0.prepare(
            "SELECT d.id,d.attempted_at,d.body,d.outcome,
                    (SELECT count(*) FROM members m JOIN file_calls f ON f.attempt=m.attempt
                     WHERE m.dispatch=d.id AND f.outcome='accepted')
                    + (SELECT count(*) FROM order_calls f
                       WHERE f.dispatch=d.id AND f.outcome='accepted')
             FROM dispatches d WHERE d.card=?1 ORDER BY d.id",
        )?;
        let mut rows = stmt.query([card])?;
        let mut result = Vec::new();
        while let Some(row) = rows.next()? {
            result.push(Dispatch {
                id: row.get(0)?,
                at: row.get(1)?,
                body: row.get(2)?,
                outcome: Outcome::read(row.get(3)?)?,
                attachments: row.get(4)?,
            });
        }
        Ok(result)
    }

    pub fn begin_text(
        &self,
        card: &str,
        notice: Option<i64>,
        recipient: &str,
        at: &str,
        body: &str,
    ) -> Result<i64> {
        if let Some(id) = notice
            && self.0.execute(
                "UPDATE notices SET pending=0 WHERE id=?1 AND card=?2 AND pending=1",
                params![id, card],
            )? != 1
        {
            return Err("Задание уже выбрано".into());
        }
        self.0.execute(
            "INSERT INTO dispatches(card,notice,recipient,attempted_at,body)
             VALUES (?1,?2,?3,?4,?5)",
            params![card, notice, recipient, at, body],
        )?;
        Ok(self.0.last_insert_rowid())
    }

    pub fn include(
        &self,
        dispatch: i64,
        id: &Identity,
        summary: &str,
        planned: Option<&str>,
    ) -> Result<()> {
        self.retire(id)?;
        let inserted = self.0.execute(
            "INSERT INTO attempts(report_id,recipient,attempted_at,summary,outcome)
             SELECT r.id,d.recipient,d.attempted_at,?3,'unknown'
             FROM reports r CROSS JOIN dispatches d
             WHERE r.hearing=?1 AND d.id=?2 AND d.outcome='unknown'
             ORDER BY r.id DESC LIMIT 1",
            params![id.key(), dispatch, summary],
        )?;
        if inserted != 1 {
            return Err("Нет сведений для отправки".into());
        }
        self.0.execute(
            "INSERT INTO members(attempt,dispatch,planned) VALUES (?1,?2,?3)",
            params![self.0.last_insert_rowid(), dispatch, planned],
        )?;
        Ok(())
    }

    pub fn text_reply(self, dispatch: i64, outcome: Outcome) -> Result<()> {
        if self.0.execute(
            "UPDATE dispatches SET outcome=?2 WHERE id=?1 AND outcome='unknown'",
            params![dispatch, outcome.value()],
        )? != 1
        {
            return Err("Ответ уже учтён или попытка не найдена".into());
        }
        self.0.execute(
            "UPDATE attempts SET outcome=?2 WHERE id IN
             (SELECT attempt FROM members WHERE dispatch=?1)",
            params![dispatch, outcome.value()],
        )?;
        if outcome == Outcome::Rejected {
            self.0.execute(
                "UPDATE notices SET pending=1 WHERE id=
                 (SELECT notice FROM dispatches WHERE id=?1)",
                [dispatch],
            )?;
            // У сводки собственное задание. Для одиночного уведомления
            // возвращаем работу, только если она не была заменена.
            self.0.execute(
                "INSERT INTO pending(report_id)
                 SELECT r.id FROM members m JOIN dispatches d ON d.id=m.dispatch
                 JOIN attempts a ON a.id=m.attempt JOIN reports r ON r.id=a.report_id
                 WHERE d.id=?1 AND d.notice IS NULL
                   AND NOT EXISTS (SELECT 1 FROM reports s JOIN pending p ON p.report_id=s.id
                                   WHERE s.hearing=r.hearing)
                   AND NOT EXISTS (SELECT 1 FROM reports s JOIN attempts b ON b.report_id=s.id
                                   WHERE s.hearing=r.hearing AND b.id>a.id)",
                [dispatch],
            )?;
        }
        self.finish()
    }

    pub fn begin_file(&self, attempt: i64, at: &str, label: &str) -> Result<i64> {
        let inserted = self.0.execute(
            "INSERT INTO file_calls(attempt,attempted_at)
             SELECT m.attempt,?2 FROM members m JOIN attempts a ON a.id=m.attempt
             WHERE m.attempt=?1 AND m.planned IS NOT NULL AND a.outcome='accepted'
               AND NOT EXISTS (SELECT 1 FROM file_calls
                               WHERE attempt=?1 AND outcome!='rejected')",
            params![attempt, at],
        )?;
        if inserted != 1 {
            return Err("Вложение не ожидает отправки".into());
        }
        let call = self.0.last_insert_rowid();
        self.0.execute(
            "UPDATE attempts SET calendar_label=?2 WHERE id=?1",
            params![attempt, label],
        )?;
        Ok(call)
    }

    pub fn file_reply(self, call: i64, outcome: Outcome) -> Result<()> {
        if self.0.execute(
            "UPDATE file_calls SET outcome=?2 WHERE id=?1 AND outcome='unknown'",
            params![call, outcome.value()],
        )? != 1
        {
            return Err("Ответ о файле уже учтён или попытка не найдена".into());
        }
        self.finish()
    }

    pub fn file_history(&self, attempt: i64) -> Result<Vec<(String, Outcome)>> {
        let mut stmt = self
            .0
            .prepare("SELECT attempted_at,outcome FROM file_calls WHERE attempt=?1 ORDER BY id")?;
        let mut rows = stmt.query([attempt])?;
        let mut result = Vec::new();
        while let Some(row) = rows.next()? {
            result.push((row.get(0)?, Outcome::read(row.get(1)?)?));
        }
        Ok(result)
    }
}

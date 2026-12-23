//! Привязка чата, позиция обновлений и незавершённые действия Telegram.
use super::{CaseSession, Result};
use rusqlite::{OptionalExtension, params};

pub struct Binding {
    pub chat_id: i64,
    pub user_id: i64,
    pub subscribed: bool,
}

pub struct TelegramState {
    pub offset: i64,
    pub binding: Option<Binding>,
}

impl CaseSession<'_> {
    pub fn telegram_state(&self) -> Result<TelegramState> {
        let row = self.0.query_row(
            "SELECT offset, chat_id, user_id, subscribed FROM telegram_state WHERE id=1",
            [],
            |r| {
                Ok(TelegramState {
                    offset: r.get(0)?,
                    binding: match (
                        r.get::<_, Option<i64>>(1)?,
                        r.get::<_, Option<i64>>(2)?,
                    ) {
                        (Some(c), Some(u)) => Some(Binding {
                            chat_id: c,
                            user_id: u,
                            subscribed: r.get(3)?,
                        }),
                        _ => None,
                    },
                })
            },
        )?;
        Ok(row)
    }

    pub fn bind_chat(&self, chat_id: i64, user_id: i64) -> Result<()> {
        self.0.execute(
            "UPDATE telegram_state SET chat_id=?1, user_id=?2, subscribed=1 WHERE id=1",
            params![chat_id, user_id],
        )?;
        Ok(())
    }

    pub fn unbind_chat(&self) -> Result<()> {
        self.0.execute(
            "UPDATE telegram_state SET chat_id=NULL, user_id=NULL WHERE id=1",
            [],
        )?;
        Ok(())
    }

    pub fn set_subscribed(&self, subscribed: bool) -> Result<()> {
        self.0.execute(
            "UPDATE telegram_state SET subscribed=?1 WHERE id=1 AND chat_id IS NOT NULL",
            [i64::from(subscribed)],
        )?;
        Ok(())
    }

    pub fn seen(&self, update_id: i64) -> Result<bool> {
        Ok(self.0.query_row(
            "SELECT EXISTS(SELECT 1 FROM telegram_seen WHERE update_id=?1)",
            [update_id],
            |r| r.get(0),
        )?)
    }

    pub fn mark_seen(&self, update_id: i64, at: &str) -> Result<()> {
        self.0.execute(
            "INSERT OR IGNORE INTO telegram_seen(update_id, handled_at) VALUES (?1,?2)",
            params![update_id, at],
        )?;
        Ok(())
    }

    pub fn pending_status(&self, update_id: i64) -> Result<Option<String>> {
        Ok(self
            .0
            .query_row(
                "SELECT status FROM telegram_pending WHERE update_id=?1",
                [update_id],
                |r| r.get(0),
            )
            .optional()?)
    }

    pub fn set_pending(&self, update_id: i64, status: &str, at: &str) -> Result<()> {
        self.0.execute(
            "INSERT INTO telegram_pending(update_id, status, updated_at) VALUES (?1,?2,?3)
             ON CONFLICT(update_id) DO UPDATE SET status=excluded.status, updated_at=excluded.updated_at",
            params![update_id, status, at],
        )?;
        Ok(())
    }

    pub fn complete_pending(&self, update_id: i64, at: &str) -> Result<()> {
        self.set_pending(update_id, "done", at)?;
        self.mark_seen(update_id, at)
    }

    pub fn set_offset(&self, offset: i64) -> Result<()> {
        self.0.execute("UPDATE telegram_state SET offset=?1 WHERE id=1", [offset])?;
        Ok(())
    }
}

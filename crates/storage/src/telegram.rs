//! Доверенная привязка чата и идемпотентность обновлений Telegram.
//! Сообщение бота само по себе не подтверждает привязку.
use super::{CaseSession, Result};
use rusqlite::{OptionalExtension, params};

#[derive(Clone, Copy, Debug)]
pub struct Binding {
    pub user_id: i64,
    pub revoked: bool,
}

impl CaseSession<'_> {
    pub fn bind_chat(&self, chat_id: i64, user_id: i64, at: &str) -> Result<()> {
        self.0.execute(
            "INSERT INTO telegram_bindings(chat_id,user_id,bound_at,revoked,revoked_at)
             VALUES (?1,?2,?3,0,NULL)
             ON CONFLICT(chat_id) DO UPDATE SET user_id=excluded.user_id,
               bound_at=excluded.bound_at, revoked=0, revoked_at=NULL",
            params![chat_id, user_id, at],
        )?;
        Ok(())
    }

    pub fn revoke_chat(&self, chat_id: i64, at: &str) -> Result<()> {
        self.0.execute(
            "UPDATE telegram_bindings SET revoked=1, revoked_at=?2 WHERE chat_id=?1 AND revoked=0",
            params![chat_id, at],
        )?;
        Ok(())
    }

    pub fn binding(&self, chat_id: i64) -> Result<Option<Binding>> {
        Ok(self.0.query_row(
            "SELECT user_id, revoked FROM telegram_bindings WHERE chat_id=?1",
            params![chat_id],
            |r| {
                Ok(Binding {
                    user_id: r.get(0)?,
                    revoked: r.get::<_, i64>(1)? != 0,
                })
            },
        ).optional()?)
    }

    pub fn mark_update(&self, update_id: i64, at: &str) -> Result<bool> {
        Ok(self.0.execute(
            "INSERT OR IGNORE INTO telegram_updates(update_id,handled_at) VALUES (?1,?2)",
            params![update_id, at],
        )? == 1)
    }

    pub fn unmark_update(&self, update_id: i64) -> Result<()> {
        self.0.execute(
            "DELETE FROM telegram_updates WHERE update_id=?1",
            params![update_id],
        )?;
        Ok(())
    }

    pub fn last_update_id(&self) -> Result<i64> {
        Ok(self.0.query_row(
            "SELECT coalesce(max(update_id),0) FROM telegram_updates",
            [],
            |r| r.get(0),
        )?)
    }

    pub fn action_seen(&self, key: &str) -> Result<bool> {
        Ok(self.0.query_row(
            "SELECT EXISTS(SELECT 1 FROM telegram_actions WHERE action_key=?1)",
            params![key],
            |r| r.get(0),
        )?)
    }

    pub fn mark_action(&self, key: &str, at: &str) -> Result<bool> {
        Ok(self.0.execute(
            "INSERT OR IGNORE INTO telegram_actions(action_key,handled_at) VALUES (?1,?2)",
            params![key, at],
        )? == 1)
    }
}


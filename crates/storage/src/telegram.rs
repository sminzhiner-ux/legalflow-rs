//! Доверенная привязка и долговечный приём обновлений Telegram.
use super::{CaseSession, Result};
use rusqlite::{OptionalExtension, params};

#[derive(Debug, PartialEq, Eq)]
pub struct TelegramBinding {
    pub generation: i64,
    pub user_id: i64,
    pub chat_id: i64,
}

#[derive(Debug, PartialEq, Eq)]
pub struct TelegramUpdate {
    pub id: i64,
    pub payload: String,
}

impl CaseSession<'_> {
    /// Вызывать только после подтверждения из доверенного локального источника.
    /// Повторное подтверждение также отзывает ранее созданные кнопки.
    pub fn telegram_bind(&self, user_id: i64, chat_id: i64) -> Result<()> {
        if user_id <= 0 || chat_id <= 0 || user_id != chat_id {
            return Err("Нужна подтверждённая личная привязка".into());
        }
        // При прямой смене владельца права прежнего пользователя не переходят
        // новому. Первоначально подготовленные права при первой привязке остаются.
        self.0.execute(
            "UPDATE telegram_case_access SET allowed=0,revision=revision+1
             WHERE allowed=1 AND EXISTS (SELECT 1 FROM telegram_binding
                 WHERE id=1 AND user_id IS NOT NULL AND (user_id<>?1 OR chat_id<>?2))",
            params![user_id, chat_id],
        )?;
        self.0.execute(
            "UPDATE telegram_binding SET generation=generation+1,user_id=?1,chat_id=?2 WHERE id=1",
            params![user_id, chat_id],
        )?;
        self.0
            .execute("UPDATE telegram_buttons SET consumed=1", [])?;
        // Обновление, полученное до подтверждения новой привязки, не может
        // стать доверенным из-за последующего изменения владельца.
        self.0.execute(
            "UPDATE telegram_updates SET completed=1,payload='null' WHERE completed=0",
            [],
        )?;
        Ok(())
    }

    pub fn telegram_revoke_binding(&self) -> Result<()> {
        // Отзыв уничтожает действующие разрешения даже тогда, когда новая
        // привязка будет создана после перезапуска и её владелец неизвестен.
        self.0.execute(
            "UPDATE telegram_case_access SET allowed=0,revision=revision+1 WHERE allowed=1",
            [],
        )?;
        self.0.execute(
            "UPDATE telegram_binding SET generation=generation+1,user_id=NULL,chat_id=NULL WHERE id=1",
            [],
        )?;
        self.0
            .execute("UPDATE telegram_buttons SET consumed=1", [])?;
        self.0.execute(
            "UPDATE telegram_updates SET completed=1,payload='null' WHERE completed=0",
            [],
        )?;
        Ok(())
    }

    pub fn telegram_binding(&self) -> Result<Option<TelegramBinding>> {
        Ok(self
            .0
            .query_row(
                "SELECT generation,user_id,chat_id FROM telegram_binding WHERE id=1 AND user_id IS NOT NULL AND chat_id IS NOT NULL",
                [],
                |r| Ok(TelegramBinding {
                    generation: r.get(0)?,
                    user_id: r.get(1)?,
                    chat_id: r.get(2)?,
                }),
            )
            .optional()?)
    }

    /// Права хранятся отдельно от подписки и режима наблюдения за делом.
    pub fn telegram_set_case_access(&self, card: &str, allowed: bool) -> Result<()> {
        if card.is_empty() {
            return Err("Нужен ключ дела".into());
        }
        self.0.execute(
            "INSERT INTO telegram_case_access(card,allowed) VALUES (?1,?2)
             ON CONFLICT(card) DO UPDATE SET
               revision=telegram_case_access.revision+(telegram_case_access.allowed!=excluded.allowed),
               allowed=excluded.allowed",
            params![card, allowed],
        )?;
        // После отзыва даже повторная выдача права не оживляет старые кнопки.
        if !allowed {
            self.0.execute(
                "UPDATE telegram_buttons SET consumed=1 WHERE card=?1",
                [card],
            )?;
        }
        Ok(())
    }

    /// Фиксируется в одной транзакции с подготовкой передачи текста.
    pub fn telegram_guard_dispatch(&self, dispatch: i64, card: &str) -> Result<()> {
        let inserted = self.0.execute(
            "INSERT INTO telegram_dispatch_authorization(dispatch,card,binding_generation,access_revision)
             SELECT d.id,d.card,b.generation,a.revision FROM dispatches d
             JOIN telegram_binding b ON b.id=1 AND b.user_id IS NOT NULL AND b.chat_id IS NOT NULL
             JOIN telegram_case_access a ON a.card=d.card AND a.allowed=1
             WHERE d.id=?1 AND d.card=?2",
            params![dispatch, card],
        )?;
        if inserted != 1 {
            return Err("Нет действующего разрешения на передачу".into());
        }
        Ok(())
    }

    /// Повторное предоставление права не возвращает доступ прежней передаче.
    pub fn telegram_can_send_dispatch(&self, dispatch: i64) -> Result<bool> {
        Ok(self.0.query_row(
            "SELECT EXISTS(SELECT 1 FROM telegram_dispatch_authorization g
              JOIN telegram_binding b ON b.id=1 AND b.user_id IS NOT NULL AND b.chat_id IS NOT NULL
                AND b.generation=g.binding_generation
              JOIN telegram_case_access a ON a.card=g.card AND a.allowed=1 AND a.revision=g.access_revision
              WHERE g.dispatch=?1)",
            [dispatch],
            |r| r.get(0),
        )?)
    }

    pub fn telegram_authorized(
        &self,
        user_id: i64,
        chat_id: i64,
        private: bool,
        card: &str,
    ) -> Result<bool> {
        if !private {
            return Ok(false);
        }
        Ok(self.0.query_row(
            "SELECT EXISTS(SELECT 1 FROM telegram_binding b JOIN telegram_case_access a ON a.card=?3
             WHERE b.id=1 AND b.user_id=?1 AND b.chat_id=?2 AND a.allowed=1)",
            params![user_id, chat_id, card],
            |r| r.get(0),
        )?)
    }

    pub fn telegram_button(&self, token: &str, card: &str, action: &str) -> Result<()> {
        if token.is_empty() || token.len() > 64 || card.is_empty() || action.is_empty() {
            return Err("Недопустимая кнопка".into());
        }
        let inserted = self.0.execute(
            "INSERT INTO telegram_buttons(token,generation,card,action)
             SELECT ?1,b.generation,?2,?3 FROM telegram_binding b
             JOIN telegram_case_access a ON a.card=?2 AND a.allowed=1
             WHERE b.id=1 AND b.user_id IS NOT NULL AND b.chat_id IS NOT NULL",
            params![token, card, action],
        )?;
        if inserted != 1 {
            return Err("Нет действующего разрешения".into());
        }
        Ok(())
    }

    /// Проверка и погашение в транзакции вызывающего кода вместе с действием.
    pub fn telegram_take_button(
        &self,
        token: &str,
        user_id: i64,
        chat_id: i64,
        private: bool,
    ) -> Result<Option<(String, String)>> {
        if !private {
            return Ok(None);
        }
        let button: Option<(String, String)> = self
            .0
            .query_row(
                "UPDATE telegram_buttons SET consumed=1 WHERE token=?1 AND consumed=0
             AND EXISTS (SELECT 1 FROM telegram_binding b JOIN telegram_case_access a
                 ON a.card=telegram_buttons.card AND a.allowed=1
                 WHERE b.id=1 AND b.user_id=?2 AND b.chat_id=?3
                   AND b.generation=telegram_buttons.generation)
             RETURNING card,action",
                params![token, user_id, chat_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        Ok(button)
    }

    pub fn telegram_offset(&self) -> Result<i64> {
        Ok(self.0.query_row(
            "SELECT next_id FROM telegram_offset WHERE id=1",
            [],
            |r| r.get(0),
        )?)
    }

    /// Сохранение всех обновлений и позиции должно фиксироваться одной транзакцией.
    pub fn telegram_accept_updates(&self, updates: &[(i64, String)]) -> Result<()> {
        for (id, payload) in updates {
            if *id < 0
                || *id == i64::MAX
                || payload.len() > 1_048_576
                || serde_json::from_str::<serde_json::Value>(payload).is_err()
            {
                return Err("Недопустимое обновление".into());
            }
        }
        let mut next = self.telegram_offset()?;
        for (id, payload) in updates {
            self.0.execute(
                "INSERT INTO telegram_updates(update_id,payload) VALUES (?1,?2)
                 ON CONFLICT(update_id) DO NOTHING",
                params![id, payload],
            )?;
            next = next.max(id + 1);
        }
        self.0.execute(
            "UPDATE telegram_offset SET next_id=?1 WHERE id=1",
            [next],
        )?;
        Ok(())
    }

    /// Пакет, запрошенный до смены привязки, нельзя принять от её имени.
    /// Сверка поколения и запись пакета находятся в одной транзакции.
    pub fn telegram_accept_updates_for_binding(
        &self,
        generation: i64,
        updates: &[(i64, String)],
    ) -> Result<bool> {
        if !self
            .telegram_binding()?
            .is_some_and(|binding| binding.generation == generation)
        {
            return Ok(false);
        }
        self.telegram_accept_updates(updates)?;
        Ok(true)
    }

    pub fn telegram_pending_updates(&self) -> Result<Vec<TelegramUpdate>> {
        let mut stmt = self.0.prepare(
            "SELECT update_id,payload FROM telegram_updates WHERE completed=0 ORDER BY update_id",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(TelegramUpdate {
                id: r.get(0)?,
                payload: r.get(1)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn telegram_complete_update(&self, id: i64) -> Result<()> {
        if self.0.execute(
            "UPDATE telegram_updates SET completed=1,payload='null' WHERE update_id=?1 AND completed=0",
            [id],
        )? != 1
        {
            return Err("Обновление уже завершено или не найдено".into());
        }
        Ok(())
    }
}

//! Одно назначение для повторных поступлений одного поручения.
use super::{CaseSession, Outcome, Result};
use rusqlite::params;

pub struct OrderDelivery {
    pub dispatch: Option<i64>,
    pub text: Option<Outcome>,
    pub file: Option<Outcome>,
    pub skipped: bool,
}

pub struct OrderCall {
    pub ticket: String,
    pub dispatch: i64,
    pub at: String,
    pub outcome: Outcome,
}

impl CaseSession<'_> {
    pub fn skip_order(&self, card: &str, ticket: &str) -> Result<()> {
        self.queue_order(card, ticket, true)?;
        self.0.execute(
            "UPDATE order_notices SET skipped=1 WHERE card=?1 AND ticket=?2",
            [card, ticket],
        )?;
        Ok(())
    }

    pub fn order_calls(&self, card: &str) -> Result<Vec<OrderCall>> {
        let mut stmt = self.0.prepare(
            "SELECT ticket,dispatch,attempted_at,outcome FROM order_calls WHERE card=?1 ORDER BY id",
        )?;
        let mut rows = stmt.query([card])?;
        let mut history = Vec::new();
        while let Some(row) = rows.next()? {
            history.push(OrderCall {
                ticket: row.get(0)?,
                dispatch: row.get(1)?,
                at: row.get(2)?,
                outcome: Outcome::read(row.get(3)?)?,
            });
        }
        Ok(history)
    }

    pub fn queue_order(&self, card: &str, ticket: &str, skip: bool) -> Result<()> {
        self.0.execute(
            "INSERT INTO order_notices(card,ticket,skipped) VALUES (?1,?2,?3)
             ON CONFLICT(card,ticket) DO NOTHING",
            params![card, ticket, skip],
        )?;
        Ok(())
    }

    pub fn order_delivery(&self, card: &str, ticket: &str) -> Result<Option<OrderDelivery>> {
        let mut stmt = self.0.prepare(
            "SELECT n.dispatch, d.outcome, n.skipped,
                (SELECT outcome FROM order_calls f WHERE f.card=n.card AND f.ticket=n.ticket
                 ORDER BY f.id DESC LIMIT 1)
             FROM order_notices n LEFT JOIN dispatches d ON n.dispatch=d.id
             WHERE n.card=?1 AND n.ticket=?2",
        )?;
        let mut rows = stmt.query([card, ticket])?;
        let Some(row) = rows.next()? else {
            return Ok(None);
        };
        Ok(Some(OrderDelivery {
            dispatch: row.get(0)?,
            text: row
                .get::<_, Option<String>>(1)?
                .map(Outcome::read)
                .transpose()?,
            skipped: row.get(2)?,
            file: row
                .get::<_, Option<String>>(3)?
                .map(Outcome::read)
                .transpose()?,
        }))
    }

    pub fn retry_orders(&self, card: &str) -> Result<()> {
        self.0.execute(
            "UPDATE order_notices SET dispatch=NULL WHERE card=?1 AND NOT skipped
             AND dispatch IN (SELECT id FROM dispatches WHERE card=?1 AND outcome='rejected')",
            [card],
        )?;
        Ok(())
    }

    pub fn include_order(&self, dispatch: i64, card: &str, ticket: &str) -> Result<()> {
        let changed = self.0.execute(
            "UPDATE order_notices SET dispatch=?1 WHERE card=?2 AND ticket=?3 AND NOT skipped
             AND dispatch IS NULL
             AND EXISTS(SELECT 1 FROM dispatches WHERE id=?1 AND card=?2 AND outcome='unknown')",
            params![dispatch, card, ticket],
        )?;
        if changed != 1 {
            return Err("Задание по сроку уже передано.".into());
        }
        Ok(())
    }

    pub fn begin_order_file(
        &self,
        card: &str,
        ticket: &str,
        recipient: &str,
        at: &str,
    ) -> Result<Option<i64>> {
        let changed = self.0.execute(
            "INSERT INTO order_calls(card,ticket,dispatch,attempted_at)
             SELECT n.card,n.ticket,n.dispatch,?3 FROM order_notices n
             JOIN dispatches d ON n.dispatch=d.id
             WHERE n.card=?1 AND n.ticket=?2 AND NOT n.skipped AND d.outcome='accepted'
             AND d.recipient=?4
             AND NOT EXISTS(SELECT 1 FROM order_calls f
                 WHERE f.card=n.card AND f.ticket=n.ticket AND f.outcome!='rejected')",
            params![card, ticket, at, recipient],
        )?;
        Ok((changed == 1).then(|| self.0.last_insert_rowid()))
    }

    pub fn order_file_reply(self, call: i64, outcome: Outcome) -> Result<()> {
        let changed = self.0.execute(
            "UPDATE order_calls SET outcome=?2 WHERE id=?1 AND outcome='unknown'",
            params![call, outcome.value()],
        )?;
        if changed != 1 {
            return Err("Ответ уже учтён или попытка не найдена".into());
        }
        self.finish()
    }
}

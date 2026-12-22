//! Одно правило для вложения в сводку и отдельной передачи по заданию.
use super::Result;
use chrono::{DateTime, Utc};
use legalflow_hearings::Hearing;
use legalflow_matching::History;
use legalflow_storage::{Attempt, Outcome};

pub fn previous(
    attempts: &[Attempt],
    read: impl FnOnce(i64) -> Result<History>,
) -> Result<Option<History>> {
    attempts
        .iter()
        .rev()
        .find(|a| matches!(a.file, Some(Outcome::Accepted | Outcome::Unknown)))
        .map(|a| read(a.job))
        .transpose()
}

/// После уточнения сверки и при первой сводке нужен файл для ещё
/// не выданного времени либо нового назначения после отмены.
pub fn due(
    hearing: &Hearing,
    attempts: &[Attempt],
    now: DateTime<Utc>,
    read: impl FnOnce(i64) -> Result<History>,
) -> Result<bool> {
    let Some(slot) = hearing.calendar_slot(now) else {
        return Ok(false);
    };
    let Some(previous) = previous(attempts, read)? else {
        return Ok(true);
    };
    Ok(changed(hearing, previous.hearing(), slot.start, now))
}

pub(super) fn changed(
    hearing: &Hearing,
    old: &Hearing,
    start: DateTime<Utc>,
    now: DateTime<Utc>,
) -> bool {
    old.upcoming(now).is_none_or(|s| s.start != start)
        || hearing.cancelled_after(old.current_order())
}

pub fn label(
    hearing: &Hearing,
    attempts: &[Attempt],
    now: DateTime<Utc>,
    read: impl FnOnce(i64) -> Result<History>,
) -> Result<Option<String>> {
    if hearing.resolved_by_act() && !due(hearing, attempts, now, read)? {
        return Ok(None);
    }
    Ok(hearing.calendar_slot(now).map(|s| s.label()))
}

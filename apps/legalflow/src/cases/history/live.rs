//! Неизменная строка сайта и меняющаяся оценка связи с заседанием.
use super::{Entry, Event, Result, Seen};
use chrono::{DateTime, Utc};
use std::collections::BTreeMap;

// Сопоставляем цепочки по уже сохранённым актам. Появление ранее
// неизвестного первого акта не должно заменить UID в календаре.
pub(super) fn align(saved: &mut [Seen], rows: &mut [Event]) -> Result<()> {
    let mut keys = BTreeMap::new();
    let mut reverse = BTreeMap::new();
    for (seen, row) in saved.iter().zip(rows.iter()) {
        let old = &seen.event;
        if let (Some(a), Some(b)) = (&old.hearing, &row.hearing) {
            if old.id != row.id
                || a.fingerprint.is_none()
                || a.fingerprint != b.fingerprint
                || a.order != b.order
                || keys.insert(b.id.clone(), &a.id).is_some_and(|k| k != &a.id)
                || reverse.insert(&a.id, &b.id).is_some_and(|k| k != &b.id)
            {
                return Err("Требуется сверка связи заседаний КАД".into());
            }
        }
    }
    for row in rows.iter_mut() {
        if let Some(h) = &mut row.hearing
            && let Some(key) = keys.get(&h.id)
        {
            h.id.clone_from(key);
        }
    }
    for (seen, row) in saved.iter_mut().zip(rows.iter()) {
        if let (Some(old), Some(new)) = (&mut seen.event.hearing, &row.hearing) {
            old.note.clone_from(&new.note);
            old.decision.clone_from(&new.decision);
        }
    }
    Ok(())
}

// Предыдущие оценки остаются в журнале. Новый вывод о той же строке
// добавляем в момент повторного чтения, не меняя время первого получения.
pub(super) fn assessments(
    mut previous: Vec<Entry>,
    current: Vec<Entry>,
    at: DateTime<Utc>,
) -> Result<Vec<Entry>> {
    let mut latest = BTreeMap::new();
    for entry in &previous {
        let Entry::Sourced(record) = entry else {
            return Err("Неизвестная запись КАД".into());
        };
        latest.insert(&record.record_id, record);
    }
    let mut added = Vec::new();
    for entry in current {
        let Entry::Sourced(mut record) = entry else {
            return Err("Неизвестная оценка КАД".into());
        };
        if let Some(old) = latest.remove(&record.record_id) {
            if record.act == old.act && record.decision == old.decision {
                continue;
            }
            record.received_at = at;
        }
        added.push(Entry::Sourced(record));
    }
    if !latest.is_empty() {
        return Err("Потеряна запись КАД".into());
    }
    previous.extend(added);
    Ok(previous)
}

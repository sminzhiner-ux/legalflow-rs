//! Применение прав и снятие прежних заданий в одной транзакции.
use super::{Case, CaseSession, Policy, Result, State, Store};
use std::path::Path;

impl Policy {
    fn can_replace(&self, old: &Self) -> bool {
        self.owner == old.owner
            && self.since >= old.since
            && self.cases.iter().all(|(key, grant)| {
                let previous = old.cases.get(key);
                previous.is_none_or(|prior| grant.since >= prior.since)
            })
    }

    pub(super) fn active(&self, link: &str, automatic: bool, at: i64) -> bool {
        self.since <= at
            && self.cases.get(link).is_none_or(|grant| grant.since <= at)
            && self.allows(link, automatic)
    }
}

// Приём может завершиться до первого опроса чата. Задание за период
// без подписки не должно дожидаться начала действия нового разрешения.
pub(in crate::cases) fn may_queue(tx: &CaseSession<'_>, link: &str, at: i64) -> Result<bool> {
    let saved = State::load(tx)?;
    Ok(saved.policy.is_none_or(|p| p.active(link, true, at)))
}

pub(in crate::cases) fn reserve(db: &mut Store, path: &Path, mock: bool) -> Result<()> {
    let current = Policy::read(path).ok();
    let tx = db.case_session()?;
    let first = tx.telegram()?.is_none();
    let mut state = if first {
        State {
            mock,
            ..State::default()
        }
    } else {
        State::load(&tx)?
    };
    if state.mock != mock {
        return Err("Используйте отдельную базу для проверки Telegram.".into());
    }
    // Первый обход КАД и почты идёт до пробуждения потока чата.
    // Снимаем задания прошлого периода до приёма новых. Недоступный
    // или чужой файл не заменяет последнюю подтверждённую политику.
    if let Some(policy) = current {
        let saved = state.policy.as_ref();
        if saved.is_none_or(|old| policy != *old && policy.can_replace(old)) {
            return state.synchronize(tx, &policy);
        }
    }
    if first {
        return state.save(tx);
    }
    Ok(())
}

impl State {
    pub(super) fn synchronize(&mut self, tx: CaseSession<'_>, policy: &Policy) -> Result<()> {
        if let Some(old) = &self.policy {
            if !policy.can_replace(old) {
                return Err("Сверьте привязку владельца.".into());
            }
            let changed = |link: &str| {
                !policy.allows(link, false)
                    || link.is_empty() && old.cases != policy.cases
                    || !old.bound()
                    || old.since != policy.since
                    || old.cases.get(link).map(|g| g.since)
                        != policy.cases.get(link).map(|g| g.since)
            };
            self.buttons.retain(|_, task| !changed(&task.link));
            self.prompts.retain(|_, task| !changed(&task.link));
            self.waiting.retain(|_, task| !changed(&task.link));
            if self.pending.as_ref().is_some_and(|t| changed(&t.link)) {
                self.pending = None;
            }
        }
        for link in tx.keys()? {
            if policy.allows(&link, true)
                && self.policy.as_ref().is_none_or(|old| {
                    old.allows(&link, true)
                        && old.since == policy.since
                        && old.cases.get(&link) == policy.cases.get(&link)
                })
            {
                continue;
            }
            for notice in tx.notices(&link)? {
                tx.dismiss(notice.id)?;
            }
            if let Some(mut case) = Case::read(&tx, &link)? {
                if case.profile.link() != link {
                    return Err("Сверьте ключ сохранённого производства.".into());
                }
                let changed = case.retire_updates(&tx)?;
                if changed {
                    case.put(&tx)?;
                }
            }
            tx.skip_files(&link)?;
        }
        self.policy = Some(policy.clone());
        self.save(tx)
    }
}

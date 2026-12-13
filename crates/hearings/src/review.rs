//! Сверка времени одного уже сопоставленного акта.
use super::{Change, Decision, Evidence, Fact, Hearing, Slot, Source, Status, valid_text};
use chrono::{DateTime, NaiveDateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Edit {
    pub act_id: String,
    pub author: String,
    pub edited_at: DateTime<Utc>,
    pub action: Action,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Select { source: Source },
    Manual { local: NaiveDateTime },
    Undo {},
    Automatic {},
}

pub struct Revision {
    pub edit: Edit,
    pub before: Option<Slot>,
    pub after: Option<Slot>,
    pub variants: Vec<(Source, Slot)>,
}

pub(super) struct Choice {
    pub slot: Slot,
    reviewed: BTreeSet<(Source, DateTime<Utc>)>,
}

impl Choice {
    pub fn accepts(&self, source: Source, slot: &Slot) -> bool {
        self.slot.start == slot.start || self.reviewed.contains(&(source, slot.start))
    }
}

impl Evidence {
    fn choose(&self, action: Action, variants: &[(Source, Slot)]) -> Result<Choice, &'static str> {
        let Some((_, first)) = variants.first() else {
            return Err("Сначала проверьте основание и часовой пояс");
        };
        let slot = match action {
            Action::Select { source } => {
                let mut found = variants.iter().filter(|(s, _)| *s == source);
                let (_, slot) = found.next().ok_or("Нет времени из выбранного источника")?;
                if found.any(|(_, other)| other.start != slot.start) {
                    return Err("Источник не даёт единственного времени");
                }
                slot.clone()
            }
            Action::Manual { local } => {
                let decision = Decision::Scheduled {
                    local,
                    zone: first.zone.clone(),
                    room: None,
                };
                let Fact::Scheduled(slot) = decision.resolve()? else {
                    return Err("Проверьте местное время суда");
                };
                slot
            }
            _ => unreachable!(),
        };
        let reviewed = variants.iter().map(|(s, slot)| (*s, slot.start)).collect();
        let mut choice = Choice { slot, reviewed };
        // Исправляем только дату и время. Противоречия в зале или поясе остаются.
        let Status::Scheduled(resolved) = self.combined(Some(&choice)) else {
            return Err("Проверьте основание, зал и часовой пояс суда");
        };
        choice.slot = resolved;
        Ok(choice)
    }

    fn revise(&mut self, action: Action, variants: &[(Source, Slot)]) -> Result<(), &'static str> {
        match action {
            Action::Select { .. } | Action::Manual { .. } => {
                self.choices.push(self.choose(action, variants)?);
            }
            _ if self.choices.is_empty() => return Err("Нет действующей правки"),
            Action::Undo {} => {
                self.choices.pop();
            }
            Action::Automatic {} => self.choices.clear(),
        }
        Ok(())
    }
}

impl Hearing {
    fn revision_value(&self, status: &Status) -> Option<Slot> {
        match status {
            Status::Scheduled(slot) => Some(slot.clone()),
            _ => self.selected().cloned(),
        }
    }

    pub fn selected(&self) -> Option<&Slot> {
        Some(&self.orders.last_key_value()?.1.choices.last()?.slot)
    }

    pub fn revisions(&self) -> &[Revision] {
        &self.revisions
    }

    /// Порядок подтверждён сценарием сопоставления по ключу акта.
    pub fn revise(&mut self, order: u32, edit: Edit) -> Result<Option<Change>, &'static str> {
        if self.revisions.iter().any(|r| r.edit == edit) {
            return Ok(None);
        }
        if !valid_text(&edit.author) || !valid_text(&edit.act_id) {
            return Err("Укажите автора правки и акт");
        }
        if self.orders.keys().next_back() != Some(&order) {
            return Err("Правка не относится к действующему акту");
        }
        let variants: Vec<_> = self
            .current_facts()
            .filter_map(|(fact, _, source)| match fact {
                Fact::Scheduled(slot) => Some((source, slot.clone())),
                _ => None,
            })
            .collect();
        let before = self.status();
        let previous = self.revision_value(&before);
        self.orders
            .get_mut(&order)
            .unwrap()
            .revise(edit.action, &variants)?;
        let after = self.status();
        let changed = before != after;
        if changed {
            self.sequence = self.sequence.saturating_add(1);
        }
        self.revisions.push(Revision {
            edit,
            before: previous,
            after: self.revision_value(&after),
            variants,
        });
        Ok(changed.then_some(Change { before, after }))
    }
}

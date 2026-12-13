//! Сверка времени одного уже сопоставленного акта.
use super::{
    Change, Decision, Evidence, Fact, Hearing, MAX_ORDER, Slot, Source, Status, valid_text,
};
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
    pub change: Change,
    pub variants: Vec<(Source, Slot)>,
}

pub(super) struct Choice {
    pub start: DateTime<Utc>,
    reviewed: BTreeSet<DateTime<Utc>>,
}

impl Choice {
    pub fn accepts(&self, slot: &Slot) -> bool {
        self.start == slot.start || self.reviewed.contains(&slot.start)
    }
}

impl Evidence {
    fn choose(&self, action: Action) -> Result<Choice, &'static str> {
        let mut reviewed = BTreeSet::new();
        let mut selected = BTreeSet::new();
        let mut zone = None;
        for (fact, origins) in &self.facts {
            let Fact::Scheduled(slot) = fact else {
                return Err("Сначала проверьте основание и часовой пояс");
            };
            reviewed.insert(slot.start);
            zone = Some(&slot.zone);
            if let Action::Select { source } = action
                && origins.iter().any(|(_, s)| *s == source)
            {
                selected.insert(slot.start);
            }
        }
        if reviewed.len() < 2 {
            return Err("Нет разных дат или времени для сверки");
        }
        let start = match action {
            Action::Select { .. } if selected.len() == 1 => selected.pop_first().unwrap(),
            Action::Select { .. } => return Err("Источник не даёт единственного времени"),
            Action::Manual { local } => {
                let decision = Decision::Scheduled {
                    local,
                    zone: zone.unwrap().clone(),
                    room: None,
                };
                let Fact::Scheduled(slot) = decision.resolve()? else {
                    return Err("Проверьте местное время суда");
                };
                slot.start
            }
            _ => unreachable!(),
        };
        let choice = Choice { start, reviewed };
        // Исправляем только дату и время. Противоречия в зале или поясе остаются.
        if !matches!(self.combined(Some(&choice)), Status::Scheduled(_)) {
            return Err("Проверьте зал и часовой пояс суда");
        }
        Ok(choice)
    }

    fn revise(&mut self, action: Action) -> Result<(), &'static str> {
        match action {
            Action::Select { .. } | Action::Manual { .. } => {
                self.choices.push(self.choose(action)?);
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
        if self.sequence >= MAX_ORDER {
            return Err("Исчерпаны номера версий календаря");
        }
        let variants = self
            .current_facts()
            .filter_map(|(fact, _, source)| match fact {
                Fact::Scheduled(slot) => Some((source, slot.clone())),
                _ => None,
            })
            .collect();
        let before = self.status();
        self.orders.get_mut(&order).unwrap().revise(edit.action)?;
        let after = self.status();
        let changed = before != after;
        if changed {
            self.sequence += 1;
        }
        let change = Change { before, after };
        self.revisions.push(Revision {
            edit,
            change: change.clone(),
            variants,
        });
        Ok(changed.then_some(change))
    }
}

//! Поручения привязаны к оригиналу и делу. Они не создают заседаний.
use super::{Case, text::rows};
use chrono::{DateTime, FixedOffset, Utc};
use legalflow_matching::pdf::{Document, Instruction};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

#[derive(Serialize)]
pub(in crate::cases) struct Order {
    pub key: String,
    pub event: String,
    pub basis: String,
    pub path: Option<PathBuf>,
    pub proceeding: Option<String>,
    pub party: Option<String>,
    pub ours: bool,
    pub active: bool,
    pub hidden: bool,
    #[serde(flatten)]
    pub source: Instruction,
}

fn normalized(action: &str) -> String {
    action.to_lowercase().replace('ё', "е")
}

fn brief(text: &str) -> String {
    let mut label: String = text.chars().take(160).collect();
    if label.len() < text.len() {
        label.push('…');
    }
    label
}

impl Order {
    pub fn personal(&self) -> bool {
        self.active && self.ours && self.party.is_some()
    }

    pub fn visible(&self) -> bool {
        self.ours && self.active && !self.hidden
    }

    pub fn repeats(&self, action: &str, due: &str) -> bool {
        self.ours
            && normalized(&self.source.action) == normalized(action)
            && self.source.day.is_some_and(|day| {
                let date = day.format("%d.%m.%Y").to_string();
                due == date || due == format!("до {date}") || due == format!("не позднее {date}")
            })
    }

    pub fn in_plan(&self, orders: &[Self]) -> String {
        let mut label = self.label();
        if let Some((role, action)) = &self.source.prerequisite {
            let mut related = orders.iter().filter(|other| {
                other.event == self.event
                    && !other.ours
                    && other.source.role == *role
                    && other.source.day.is_some()
                    && other.source.provides.as_ref().is_some_and(|(kind, to)| {
                        kind == action && to.as_ref().is_none_or(|role| *role == self.source.role)
                    })
            });
            if let Some(other) = related.next()
                && related.next().is_none()
            {
                label.push_str(&format!(
                    "\nЖдём документ · {}. Эта дата не начинает отсчёт.",
                    other.label()
                ));
            }
        }
        label
    }

    pub fn label(&self) -> String {
        let s = &self.source;
        let due = if let Some(reason) = &s.reason {
            format!("на сверку · {reason}")
        } else if let Some(day) = s.day {
            day.format("%d.%m.%Y").to_string()
        } else if let Some(condition) = &s.condition {
            format!("{} · ждём подтверждения получения", brief(condition))
        } else {
            "сверьте дату".to_owned()
        };
        format!(
            "{} · {} · {due} · {} · стр. {}",
            s.role,
            brief(&s.action),
            brief(&self.basis),
            s.page
        )
    }
}

impl Case {
    pub(in crate::cases) fn orders(&self, now: DateTime<Utc>) -> Vec<Order> {
        self.collect_orders(Some(now))
    }

    // Только для сверки сохранённых назначений. Более позднее открытие
    // копии само по себе не закрывает передачу. Для выдачи нужен orders(now).
    pub(in crate::cases) fn recorded_orders(&self) -> Vec<Order> {
        self.collect_orders(None)
    }

    fn collect_orders(&self, at: Option<DateTime<Utc>>) -> Vec<Order> {
        let clock = at.map(|now| {
            let today = now
                .with_timezone(&FixedOffset::east_opt(10800).unwrap())
                .date_naive();
            (now, today)
        });
        let key = self.profile.key();
        let section = self.archive.section(&self.profile.proceeding_id);
        let owners = self.archive.pdf_owners();
        let mut variants = BTreeMap::<_, BTreeSet<_>>::new();
        for doc in &self.archive.entries {
            if let Some(file) = &doc.file {
                variants.entry(&doc.event).or_default().insert(&file.sha256);
            }
        }

        let mut result = BTreeMap::<String, Order>::new();
        for doc in &self.archive.entries {
            let (Some(pdf), Some(file), Some(received_at)) = (&doc.pdf, &doc.file, doc.received_at)
            else {
                continue;
            };
            if pdf.text.instructions.is_empty() {
                continue;
            }
            let input = Document {
                case_key: &key,
                section,
                stage: &self.profile.stage,
                event: &doc.event,
                digest: &file.sha256,
                events: &owners[&file.sha256],
                received_at,
            };
            let records = rows(&self.kad, &self.mail, &doc.event);
            let problem = if pdf.old_orders() {
                Some("Поручение ждёт повторного чтения оригинала.")
            } else if doc.error.is_some() || variants[&doc.event].len() != 1 {
                Some("Сверьте версии оригинала.")
            } else {
                input
                    .verify_instruction(
                        &pdf.text,
                        &records,
                        &self.profile.number,
                        &self.profile.court,
                    )
                    .err()
            };
            let mut dates = BTreeMap::<_, BTreeSet<_>>::new();
            for line in &pdf.text.instructions {
                if let Some(day) = line.day {
                    dates
                        .entry((&line.role, normalized(&line.action)))
                        .or_default()
                        .insert(day);
                }
            }
            for (index, line) in pdf.text.instructions.iter().enumerate() {
                let mut source = line.clone();
                let parties: Vec<_> = self
                    .profile
                    .parties
                    .iter()
                    .filter(|p| p.role.to_lowercase() == source.role)
                    .collect();
                let party = match parties.as_slice() {
                    [one] => Some(one.id.clone()),
                    _ => {
                        source.reason = Some("Сверьте адресата распоряжения.".into());
                        None
                    }
                };
                let item = format!("{}.{index}", file.sha256);
                if let Some(reason) = problem {
                    source.reason = Some(reason.into());
                } else if dates
                    .get(&(&line.role, normalized(&line.action)))
                    .is_some_and(|days| days.len() > 1)
                {
                    source.reason = Some("В акте указаны разные даты одного действия.".into());
                }
                if source.reason.is_some() || source.condition.is_some() {
                    source.day = None;
                }
                let order = Order {
                    hidden: self.hidden(&item),
                    key: item.clone(),
                    event: doc.event.clone(),
                    basis: doc.title.clone(),
                    path: doc.error.is_none().then(|| file.path.clone()),
                    proceeding: problem.is_none().then(|| key.clone()),
                    party: party.filter(|_| problem.is_none()),
                    ours: problem.is_none() && parties.iter().any(|p| p.id == self.client),
                    active: problem.is_none()
                        && clock.is_none_or(|(now, today)| {
                            received_at <= now && source.day.is_none_or(|day| day >= today)
                        }),
                    source,
                };
                // Если одна из двух копий пропала, используем проверенную.
                if result
                    .get(&item)
                    .is_none_or(|saved| saved.path.is_none() && order.path.is_some())
                {
                    result.insert(item, order);
                }
            }
        }
        let mut orders: Vec<_> = result.into_values().collect();
        orders.sort_by_key(|d| d.source.day);
        orders
    }
}

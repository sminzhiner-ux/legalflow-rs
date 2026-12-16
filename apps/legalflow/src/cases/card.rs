//! Реквизиты производства и выбор представляемой стороны.
use super::{Case, Result};
use legalflow_hearings::Identity;
use legalflow_kad::CARD;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

// Запрос подтверждения может прийти вместо реквизитов производства.
pub(super) fn matches(raw: &serde_json::Value, query: &str) -> bool {
    let Some(key) = query.strip_prefix(CARD) else {
        return raw["number"] == query;
    };
    let ids = ["case_id", "proceeding_id", "court_id"];
    key.split('.')
        .map(Some)
        .eq(ids.map(|field| raw[field].as_str()))
}

#[derive(Clone, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(deny_unknown_fields)]
pub(super) struct Party {
    pub id: String,
    pub name: String,
    pub(super) role: String,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Deadline {
    pub party: String,
    pub action: String,
    pub due: String,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Profile {
    case_id: String,
    pub(super) proceeding_id: String,
    court_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    source_url: Option<String>,
    pub number: String,
    pub court: String,
    pub stage: String,
    pub title: String,
    pub parties: Vec<Party>,
    pub deadlines: Vec<Deadline>,
}

pub(super) fn valid_number(query: &str) -> bool {
    query.contains('/')
        && query
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '-' | '/'))
}

pub(super) fn valid_link(query: &str) -> bool {
    legalflow_kad::key(query).is_some()
}

impl Profile {
    pub fn key(&self) -> String {
        format!("{}.{}.{}", self.case_id, self.proceeding_id, self.court_id)
    }

    pub fn link(&self) -> String {
        format!("{CARD}{}", self.key())
    }

    pub fn court_link(&self) -> String {
        self.source_url.clone().unwrap_or_else(|| self.link())
    }

    pub fn validate(&self) -> Result<()> {
        let mut ids = BTreeSet::new();
        if let Some(url) = self.source_url.as_deref()
            && legalflow_kad::public_id(url) != Some(self.case_id.as_str())
        {
            return Err("Проверьте адрес карточки КАД".into());
        }
        if !valid_link(&self.link())
            || self.parties.is_empty()
            || self.parties.iter().any(|p| {
                p.id.trim().is_empty()
                    || p.name.trim().is_empty()
                    || p.role.trim().is_empty()
                    || !ids.insert(&p.id)
            })
            || self.court.trim().is_empty()
            || !valid_number(&self.number)
        {
            return Err("Недостаточно сведений для выбора дела".into());
        }
        Ok(())
    }

    pub fn same_case(&self, other: &Self) -> bool {
        self.key() == other.key()
            && self.number == other.number
            && self.court == other.court
            && self.parties.iter().collect::<BTreeSet<_>>()
                == other.parties.iter().collect::<BTreeSet<_>>()
    }

    pub fn identity(&self, session: &str) -> Identity {
        Identity {
            case_id: self.case_id.clone(),
            proceeding_id: self.proceeding_id.clone(),
            court_id: self.court_id.clone(),
            hearing_id: session.into(),
            number: self.number.clone(),
            court: self.court.clone(),
        }
    }

    pub fn suggest(&self, known: &[String]) -> Option<&Party> {
        let mut matches = self.parties.iter().filter(|p| known.contains(&p.id));
        let first = matches.next()?;
        matches.next().is_none().then_some(first)
    }
}

impl Case {
    pub fn parties(&self) -> String {
        self.profile
            .parties
            .iter()
            .map(|p| {
                let label = if p.id == self.client {
                    "Наш клиент "
                } else {
                    ""
                };
                format!("{label}{} ({})", p.name, p.role)
            })
            .collect::<Vec<_>>()
            .join(" - ")
    }

    pub fn heading(&self) -> String {
        self.heading_for(&self.profile.stage, &self.profile.court)
    }

    pub(super) fn heading_for(&self, stage: &str, court: &str) -> String {
        let p = &self.profile;
        format!(
            "{} · {}\n{}\n{} · {}\n{}",
            p.number,
            p.title,
            self.parties(),
            stage,
            court,
            p.court_link()
        )
    }
}

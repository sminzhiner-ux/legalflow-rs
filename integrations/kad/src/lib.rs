//! Два источника КАД. Только явно выбранный режим live может обратиться к сайту.
mod browser;
#[cfg(unix)]
pub mod isolated;
pub mod live;
pub mod pdf;

use serde_json::Value;
use std::collections::BTreeSet;
use std::path::Path;

pub const CARD: &str = "https://kad.arbitr.ru/Card/";
pub const BY_NUMBER: &str = "https://kad.arbitr.ru/Card?number=";

#[derive(Clone, Debug)]
pub enum Failure {
    Confirmation(Restriction),
    Unavailable(&'static str),
}

#[derive(Clone, Debug)]
pub struct Restriction {
    pub profile: Option<Box<Value>>,
    pub stage: &'static str,
    pub reason: &'static str,
    pub temporary: bool,
    pub retry_seconds: Option<i64>,
}

impl Restriction {
    pub fn challenge(stage: &'static str) -> Self {
        Self {
            profile: None,
            stage,
            reason: "КАД запросил подтверждение",
            temporary: false,
            retry_seconds: None,
        }
    }
}

const UNKNOWN: Failure = Failure::Unavailable("страница КАД не распознана");

fn uuid(id: &str) -> bool {
    id.split('-').map(str::len).eq([8, 4, 4, 4, 12])
        && id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')
}

pub fn public_id(link: &str) -> Option<&str> {
    link.strip_prefix(CARD).filter(|id| uuid(id))
}

pub fn key(link: &str) -> Option<&str> {
    let key = link.strip_prefix(CARD)?;
    let mut parts = key.split('.');
    let valid = parts.clone().count() == 3
        && parts.all(|id| {
            !id.is_empty()
                && id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        });
    valid.then_some(key)
}

fn page(dir: &Path, name: &str) -> Result<Value, Failure> {
    let result = browser::extract(dir, name)?;
    if result["challenge"] == true {
        return Err(Failure::Confirmation(Restriction::challenge("карточка")));
    }
    Ok(result)
}

fn identify(card: &mut Value) -> Result<String, Failure> {
    let link = card
        .as_object_mut()
        .and_then(|p| p.remove("link"))
        .ok_or(UNKNOWN)?;
    let href = link.as_str().ok_or(UNKNOWN)?;
    let link = if let Some(id) = public_id(href) {
        // Связь с производством задана отдельно. Один номер дела её не заменяет.
        let binding = card.as_object_mut().and_then(|p| p.remove("binding"));
        let value = binding.as_ref().and_then(Value::as_str).ok_or(UNKNOWN)?;
        if value.split('.').next() != Some(id) {
            return Err(UNKNOWN);
        }
        card["source_url"] = Value::from(href);
        format!("{CARD}{value}")
    } else if card.get("binding").is_some() {
        return Err(UNKNOWN);
    } else {
        href.to_owned()
    };
    let ids = key(&link).ok_or(UNKNOWN)?.split('.');
    for (name, value) in ["case_id", "proceeding_id", "court_id"]
        .into_iter()
        .zip(ids)
    {
        card[name] = Value::from(value);
    }
    Ok(link)
}

pub fn read_card(dir: &Path, link: &str) -> Result<Value, Failure> {
    let public = public_id(link);
    let selection = public.or_else(|| key(link)).ok_or(UNKNOWN)?;
    let mut name = format!("{selection}.html");
    // Прежние составные ссылки продолжают открывать собственный файл.
    if let Some((id, _)) = selection.split_once('.')
        && uuid(id)
        && matches!(dir.join(&name).try_exists(), Ok(false))
    {
        name = format!("{id}.html");
    }
    let mut result = page(dir, &name)?;
    let mut card = result.get_mut("card").ok_or(UNKNOWN)?.take();
    let exact = card["link"] == link;
    let resolved = identify(&mut card)?;
    if (public.is_some() && !exact) || (public.is_none() && resolved != link) {
        return Err(UNKNOWN);
    }
    Ok(card)
}

pub fn search(dir: &Path, number: &str) -> Result<Vec<Value>, Failure> {
    let mut result = page(dir, "search.html")?;
    let rows = result
        .get_mut("results")
        .and_then(Value::as_array_mut)
        .ok_or(UNKNOWN)?;
    let mut matches = Vec::new();
    let mut links = BTreeSet::new();
    for card in rows {
        if !links.insert(identify(card)?) {
            return Err(UNKNOWN);
        }
        if card["number"] == number {
            matches.push(card.take());
        }
    }
    Ok(matches)
}

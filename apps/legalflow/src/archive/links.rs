//! Решение юриста относится к записи конкретного дела и содержимому файла.
//! Путь берём из последней сверки только для той же редакции.
use super::history::{Case, Catalog};
use super::{Original, inventory, key, reconcile};
use legalflow_storage::archive;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::Path;

type Result<T> = std::result::Result<T, &'static str>;
const SETTINGS: &str = "Сверьте пути и индекс созданного архива.";
const REQUEST: &str = "Сверьте бланк, клиента, номера записей и производство.";
const VERSION: &str = "Редакция недоступна. Сверьте документ и историю дела.";
const CONFLICT: &str = "Номер решения уже занят. Для нового действия нужен свой номер.";
const RETRY: &str = "Решение не подтверждено. Проверьте опись и повторите прежний бланк.";

#[derive(Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Action {
    Link,
    Unlink,
}

#[derive(Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(super) struct Request {
    request: String,
    action: Action,
    client: String,
    pub document: u64,
    pub sha256: String,
    pub source_case: u64,
    pub target_case: u64,
    pub proceeding: String,
}

#[derive(Deserialize, Serialize)]
pub(super) struct Change {
    at: String,
    decision: Request,
}

#[derive(Serialize)]
pub(super) struct View<'a> {
    pub decision: &'a Request,
    pub state: &'static str,
    pub current: Option<&'a Original>,
}

type Identity<'a> = (u64, u64, u64, &'a str, String);

fn clean(s: &str) -> bool {
    s.trim() == s && !s.is_empty() && s.len() <= 500 && !s.chars().any(char::is_control)
}

fn confirmed<'a>(catalog: &'a Catalog, id: u64, client: &str) -> Option<&'a Case> {
    if !catalog.managed.as_ref()?.confirmed.contains(&id) {
        return None;
    }
    catalog
        .cases
        .iter()
        .find(|c| c.id == id && c.client == client)
}

fn available(case: &Case) -> bool {
    !case.duplicate_code && case.missing_since.is_none()
}

impl Request {
    fn load(root: &Path, file: &Path) -> Result<Self> {
        let bytes = inventory::settings(root, file).map_err(|_| REQUEST)?;
        let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
        let command: Self = serde_json::from_slice(bytes).map_err(|_| REQUEST)?;
        if !clean(&command.request) || !clean(&command.client) || !clean(&command.proceeding) {
            return Err(REQUEST);
        }
        Ok(command)
    }

    fn identity(&self) -> Identity<'_> {
        let name = self
            .proceeding
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        (
            self.source_case,
            self.target_case,
            self.document,
            &self.sha256,
            key(&name),
        )
    }

    fn resolve<'a>(&'a self, catalog: &'a Catalog) -> View<'a> {
        let waiting = |state| View {
            decision: self,
            state,
            current: None,
        };
        if !confirmed(catalog, self.target_case, &self.client).is_some_and(available) {
            return waiting("check_target");
        }
        let Some(source) =
            confirmed(catalog, self.source_case, &self.client).filter(|c| available(c))
        else {
            return waiting("check_source");
        };
        let Some((_, file)) = source.available().find(|(id, _)| *id == self.document) else {
            return waiting("file_missing");
        };
        if file.sha256 != self.sha256 {
            return waiting("other_version");
        }
        if catalog.receipts.iter().any(|r| r.awaiting(source.id, file)) {
            return waiting("check_source");
        }
        View {
            decision: self,
            state: "available",
            current: Some(file),
        }
    }
}

fn effective(catalog: &Catalog) -> BTreeMap<Identity<'_>, &Request> {
    let mut links = BTreeMap::new();
    for item in &catalog.link_history {
        let decision = &item.decision;
        match decision.action {
            Action::Link => {
                links.insert(decision.identity(), decision);
            }
            Action::Unlink => {
                links.remove(&decision.identity());
            }
        }
    }
    links
}

pub(super) fn active(catalog: &Catalog) -> Vec<View<'_>> {
    effective(catalog)
        .into_values()
        .map(|r| r.resolve(catalog))
        .collect()
}

fn apply(catalog: &mut Catalog, command: Request) -> Result<bool> {
    if let Some(old) = catalog
        .link_history
        .iter()
        .find(|c| c.decision.request == command.request)
    {
        return if old.decision == command {
            Ok(false)
        } else {
            Err(CONFLICT)
        };
    }
    let exists = effective(catalog).contains_key(&command.identity());
    match command.action {
        Action::Link if command.resolve(catalog).current.is_none() => return Err(VERSION),
        Action::Link if exists => return Err("Связь уже действует. Сверьте список."),
        Action::Unlink if !exists => return Err("Связь не найдена. Сверьте список."),
        _ => {}
    }
    confirmed(catalog, command.source_case, &command.client).ok_or(REQUEST)?;
    confirmed(catalog, command.target_case, &command.client).ok_or(REQUEST)?;
    catalog.link_history.push(Change {
        at: reconcile::now(),
        decision: command,
    });
    Ok(true)
}

pub(super) fn run(args: &[OsString]) -> Result<Vec<u8>> {
    let [_, root, source, db, index, extra @ ..] = args else {
        return Err(SETTINGS);
    };
    if db != "--db" {
        return Err(SETTINGS);
    }
    let root = inventory::root(root.as_ref()).map_err(|_| SETTINGS)?;
    let index = inventory::index_path(Some(&root), index.as_ref(), false).map_err(|_| SETTINGS)?;
    let previous = archive::load(&index).map_err(|_| SETTINGS)?;
    let mut catalog = reconcile::decode(&previous.state)?;
    reconcile::refresh_managed(&mut catalog, &root, source.as_ref(), &index)?;
    let outcome = match extra {
        [] => "view",
        [flag, file] if flag == "--apply" => {
            let command = Request::load(&root, file.as_ref())?;
            if apply(&mut catalog, command)? {
                "saved"
            } else {
                "already_recorded"
            }
        }
        _ => return Err(REQUEST),
    };
    let output = serde_json::to_vec_pretty(&serde_json::json!({
        "state": outcome, "checked": catalog.checked, "links": active(&catalog),
        "history": catalog.link_history
    }))
    .map_err(|_| RETRY)?;
    if outcome == "saved" {
        let path = inventory::index_path(Some(&root), &index, false).map_err(|_| SETTINGS)?;
        let state = serde_json::to_string(&catalog).map_err(|_| RETRY)?;
        archive::replace(&path, &previous, &state).map_err(|_| RETRY)?;
    }
    Ok(output)
}

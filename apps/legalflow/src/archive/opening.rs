//! Открытие одного нового дела. Коды назначаются независимо для
//! каждого клиента и остаются занятыми после пропажи папки.
use super::history::Catalog;
use super::initialize::{case_name, label};
use super::{code, inventory, key, name, reconcile};
use legalflow_archive::creation::Location;
use legalflow_storage::archive::{self, Snapshot};
use serde::{Deserialize, Serialize};
use std::ffi::OsString;
use std::path::Path;

type Result<T> = std::result::Result<T, &'static str>;
const REQUEST: &str = "Проверьте поручение и выбранного клиента.";
const INDEX: &str = "Проверьте план, индекс и разрешённые папки.";
const EXISTS: &str = "Сверьте совпадающее поручение, код или название дела.";
const AGAIN: &str = "План изменился. Проверьте папки и вновь посмотрите предложение.";
const RETRY: &str = "Открытие не подтверждено. Проверьте папку и повторите прежнее поручение.";
const INBOX: &str = "00 Входящие";

#[derive(Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Form {
    request: String,
    client: String,
    title: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Order {
    form: Form,
    folder: String,
    approve: String,
    case_id: Option<u64>,
}

impl Order {
    pub fn pending(&self) -> bool {
        self.case_id.is_none()
    }

    fn answer(&self, state: &str, path: &str) -> Result<Vec<u8>> {
        serde_json::to_vec_pretty(&serde_json::json!({
            "state":state, "client":self.form.client, "request":self.form.request,
            "case_id":self.case_id, "code":code(path), "path":path,
            "inbox":format!("{path}/{INBOX}"), "approve":self.approve
        }))
        .map_err(|_| INDEX)
    }
}

fn read(root: &Path, input: &Path) -> Result<Form> {
    let bytes = inventory::settings(root, input).map_err(|_| REQUEST)?;
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
    let form: Form = serde_json::from_slice(bytes).map_err(|_| REQUEST)?;
    let id = &form.request;
    if id.is_empty() || id.len() > 240 || id.trim() != id || id.chars().any(char::is_control) {
        return Err(REQUEST);
    }
    Ok(form)
}

fn sequence(id: &str) -> Result<Option<u64>> {
    key(id)
        .strip_prefix("д-")
        .map(|number| number.parse::<u64>().map_err(|_| EXISTS))
        .transpose()
}

fn occupied(folder: &str, title: &str) -> Result<Option<u64>> {
    let id = code(folder);
    let subject = match &id {
        Some(prefix) => folder
            .trim_start()
            .strip_prefix(prefix.as_str())
            .ok_or(EXISTS)?,
        None => folder,
    };
    if label(subject) == title {
        return Err(EXISTS);
    }
    match id {
        Some(id) => sequence(&id),
        None => Ok(None),
    }
}

fn next_name(catalog: &Catalog, form: &Form) -> Result<String> {
    let seen = catalog
        .cases
        .iter()
        .filter(|c| c.client == form.client)
        .map(|c| name(&c.path));
    let reserved = catalog
        .openings
        .iter()
        .filter(|o| o.form.client == form.client)
        .map(|o| o.folder.as_str());
    let title = label(&form.title);
    let mut last = 0;
    for folder in seen.chain(reserved) {
        if let Some(number) = occupied(folder, &title)? {
            last = last.max(number);
        }
    }
    case_name(last.checked_add(1).ok_or(EXISTS)?, &form.title)
}

fn propose(catalog: &mut Catalog, parent: &Location, form: Form) -> Result<(usize, bool)> {
    let managed = catalog.managed.as_ref().ok_or(INDEX)?;
    if let Some((i, prior)) = catalog
        .openings
        .iter()
        .enumerate()
        .find(|(_, o)| o.form.request == form.request)
    {
        if prior.form != form {
            return Err(EXISTS);
        }
        if managed.approve_case(&(parent, &form, &prior.folder))? != prior.approve {
            return Err(AGAIN);
        }
        return Ok((i, false));
    }
    let folder = next_name(catalog, &form)?;
    parent
        .validate(&[folder.clone(), format!("{folder}/{INBOX}")])
        .map_err(|_| REQUEST)?;
    if !parent.vacant(&folder).map_err(|_| EXISTS)? {
        return Err(EXISTS);
    }
    let approve = managed.approve_case(&(parent, &form, &folder))?;
    catalog.openings.push(Order {
        form,
        folder,
        approve,
        case_id: None,
    });
    Ok((catalog.openings.len() - 1, true))
}

fn reserve(
    index: &Path,
    previous: Snapshot,
    catalog: &Catalog,
    parent: &Location,
) -> Result<Snapshot> {
    let order = catalog.openings.last().ok_or(INDEX)?;
    let revision = previous.revision.checked_add(1).ok_or(INDEX)?;
    let state = serde_json::to_string(catalog).map_err(|_| INDEX)?;
    archive::replace_when(index, &previous, &state, || {
        parent.vacant(&order.folder).unwrap_or(false)
    })
    .map_err(|_| AGAIN)?;
    Ok(Snapshot { revision, state })
}

fn check_number(catalog: &Catalog, order: &Order, path: &str) -> Result<String> {
    let assigned = code(&order.folder).ok_or(INDEX)?;
    let number = sequence(&assigned)?.ok_or(INDEX)?;
    let title = label(&order.form.title);
    for case in &catalog.cases {
        if case.client != order.form.client || case.path == path {
            continue;
        }
        if occupied(name(&case.path), &title)? == Some(number) {
            return Err(EXISTS);
        }
    }
    Ok(assigned)
}

fn confirm(
    index: &Path,
    saved: &Snapshot,
    catalog: &mut Catalog,
    i: usize,
    path: &str,
    folder: &Location,
    contents: &[String],
) -> Result<Vec<u8>> {
    let order = &catalog.openings[i];
    let assigned = check_number(catalog, order, path)?;
    let found = catalog.cases.iter().find(|c| c.path == path).ok_or(RETRY)?;
    if found.duplicate_code
        || found.missing_since.is_some()
        || found.code.as_deref() != Some(assigned.as_str())
        || found.client != order.form.client
    {
        return Err(RETRY);
    }
    let managed = catalog.managed.as_mut().ok_or(INDEX)?;
    if managed.confirmed.contains(&found.id) {
        return Err(RETRY);
    }
    managed.confirm_folder(found.id, folder)?;
    catalog.openings[i].case_id = Some(found.id);
    let state = serde_json::to_string(catalog).map_err(|_| RETRY)?;
    archive::replace_when(index, saved, &state, || {
        folder.complete(contents).unwrap_or(false) && check_inbox(catalog, folder).is_ok()
    })
    .map_err(|_| RETRY)?;
    catalog.openings[i].answer("opened", path)
}

fn check_inbox(catalog: &Catalog, folder: &Location) -> Result<()> {
    if let Some(existing) = Location::existing(&folder.path, INBOX).map_err(|_| RETRY)? {
        catalog.managed.as_ref().ok_or(INDEX)?.unbound(&existing)?;
    }
    Ok(())
}

pub(super) fn run(args: &[OsString]) -> Result<Vec<u8>> {
    let [_, root, source, db, index, input, tail @ ..] = args else {
        return Err(REQUEST);
    };
    let approval = match tail {
        [] => None,
        [opt, value] if opt == "--approve" => Some(value.to_str().ok_or(REQUEST)?),
        _ => return Err(REQUEST),
    };
    if db != "--db" {
        return Err(REQUEST);
    }
    let root = inventory::root(root.as_ref()).map_err(|_| INDEX)?;
    let index = inventory::index_path(Some(&root), index.as_ref(), false).map_err(|_| INDEX)?;
    let mut saved = archive::load(&index).map_err(|_| INDEX)?;
    let mut catalog = reconcile::decode(&saved.state)?;
    reconcile::refresh_managed(&mut catalog, &root, source.as_ref(), &index)?;
    let form = read(&root, input.as_ref())?;
    let area = catalog
        .areas
        .iter()
        .find(|a| a.client == form.client)
        .ok_or(REQUEST)?;
    let dir = area.path.clone();
    let parent = Location::open(&root.join(&dir)).map_err(|_| INDEX)?;
    let (i, new) = propose(&mut catalog, &parent, form)?;
    let order = &catalog.openings[i];
    if approval.is_some_and(|a| a != order.approve) {
        return Err(AGAIN);
    }
    if let Some(id) = order.case_id {
        let case = catalog.confirmed(id, &order.form.client).ok_or(INDEX)?;
        let state = if case.missing_since.is_none()
            && !case.duplicate_code
            && check_number(&catalog, order, &case.path).is_ok()
        {
            "already_open"
        } else {
            "check_existing"
        };
        return order.answer(state, &case.path);
    }
    let path = format!("{dir}/{}", order.folder);
    check_number(&catalog, order, &path)?;
    if approval.is_none() {
        return order.answer(if new { "preview" } else { "resume" }, &path);
    }
    if new {
        saved = reserve(&index, saved, &catalog, &parent)?;
    }
    let contents = [INBOX.to_owned()];
    let folder = archive::with_current(&index, &saved, || -> Result<Location> {
        let child = parent.start_child(&order.folder, !new).map_err(|_| RETRY)?;
        catalog.managed.as_ref().ok_or(INDEX)?.unbound(&child)?;
        check_inbox(&catalog, &child)?;
        child.resume(&contents).map_err(|_| RETRY)?;
        Ok(child)
    })
    .map_err(|_| RETRY)??;
    reconcile::refresh_managed(&mut catalog, &root, source.as_ref(), &index)?;
    confirm(&index, &saved, &mut catalog, i, &path, &folder, &contents)
}

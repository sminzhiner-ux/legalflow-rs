use super::history::Catalog;
use super::{Result, Scope, inventory, scan, settings};
use legalflow_storage::archive;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::ffi::OsString;
use std::path::Path;
use std::time::SystemTime;

fn identity(root: &Path, scope: &Scope) -> Result<String> {
    let bytes = serde_json::to_vec(&(inventory::root(root)?, scope))?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

#[derive(Serialize)]
struct Report<'a> {
    revision: i64,
    #[serde(flatten)]
    catalog: &'a Catalog,
}

pub(super) fn run(args: &[OsString]) -> Result<Vec<u8>> {
    if let [action, flag, db] = args
        && action == "status"
        && flag == "--db"
    {
        let path = inventory::index_path(None, db.as_ref(), false)?;
        let saved = archive::load(&path)?;
        let catalog: Catalog = serde_json::from_str(&saved.state)?;
        return Ok(serde_json::to_vec_pretty(&catalog.status(saved.revision))?);
    }
    let [action, root, source, flag, db] = args else {
        return Err("Сверьте параметры архива.".into());
    };
    let new = action == "attach";
    if flag != "--db" || (!new && action != "sync") {
        return Err("Сверьте команду архива.".into());
    }
    let root = Path::new(root);
    let source = Path::new(source);
    let path = inventory::index_path(Some(root), db.as_ref(), new)?;
    let previous = if new { None } else { Some(archive::load(&path)?) };
    let scope = settings(root, source)?;
    let bound = identity(root, &scope)?;
    let (mut catalog, revision) = match &previous {
        Some(saved) => (
            serde_json::from_str::<Catalog>(&saved.state)?,
            saved.revision.checked_add(1).ok_or("Проверьте индекс.")?,
        ),
        None => (Catalog::empty(bound.clone()), 1),
    };
    if catalog.scope != bound {
        return Err("Состав разделов изменился.".into());
    }
    let listing = scan(root, scope)?;
    if bound != identity(root, &settings(root, source)?)?
        || path != inventory::index_path(Some(root), db.as_ref(), new)?
    {
        return Err("Проверьте границы сверки.".into());
    }
    let at = chrono::DateTime::<chrono::Utc>::from(SystemTime::now()).to_rfc3339();
    catalog.refresh(listing, at)?;
    let output = serde_json::to_vec_pretty(&Report {
        revision,
        catalog: &catalog,
    })?;
    let state = serde_json::to_string(&catalog)?;
    match previous {
        Some(saved) => archive::replace(&path, &saved, &state)?,
        None => archive::create(&path, &state)?,
    }
    Ok(output)
}

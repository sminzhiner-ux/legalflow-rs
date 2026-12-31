use super::history::Catalog;
use super::{Scope, inventory, scan, settings};
use legalflow_storage::archive;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::ffi::OsString;
use std::path::Path;
use std::time::SystemTime;

type Result<T> = std::result::Result<T, &'static str>;

const SCOPE: &str = "Проверьте корень и список разделов. Для новой области нужен отдельный индекс.";
const INDEX: &str = "Проверьте индекс, права и наличие журналов SQLite. Не удаляйте журналы.";
const READ: &str = "Обход не закончен. Сверьте доступ к папкам, состав разделов и исключения.";
const WRITE: &str = "Опись не сохранена. Проверьте права, место и завершение другой сверки.";
const ARGS: &str = "Сверьте параметры команды архива.";

pub(super) fn identity(root: &Path, scope: &Scope) -> Result<String> {
    let dir = inventory::root(root).map_err(|_| READ)?;
    let bytes = serde_json::to_vec(&(dir, scope)).map_err(|_| SCOPE)?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

// Записываем только снимки, которые можем полностью воспроизвести,
// включая вложенные сведения об оригинале и файлы без дела.
pub(super) fn decode(state: &str) -> Result<Catalog> {
    if super::initialize::unfinished(state) {
        return Err("Создание архива прервано. Повторите утверждённый план.");
    }
    let catalog: Catalog = serde_json::from_str(state).map_err(|_| INDEX)?;
    if serde_json::to_string(&catalog).map_err(|_| INDEX)? != state {
        return Err(INDEX);
    }
    Ok(catalog)
}

pub(super) fn now() -> String {
    chrono::DateTime::<chrono::Utc>::from(SystemTime::now()).to_rfc3339()
}

/// Повторная проверка перед решениями по делам утверждённого плана.
pub(super) fn refresh_managed(
    catalog: &mut Catalog,
    root: &Path,
    source: &Path,
    index: &Path,
) -> Result<()> {
    let managed = catalog.managed.as_ref().ok_or(INDEX)?;
    let scope = managed.for_write(root, source, index)?;
    if identity(root, &scope)? != catalog.scope {
        return Err(SCOPE);
    }
    catalog.before_scan(root)?;
    let listing = scan(root, scope).map_err(|_| READ)?;
    managed.verify(root)?;
    catalog.refresh(listing, now()).map_err(|_| INDEX)?;
    catalog.check_folders(root)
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
        let path = inventory::index_path(None, db.as_ref(), false).map_err(|_| INDEX)?;
        let saved = archive::load(&path).map_err(|_| INDEX)?;
        let catalog = decode(&saved.state)?;
        return serde_json::to_vec_pretty(&catalog.status(saved.revision)).map_err(|_| INDEX);
    }
    let [action, root, source, flag, db, extra @ ..] = args else {
        return Err(ARGS);
    };
    let new = action == "attach";
    if flag != "--db" {
        return Err(ARGS);
    }
    let report = match extra {
        [] if new || action == "sync" => None,
        [option, name] if action == "overview" && option == "--out" => Some(name),
        _ => return Err(ARGS),
    };
    let root = inventory::root(root.as_ref()).map_err(|_| READ)?;
    let root = root.as_path();
    let source = Path::new(source);
    let index = || inventory::index_path(Some(root), db.as_ref(), new).map_err(|_| INDEX);
    let path = index()?;
    let previous = if new {
        None
    } else {
        Some(archive::load(&path).map_err(|_| INDEX)?)
    };
    let (mut catalog, revision) = match &previous {
        Some(saved) => (
            decode(&saved.state)?,
            saved.revision.checked_add(1).ok_or(INDEX)?,
        ),
        None => (Catalog::empty(String::new()), 1),
    };
    let selection = || match &catalog.managed {
        Some(managed) => managed.scope(root, source),
        None => settings(root, source).map_err(|_| SCOPE),
    };
    let scope = selection()?;
    let bound = identity(root, &scope)?;
    if new {
        catalog.scope.clone_from(&bound);
    } else if catalog.scope != bound {
        return Err(SCOPE);
    }
    catalog.before_scan(root)?;
    let listing = scan(root, scope).map_err(|_| READ)?;
    if bound != identity(root, &selection()?)? {
        return Err(SCOPE);
    }
    catalog.refresh(listing, now()).map_err(|_| INDEX)?;
    catalog.check_folders(root)?;
    if let Some(name) = report {
        if let Some(managed) = &catalog.managed {
            managed.for_write(root, source, &path)?;
        }
        if path != index()? {
            return Err(INDEX);
        }
        return super::overview::save(root, &path, name, &catalog, previous.as_ref().ok_or(INDEX)?);
    }
    let output = serde_json::to_vec_pretty(&Report {
        revision,
        catalog: &catalog,
    })
    .map_err(|_| INDEX)?;
    let state = serde_json::to_string(&catalog).map_err(|_| INDEX)?;
    if path != index()? {
        return Err(INDEX);
    }
    if let Some(managed) = &catalog.managed {
        managed.verify(root)?;
    }
    match previous {
        Some(saved) => archive::replace(&path, &saved, &state),
        None => archive::create(&path, &state),
    }
    .map_err(|_| WRITE)?;
    Ok(output)
}

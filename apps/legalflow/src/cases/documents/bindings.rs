//! Путь устанавливает владелец в настройках службы. Из чата и из дела
//! принимаем только ключ уже выбранного производства.
use super::{Case, Request, Result, overlaps};
use crate::cases::inbox;
use legalflow_storage::Store;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::env;
use std::path::{Component, Path, PathBuf};

const INVALID: &str = "Сверьте список папок учебных дел и настройки службы.";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Binding {
    link: String,
    directory: PathBuf,
}

fn checked(path: &Path) -> Result<PathBuf> {
    if !path.is_absolute() || path.components().any(|p| p == Component::ParentDir) {
        return Err(INVALID.into());
    }
    for part in path.ancestors() {
        if part.symlink_metadata()?.is_symlink() {
            return Err(INVALID.into());
        }
    }
    Ok(path.canonicalize()?)
}

// Отсутствующий файл настроек ИИ или сокет браузера не мешает сохранить
// вложение из почты. Ближайший существующий родитель всё равно проверяется.
fn reserved(path: &Path) -> Result<PathBuf> {
    let path = std::path::absolute(path)?;
    if path.components().any(|p| p == Component::ParentDir) {
        return Err(INVALID.into());
    }
    for part in path.ancestors() {
        match part.symlink_metadata() {
            Ok(_) => return Ok(part.canonicalize()?.join(path.strip_prefix(part)?)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error.into()),
        }
    }
    Err(INVALID.into())
}

struct Layout {
    inputs: Vec<PathBuf>,
    separate: Vec<PathBuf>,
}

fn layout(source: &Path, mail: &Path, policy: Option<&Path>) -> Result<Layout> {
    let mut separate = vec![reserved(mail)?];
    let mut inputs = vec![reserved(source)?];
    if let Some(path) = policy {
        inputs.push(reserved(path)?);
    }
    for name in [
        "LEGALFLOW_CASE_DIRS",
        "LEGALFLOW_AI_CONFIG",
        "LEGALFLOW_AI_POLICY",
        "LEGALFLOW_IMAP_CONFIG",
        "LEGALFLOW_BOT_TOKEN_FILE",
        "LEGALFLOW_KAD_PAGES",
        "LEGALFLOW_KAD_SOCKET",
    ] {
        if let Some(path) = env::var_os(name) {
            let path = reserved(Path::new(&path))?;
            match name {
                "LEGALFLOW_KAD_PAGES" => separate.push(path),
                "LEGALFLOW_AI_CONFIG" | "LEGALFLOW_AI_POLICY" | "LEGALFLOW_KAD_SOCKET" => {
                    separate.push(path.parent().ok_or(INVALID)?.to_owned());
                }
                _ => inputs.push(path),
            }
        }
    }
    Ok(Layout { inputs, separate })
}

impl Layout {
    fn accepts(&self, db: &Path, root: &Path) -> Result<bool> {
        Ok(root.parent().is_some()
            && inbox::separate(db, root)?
            && !self.inputs.iter().any(|p| p.starts_with(root))
            && !self.separate.iter().any(|p| overlaps(Some(p), root)))
    }
}

// Проверяем и уже сохранённые пути при смене томов или параметров запуска.
// До создания потоков нет ни чтения IMAP, ни операций с оригиналами.
pub(in crate::cases) fn verify_paths(
    store: &mut Store,
    db: &Path,
    source: &Path,
    mail: &Path,
    policy: Option<&Path>,
) -> Result<()> {
    let tx = store.case_session()?;
    let mut roots = Vec::new();
    for key in tx.keys()? {
        if let Some(case) = Case::read(&tx, &key)?
            && let Some(path) = case.archive.directory
        {
            roots.push(path);
        }
    }
    tx.finish()?;
    if roots.is_empty() {
        return Ok(());
    }
    let layout = layout(source, mail, policy)?;
    for path in roots {
        if reserved(&path)? != path || !layout.accepts(db, &path)? {
            return Err(INVALID.into());
        }
    }
    Ok(())
}

fn bindings(req: &Request, policy: Option<&Path>) -> Result<BTreeMap<String, PathBuf>> {
    let mut paths = BTreeMap::<String, PathBuf>::new();
    let Some(config) = env::var_os("LEGALFLOW_CASE_DIRS") else {
        return Ok(paths);
    };
    let runtime = req.chat.runtime.as_ref().ok_or(INVALID)?;
    let config = checked(Path::new(&config))?;
    let metadata = std::fs::metadata(&config)?;
    if !metadata.is_file() || metadata.len() > 65536 {
        return Err(INVALID.into());
    }
    let bytes = std::fs::read(&config)?;
    let shape: Vec<Value> = serde_json::from_slice(&bytes)?;
    if !shape.iter().all(Value::is_object) {
        return Err(INVALID.into());
    }
    let list: Vec<Binding> = serde_json::from_slice(&bytes)?;
    let layout = layout(&runtime.source, &runtime.mail, policy)?;
    for item in list {
        let root = checked(&item.directory)?;
        if !root.is_dir()
            || !crate::cases::valid_link(&item.link)
            || !layout.accepts(&runtime.db, &root)?
            || paths.values().any(|p| overlaps(Some(p), &root))
            || paths.insert(item.link, root).is_some()
        {
            return Err(INVALID.into());
        }
    }
    Ok(paths)
}

impl Request {
    pub(in crate::cases) fn bind_active(
        &self,
        store: &mut Store,
        policy: Option<&Path>,
    ) -> Result<()> {
        for (link, path) in bindings(self, policy)? {
            let tx = store.case_session()?;
            let Some(case) = Case::read(&tx, &link)? else {
                continue;
            };
            if case.mode.is_none() || case.profile.link() != link {
                continue;
            }
            if let Some(bound) = &case.archive.directory {
                if bound != &path {
                    return Err(INVALID.into());
                }
                continue;
            }
            let generation = json!(case.archive.generation);
            tx.finish()?;
            let mut req = self.clone();
            req.folder = Some(path);
            if !req.bind(store, &link, &generation)? {
                return Err(INVALID.into());
            }
        }
        Ok(())
    }
}

//! Одна выбранная страница в подтверждённом архиве. Сначала сохраняем
//! контрольные суммы, затем публикуем и закрываем намерение в описи.
use super::history::{Case, Catalog};
use super::{inventory, overview, reconcile};
use legalflow_archive::placement;
use legalflow_storage::archive::{self, Snapshot};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::ffi::OsString;
use std::path::{Path, PathBuf};

type Result<T> = std::result::Result<T, &'static str>;
const CASE: &str = "Карточка дела.html";
const CLIENT: &str = "Обзор клиента.html";
const SELECT: &str = "Выберите подтверждённое дело или клиента в созданном архиве.";
const ACCESS: &str = "Проверьте архив, опись и доступ к папке для страницы.";
const OCCUPIED: &str =
    "Страница изменена вручную или занята. Сохраните её отдельно и сверьте путь.";
const AGAIN: &str = "Страница не подтверждена. Проверьте опись и повторите команду.";

#[derive(Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub(super) enum Target {
    Case(u64),
    Client(String),
}

impl Target {
    pub fn includes(&self, case: &Case) -> bool {
        match self {
            Self::Case(id) => *id == case.id,
            Self::Client(name) => name == &case.client,
        }
    }

    fn path(&self, catalog: &Catalog) -> Result<PathBuf> {
        match self {
            Self::Case(id) => {
                let c = catalog.cases.iter().find(|c| c.id == *id).ok_or(SELECT)?;
                if catalog.confirmed(*id, &c.client).is_none()
                    || c.duplicate_code
                    || c.missing_since.is_some()
                {
                    return Err(SELECT);
                }
                Ok(format!("{}/{CASE}", c.path).into())
            }
            Self::Client(name) => {
                let area = catalog
                    .areas
                    .iter()
                    .find(|a| a.client == *name)
                    .ok_or(SELECT)?;
                let dir = area.path.strip_suffix("/Дела").ok_or(SELECT)?;
                Ok(format!("{dir}/{CLIENT}").into())
            }
        }
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Page {
    target: Target,
    current: Option<String>,
    preparing: Option<String>,
}

impl Page {
    pub fn pending(&self) -> bool {
        self.preparing.is_some()
    }

    fn known(&self, hash: &str) -> bool {
        self.current.as_deref() == Some(hash) || self.preparing.as_deref() == Some(hash)
    }
}

/// Отбор дела выполняет обычная сверка. Исключаем только проверенную
/// карточку на её месте, сохраняя остальные файлы с таким же содержимым.
pub(super) fn generated(pages: &[Page], id: u64, dir: &str, file: &super::Original) -> bool {
    file.path.file_name().is_some_and(|name| name == CASE)
        && file.path.parent() == Some(Path::new(dir))
        && pages
            .iter()
            .any(|p| p.target == Target::Case(id) && p.known(&file.sha256))
}

fn commit(
    index: &Path,
    old: &Snapshot,
    catalog: &Catalog,
    check: impl FnOnce() -> bool,
) -> Result<Snapshot> {
    let revision = old.revision.checked_add(1).ok_or(AGAIN)?;
    let state = serde_json::to_string(catalog).map_err(|_| AGAIN)?;
    archive::replace_when(index, old, &state, check).map_err(|_| AGAIN)?;
    Ok(Snapshot { revision, state })
}

pub(super) fn run(args: &[OsString]) -> Result<Vec<u8>> {
    let [_, root, source, flag, index, selection, id, tail @ ..] = args else {
        return Err(SELECT);
    };
    let write = match tail {
        [] => false,
        [option] if option == "--publish" => true,
        _ => return Err(SELECT),
    };
    if flag != "--db" {
        return Err(SELECT);
    }
    let name = id.to_str().ok_or(SELECT)?;
    let target = match selection.to_str() {
        Some("--case") => Target::Case(name.parse().map_err(|_| SELECT)?),
        Some("--client") => Target::Client(name.to_owned()),
        _ => return Err(SELECT),
    };
    let root = inventory::root(root.as_ref()).map_err(|_| ACCESS)?;
    let index = inventory::index_path(Some(&root), index.as_ref(), false).map_err(|_| ACCESS)?;
    let saved = archive::load(&index).map_err(|_| ACCESS)?;
    let mut catalog = reconcile::decode(&saved.state)?;
    reconcile::refresh_managed(&mut catalog, &root, source.as_ref(), &index)?;
    let path = target.path(&catalog)?;
    let before = placement::page_state(&root, &path).map_err(|_| ACCESS)?;
    let known = catalog.pages.iter().find(|p| p.target == target);
    if let Some(hash) = &before
        && !known.is_some_and(|p| p.known(hash))
    {
        return Err(OCCUPIED);
    }
    let here = path.parent().and_then(|p| p.to_str()).ok_or(SELECT)?;
    let (html, count) = overview::render(&catalog, None, Some((&target, here)))?;
    if !placement::page_fits(html.len()) {
        return Err("Страница больше 32 МиБ. Выберите меньшую область.");
    }
    let output = serde_json::to_vec(&serde_json::json!({
        "state":if write {"published"} else {"preview"},
        "path":path,"cases":count,"target":target,"update":before.is_some(),"checked":catalog.checked
    })).map_err(|_| AGAIN)?;
    if !write {
        return Ok(output);
    }
    let hash = format!("{:x}", Sha256::digest(html.as_bytes()));
    catalog.pages.retain(|p| p.target != target);
    catalog.pages.push(Page {
        target,
        current: before.clone(),
        preparing: Some(hash.clone()),
    });
    let unchanged = |expected| {
        placement::page_state(&root, &path).is_ok_and(|actual| actual.as_deref() == expected)
    };
    let pending = commit(&index, &saved, &catalog, || unchanged(before.as_deref()))?;
    archive::with_current(&index, &pending, || {
        catalog.managed.as_ref().ok_or(ACCESS)?.verify(&root)?;
        placement::page(&root, &path, before.as_deref(), html.as_bytes()).map_err(|_| AGAIN)
    })
    .map_err(|_| AGAIN)??;
    let page = catalog.pages.last_mut().ok_or(AGAIN)?;
    page.current = page.preparing.take();
    commit(&index, &pending, &catalog, || {
        unchanged(Some(hash.as_str()))
    })?;
    Ok(output)
}

//! Одна выбранная страница в подтверждённом архиве. Сначала сохраняем
//! контрольные суммы, затем публикуем и закрываем намерение в описи.
use super::history::{Case, Catalog};
use super::{Candidate, inventory, overview, reconcile};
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
const OCCUPIED: &str = "Страница изменена вручную или занята. Сохраните её отдельно и сверьте путь.";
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
                    || c.duplicate_code || c.missing_since.is_some()
                {
                    return Err(SELECT);
                }
                Ok(format!("{}/{CASE}", c.path).into())
            }
            Self::Client(name) => {
                let area = catalog.areas.iter().find(|a| a.client == *name).ok_or(SELECT)?;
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

// Учитываем перенос папки только в пределах того же раздела. Копия
// карточки в другом деле или в отправлении остаётся обычным документом.
pub(super) fn omit_generated(catalog: &Catalog, cases: &mut [Candidate]) {
    for page in &catalog.pages {
        let Target::Case(id) = &page.target else { continue };
        let Some(case) = catalog.cases.iter().find(|c| c.id == *id) else { continue };
        let here = cases.iter().any(|c| c.path == case.path);
        let pair = super::client_code(&case.client, case.code.as_deref());
        let unique = pair.is_some() && catalog.cases.iter()
            .filter(|c| super::client_code(&c.client, c.code.as_deref()) == pair)
            .count() == 1;
        for candidate in &mut *cases {
            let moved = candidate.path != case.path;
            if moved && (here || !unique || candidate.duplicate_code || candidate.pair() != pair) {
                continue;
            }
            let path = PathBuf::from(format!("{}/{CASE}", candidate.path));
            if let Some(index) = candidate.files.iter()
                .position(|file| file.path == path && page.known(&file.sha256))
            {
                let file = candidate.files.remove(index);
                if moved && !case.same_files(candidate) {
                    candidate.files.insert(index, file);
                }
            }
        }
    }
}

fn commit(index: &Path, old: &Snapshot, catalog: &Catalog) -> Result<Snapshot> {
    let revision = old.revision.checked_add(1).ok_or(AGAIN)?;
    let state = serde_json::to_string(catalog).map_err(|_| AGAIN)?;
    archive::replace(index, old, &state).map_err(|_| AGAIN)?;
    Ok(Snapshot {revision, state})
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
    if let Some(hash) = &before && !known.is_some_and(|p| p.known(hash)) {
        return Err(OCCUPIED);
    }
    let here = path.parent().and_then(|p| p.to_str()).ok_or(SELECT)?;
    let (html, count) = overview::render(&catalog, None, Some((&target, here)))?;
    let output = serde_json::to_vec(&serde_json::json!({
        "state":if write {"published"} else {"preview"},
        "path":path,"cases":count,"target":target,"update":before.is_some(),"checked":catalog.checked
    })).map_err(|_| AGAIN)?;
    if !write {
        return Ok(output);
    }
    let hash = format!("{:x}", Sha256::digest(html.as_bytes()));
    catalog.pages.retain(|p| p.target != target);
    catalog.pages.push(Page { target, current:before.clone(), preparing:Some(hash) });
    let pending = commit(&index, &saved, &catalog)?;
    archive::with_current(&index, &pending, || {
        catalog.managed.as_ref().ok_or(ACCESS)?.verify(&root)?;
        placement::page(&root, &path, before.as_deref(), html.as_bytes()).map_err(|_| AGAIN)
    }).map_err(|_| AGAIN)??;
    let page = catalog.pages.last_mut().ok_or(AGAIN)?;
    page.current = page.preparing.take();
    commit(&index, &pending, &catalog)?;
    Ok(output)
}

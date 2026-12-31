//! Проверяем именно папки владельца. Изменение имени само по себе
//! не меняет идентификатор каталога на томе.
use super::{Catalog, Location, Managed, Path, Result, Scope, digest};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

const CHECK: &str = "Не подтверждены прежние папки архива. Сверьте их с копией. Запись остановлена.";
const LEGACY: &str = "Опись создана без проверки папок. Сохраните её и отдельно проверьте архив только для чтения.";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Folders {
    sections: String,
    cases: BTreeMap<u64, String>,
}

fn sections(root: &Path, scope: &Scope) -> Result<String> {
    let mut dirs = Vec::new();
    for client in &scope.clients {
        for relative in [&client.name, &client.cases] {
            dirs.push(Location::open(&root.join(relative)).map_err(|_| CHECK)?);
        }
    }
    digest(&dirs)
}

impl Managed {
    pub(super) fn begin(&mut self, root: &Path, scope: &Scope) -> Result<()> {
        self.folders = Some(Folders {sections: sections(root, scope)?, cases: BTreeMap::new()});
        Ok(())
    }

    pub(super) fn check_sections(&self, root: &Path, scope: &Scope) -> Result<()> {
        let bound = self.folders.as_ref().ok_or(LEGACY)?;
        if sections(root, scope)? != bound.sections {
            return Err(CHECK);
        }
        Ok(())
    }

    pub fn confirm_folder(&mut self, id: u64, folder: &Location) -> Result<()> {
        let bound = self.folders.as_mut().ok_or(LEGACY)?;
        if bound.cases.contains_key(&id) {
            return Err(CHECK);
        }
        bound.cases.insert(id, digest(&folder.identity())?);
        self.confirmed.push(id);
        Ok(())
    }
}

impl Catalog {
    pub fn folder_bindings(&self) -> &'static str {
        match &self.managed {
            None => "read_only",
            Some(managed) if managed.folders.is_none() => "legacy",
            Some(_) => "recorded",
        }
    }

    /// Проверять после сопоставления путей в памяти. При расхождении
    /// отклоняем весь новый снимок до сохранения и публикации.
    pub fn check_folders(&self, root: &Path) -> Result<()> {
        let Some(managed) = &self.managed else {
            return Ok(());
        };
        managed.verify(root)?;
        let bound = managed.folders.as_ref().ok_or(LEGACY)?;
        let mut remaining: BTreeSet<_> = managed.confirmed.iter().copied().collect();
        if remaining.len() != bound.cases.len() || remaining.len() != managed.confirmed.len() {
            return Err(CHECK);
        }
        for case in &self.cases {
            if !remaining.remove(&case.id) {
                continue;
            }
            let expected = bound.cases.get(&case.id).ok_or(CHECK)?;
            if case.missing_since.is_some() {
                continue;
            }
            let location = Location::open(&root.join(&case.path)).map_err(|_| CHECK)?;
            if &digest(&location.identity())? != expected {
                return Err(CHECK);
            }
        }
        if !remaining.is_empty() {
            return Err(CHECK);
        }
        Ok(())
    }
}

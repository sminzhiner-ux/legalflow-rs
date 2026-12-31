//! Проверяем именно папки владельца. Изменение имени само по себе
//! не меняет идентификатор каталога на томе.
use super::{Catalog, Location, Managed, Path, Result, Scope, digest};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

const CHECK: &str =
    "Не подтверждены прежние папки архива. Сверьте их с копией. Запись остановлена.";
const LEGACY: &str =
    "Опись создана без проверки папок. Сохраните её и отдельно проверьте архив только для чтения.";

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
        self.folders = Some(Folders {
            sections: sections(root, scope)?,
            cases: BTreeMap::new(),
        });
        Ok(())
    }

    pub(super) fn check_sections(&self, root: &Path, scope: &Scope) -> Result<()> {
        let bound = self.folders.as_ref().ok_or(LEGACY)?;
        if sections(root, scope)? != bound.sections {
            return Err(CHECK);
        }
        Ok(())
    }

    /// Сверяем и резервную копию, когда рабочего дерева уже нет.
    fn bindings(&self) -> Result<&Folders> {
        let bound = self.folders.as_ref().ok_or(LEGACY)?;
        let ids: BTreeSet<_> = self.confirmed.iter().copied().collect();
        let mut unique = BTreeSet::new();
        if ids.len() != self.confirmed.len()
            || ids.iter().ne(bound.cases.keys())
            || bound.cases.values().any(|tag| {
                tag.len() != 64
                    || !tag.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
                    || !unique.insert(tag)
            })
        {
            return Err(CHECK);
        }
        Ok(bound)
    }

    /// Прежняя привязка сохраняется и у временно пропавших дел.
    pub fn unbound(&self, folder: &Location) -> Result<String> {
        let bound = self.bindings()?;
        let value = digest(&folder.identity())?;
        if bound.cases.values().any(|prior| prior == &value) {
            return Err(CHECK);
        }
        Ok(value)
    }

    pub fn confirm_folder(&mut self, id: u64, folder: &Location) -> Result<()> {
        let value = self.unbound(folder)?;
        let bound = self.folders.as_mut().ok_or(LEGACY)?;
        if bound.cases.contains_key(&id) {
            return Err(CHECK);
        }
        bound.cases.insert(id, value);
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

    /// Не читаем файлы подменённой папки на уже известном пути.
    pub fn before_scan(&self, root: &Path) -> Result<()> {
        self.verify_places(root, false)
    }

    /// После обхода проверяем также распознанные новые пути.
    pub fn check_folders(&self, root: &Path) -> Result<()> {
        self.verify_places(root, true)
    }

    fn verify_places(&self, root: &Path, current: bool) -> Result<()> {
        let Some(managed) = &self.managed else {
            return Ok(());
        };
        managed.verify(root)?;
        let bound = managed.bindings()?;
        let mut remaining: BTreeSet<_> = bound.cases.keys().copied().collect();
        for case in &self.cases {
            if !remaining.remove(&case.id) {
                continue;
            }
            let expected = bound.cases.get(&case.id).ok_or(CHECK)?;
            let location = Location::existing(root, &case.path).map_err(|_| CHECK)?;
            if current && case.missing_since.is_some() != location.is_none() {
                return Err(CHECK);
            }
            if let Some(place) = location
                && &digest(&place.identity())? != expected
            {
                return Err(CHECK);
            }
        }
        if !remaining.is_empty() {
            return Err(CHECK);
        }
        Ok(())
    }
}

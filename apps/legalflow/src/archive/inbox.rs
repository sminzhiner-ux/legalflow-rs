//! Единый список владельца. Одна строка на фактический путь.
//! Папка задаёт область поиска, принадлежность материала проверяет юрист.
use super::history::{Case, Catalog};
use super::{Folder, INBOX, Original, Target, contains, inventory, key, reconcile};
use legalflow_storage::archive;
use serde::Serialize;
use std::collections::BTreeSet;
use std::ffi::OsString;
use std::path::Path;

type Result<T> = std::result::Result<T, &'static str>;
const ACCESS: &str = "Проверьте доступ к входящим, план и состояние описи.";
const SELECT: &str = "Проверьте имя клиента, номер записи дела и параметры поиска.";

#[derive(Clone, Serialize)]
struct Place {
    level: &'static str,
    client: Option<String>,
    case_id: Option<u64>,
    directory: String,
}

#[derive(Serialize)]
struct Row {
    #[serde(flatten)]
    place: Place,
    #[serde(flatten)]
    file: Original,
}

#[derive(Serialize)]
struct Notice {
    #[serde(flatten)]
    place: Place,
    reason: &'static str,
}

#[derive(Default)]
struct List {
    inspected: usize,
    documents: Vec<Row>,
    warnings: Vec<Notice>,
}

impl List {
    fn warn(&mut self, place: &Place, reason: &'static str) {
        self.warnings.push(Notice {
            place: place.clone(),
            reason,
        });
    }

    fn add(&mut self, place: &Place, file: Original) {
        self.documents.push(Row {
            place: place.clone(),
            file,
        });
    }

    fn collect(&mut self, place: &Place, tree: Folder) {
        for file in tree.files {
            self.add(place, file);
        }
        for child in tree.children {
            self.collect(place, child);
        }
    }

    fn outside_cases(&mut self, root: &Path, client: Option<&str>) -> Result<()> {
        let place = Place {
            level: if client.is_some() {
                "client"
            } else {
                "general"
            },
            client: client.map(str::to_owned),
            case_id: None,
            directory: client.map_or_else(|| INBOX.to_owned(), |c| format!("{c}/{INBOX}")),
        };
        match inventory::scan(root, &[&place.directory], &[]) {
            Ok(mut trees) => {
                self.collect(&place, trees.pop().ok_or(ACCESS)?);
                self.inspected += 1;
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                self.warn(&place, "Папка входящих или её содержимое недоступны.");
            }
            Err(_) => return Err(ACCESS),
        }
        Ok(())
    }

    fn case(&mut self, case: &Case, catalog: &Catalog) {
        let place = Place {
            level: "case",
            client: Some(case.client.clone()),
            case_id: Some(case.id),
            directory: format!("{}/{INBOX}", case.path),
        };
        if case.missing_since.is_some() || !case.folders.contains(&place.directory) {
            self.warn(&place, "Дело или его входящие недоступны.");
            return;
        }
        if case.duplicate_code {
            self.warn(&place, "Код совпал у нескольких дел. Проверьте папку.");
        }
        let nested = catalog.cases.iter().any(|other| {
            other.missing_since.is_none() && Path::new(&other.path).starts_with(&place.directory)
        });
        if nested {
            self.warn(
                &place,
                "Внутри найдено отдельное дело. Его файлы не включены.",
            );
        }
        for (_, file) in case.present() {
            if file.path.starts_with(&place.directory) {
                self.add(&place, file.clone());
            }
        }
        self.inspected += 1;
    }

    fn read(root: &Path, catalog: &Catalog, target: Option<&Target>) -> Result<Self> {
        let managed = catalog.managed.as_ref().ok_or(ACCESS)?;
        let known: BTreeSet<_> = managed.confirmed.iter().copied().collect();
        let mut rows = Self::default();
        match target {
            None => {
                rows.outside_cases(root, None)?;
                for area in &catalog.areas {
                    rows.outside_cases(root, Some(&area.client))?;
                }
            }
            Some(Target::Client(name)) => {
                let area = catalog
                    .areas
                    .iter()
                    .find(|a| a.client == *name)
                    .ok_or(SELECT)?;
                rows.outside_cases(root, Some(&area.client))?;
            }
            Some(Target::Case(id)) if !known.contains(id) => return Err(SELECT),
            Some(Target::Case(_)) => {}
        }
        for case in &catalog.cases {
            if known.contains(&case.id) && target.is_none_or(|t| t.includes(case)) {
                rows.case(case, catalog);
            }
        }
        Ok(rows)
    }

    fn report(mut self, query: Option<&str>) -> Result<(Vec<u8>, bool)> {
        let total = self.documents.len();
        if let Some(value) = query {
            let normalized = key(value);
            let words: Vec<_> = normalized.split_whitespace().collect();
            self.documents
                .retain(|row| contains(&row.file.path.to_string_lossy(), &words));
        }
        self.documents.sort_by(|a, b| a.file.path.cmp(&b.file.path));
        let complete = self.warnings.is_empty();
        let report = serde_json::json!({
            "checked": reconcile::now(), "complete": complete, "inspected": self.inspected,
            "total": total, "matched": self.documents.len(), "items": self.documents,
            "warnings": self.warnings
        });
        Ok((
            serde_json::to_vec_pretty(&report).map_err(|_| ACCESS)?,
            complete,
        ))
    }
}

fn options(args: &[OsString]) -> Result<(Option<Target>, Option<&str>)> {
    let (selection, query) = match args {
        [other @ .., flag, text] if flag == "--find" => {
            let query = text
                .to_str()
                .filter(|s| !s.trim().is_empty())
                .ok_or(SELECT)?;
            (other, Some(query))
        }
        _ => (args, None),
    };
    let target = match selection {
        [] => None,
        [flag, value] => Some(Target::read(flag, value).ok_or(SELECT)?),
        _ => return Err(SELECT),
    };
    Ok((target, query))
}

pub(super) fn run(args: &[OsString]) -> Result<(Vec<u8>, bool)> {
    let [_, root, source, db, index, rest @ ..] = args else {
        return Err(SELECT);
    };
    if db != "--db" {
        return Err(SELECT);
    }
    let (target, query) = options(rest)?;
    let root = inventory::root(root.as_ref()).map_err(|_| ACCESS)?;
    let index = inventory::index_path(Some(&root), index.as_ref(), false).map_err(|_| ACCESS)?;
    let saved = archive::load(&index).map_err(|_| ACCESS)?;
    let mut catalog = reconcile::decode(&saved.state)?;
    reconcile::refresh_managed(&mut catalog, &root, source.as_ref(), &index)?;
    let list = List::read(&root, &catalog, target.as_ref())?;
    let managed = catalog.managed.as_ref().ok_or(ACCESS)?;
    managed.for_write(&root, source.as_ref(), &index)?;
    archive::with_current(&index, &saved, || list.report(query)).map_err(|_| ACCESS)?
}

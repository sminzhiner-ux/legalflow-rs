//! История относится к месту в деле. Сходство двух документов
//! из разных дел или из разных комплектов не переносит связи.
use super::{Area, Candidate, Listing, LooseFile, Original, Result, client_code, package};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Catalog {
    pub scope: String,
    pub checked: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub managed: Option<super::initialize::Managed>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub originals: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub receipts: Vec<super::receive::Receipt>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub link_history: Vec<super::links::Change>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pages: Vec<super::cards::Page>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub openings: Vec<super::opening::Order>,
    next: u64,
    pub areas: Vec<Area>,
    pub cases: Vec<Case>,
    pub unassigned: Vec<LooseFile>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Case {
    pub id: u64,
    pub client: String,
    pub path: String,
    pub code: Option<String>,
    pub duplicate_code: bool,
    previous_paths: Vec<String>,
    pub missing_since: Option<String>,
    pub folders: Vec<String>,
    files: Vec<Document>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Document {
    id: u64,
    current: Version,
    history: Vec<Version>,
    verify: Vec<PathBuf>,
    candidates: usize,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Version {
    at: String,
    kind: Kind,
    file: Original,
}

#[derive(Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Kind {
    Added,
    Moved,
    Changed,
    Missing,
    Returned,
}

fn id(next: &mut u64) -> u64 {
    let value = *next;
    *next += 1;
    value
}

impl Document {
    fn record(&mut self, at: &str, kind: Kind, file: Original) {
        let latest = Version {
            at: at.to_owned(),
            kind,
            file,
        };
        self.history
            .push(std::mem::replace(&mut self.current, latest));
    }

    fn absent(&mut self, at: &str) {
        if self.current.kind != Kind::Missing {
            self.record(at, Kind::Missing, self.current.file.clone());
        }
    }

    fn seen(&mut self, at: &str, file: Original) {
        let previous = &self.current.file;
        self.verify.clear();
        self.candidates = 0;
        let kind = if previous.sha256 != file.sha256 || previous.size != file.size {
            Kind::Changed
        } else if self.current.kind == Kind::Missing {
            Kind::Returned
        } else if previous.path != file.path {
            Kind::Moved
        } else {
            return;
        };
        self.record(at, kind, file);
    }
}

pub(super) fn in_package(file: &Path) -> bool {
    file.parent()
        .is_some_and(|p| p.iter().any(|s| s.to_str().is_some_and(package)))
}

fn signatures<'a>(
    files: impl Iterator<Item = &'a Original>,
) -> BTreeMap<(u64, String), Vec<PathBuf>> {
    let mut table = BTreeMap::new();
    for file in files.filter(|f| !in_package(&f.path)) {
        let paths: &mut Vec<_> = table.entry((file.size, file.sha256.clone())).or_default();
        paths.push(file.path.clone());
    }
    table
}

fn current_path(path: &Path, old: &str, earlier: &[String], now: &str) -> PathBuf {
    std::iter::once(old)
        .chain(earlier.iter().rev().map(String::as_str))
        .find_map(|base| path.strip_prefix(base).ok())
        .map(|suffix| Path::new(now).join(suffix))
        .unwrap_or_else(|| path.to_owned())
}

impl Case {
    pub fn recorded(&self, id: u64, original: &Original) -> bool {
        self.files.iter().find(|d| d.id == id).is_some_and(|doc| {
            doc.history.iter().chain([&doc.current]).any(|v| {
                v.kind != Kind::Missing
                    && v.file.path == original.path
                    && v.file.size == original.size
                    && v.file.sha256 == original.sha256
            })
        })
    }

    pub fn reserved(&self) -> impl Iterator<Item = PathBuf> {
        self.files.iter().flat_map(|d| {
            d.history
                .iter()
                .chain(std::iter::once(&d.current))
                .map(|v| current_path(&v.file.path, &self.path, &self.previous_paths, &self.path))
        })
    }

    pub fn present(&self) -> impl Iterator<Item = (u64, &Original)> {
        self.files.iter().filter_map(|d| {
            let file = &d.current.file;
            (d.current.kind != Kind::Missing).then_some((d.id, file))
        })
    }

    pub fn available(&self) -> impl Iterator<Item = (u64, &Original)> {
        self.present().filter(|(_, file)| !in_package(&file.path))
    }

    fn new(next: &mut u64, entry: &Candidate) -> Self {
        Self {
            id: id(next),
            client: entry.client.clone(),
            path: entry.path.clone(),
            code: entry.code.clone(),
            duplicate_code: false,
            previous_paths: vec![],
            missing_since: None,
            folders: vec![],
            files: vec![],
        }
    }

    fn reconcile(&mut self, next: &mut u64, at: &str, entry: Candidate) {
        self.missing_since = None;
        self.duplicate_code = entry.duplicate_code;
        self.code = entry.code;
        self.folders = entry.folders;
        let old = std::mem::replace(&mut self.path, entry.path);
        let before = signatures(self.files.iter().map(|d| &d.current.file));
        let after = signatures(entry.files.iter());
        let mut fresh: BTreeMap<_, _> = entry
            .files
            .into_iter()
            .map(|f| (f.path.clone(), f))
            .collect();
        // Сначала резервируем все сохранившиеся пути. Если прежний текст
        // скопировали поверх другого файла, это изменение второго файла.
        let mut absent = Vec::new();
        for doc in &mut self.files {
            let file = &doc.current.file;
            let path = current_path(&file.path, &old, &self.previous_paths, &self.path);
            if let Some(found) = fresh.remove(&path) {
                doc.seen(at, found);
            } else {
                absent.push(doc);
            }
        }
        for doc in absent {
            let file = &doc.current.file;
            if in_package(&file.path) {
                doc.absent(at);
                continue;
            }
            let sig = (file.size, file.sha256.clone());
            let matches = after.get(&sig).map(Vec::as_slice).unwrap_or_default();
            if let [single] = matches
                && before[&sig].len() == 1
                && doc.candidates == 0
                && let Some(found) = fresh.remove(single)
            {
                doc.seen(at, found);
            } else {
                doc.candidates = matches.len();
                doc.verify = matches.iter().take(10).cloned().collect();
                doc.absent(at);
            }
        }
        if old != self.path {
            self.previous_paths.push(old);
        }
        for (_, file) in fresh {
            self.files.push(Document {
                id: id(next),
                current: Version {
                    at: at.to_owned(),
                    kind: Kind::Added,
                    file,
                },
                history: vec![],
                verify: vec![],
                candidates: 0,
            });
        }
    }
}

impl Case {
    fn pair(&self) -> Option<(String, String)> {
        client_code(&self.client, self.code.as_deref())
    }

    fn same_files(&self, entry: &Candidate, pages: &[super::cards::Page]) -> bool {
        let mut present = self
            .files
            .iter()
            .filter(|d| d.current.kind != Kind::Missing);
        if self.client != entry.client
            || Path::new(&self.path).parent() != Path::new(&entry.path).parent()
            || self.missing_since.is_some()
        {
            return false;
        }
        let proposed: BTreeMap<_, _> = entry
            .files
            .iter()
            .filter(|f| !super::cards::generated(pages, self.id, &entry.path, f))
            .map(|f| (&f.path, f))
            .collect();
        if proposed.is_empty() || present.clone().count() != proposed.len() {
            return false;
        }
        present.all(|d| {
            let f = &d.current.file;
            f.path.strip_prefix(&self.path).is_ok_and(|p| {
                let path = Path::new(&entry.path).join(p);
                proposed
                    .get(&path)
                    .is_some_and(|g| g.size == f.size && g.sha256 == f.sha256)
            })
        })
    }

    fn missing(&mut self, at: &str) {
        self.missing_since.get_or_insert_with(|| at.to_owned());
        for doc in &mut self.files {
            doc.absent(at);
            doc.verify.clear();
            doc.candidates = 0;
        }
    }
}

impl Catalog {
    pub fn confirmed(&self, id: u64, client: &str) -> Option<&Case> {
        if !self.managed.as_ref()?.confirmed.contains(&id) {
            return None;
        }
        self.cases.iter().find(|c| c.id == id && c.client == client)
    }

    pub fn empty(scope: String) -> Self {
        Self {
            scope,
            checked: String::new(),
            managed: None,
            originals: None,
            receipts: vec![],
            link_history: vec![],
            pages: vec![],
            openings: vec![],
            next: 1,
            areas: vec![],
            cases: vec![],
            unassigned: vec![],
        }
    }

    pub fn status(&self, revision: i64) -> serde_json::Value {
        let files = self.cases.iter().flat_map(|c| &c.files);
        serde_json::json!({
            "revision": revision,
            "folder_bindings": self.folder_bindings(),
            "receipts_pending": self.receipts.iter().filter(|r| r.pending()).count(),
            "pages_pending": self.pages.iter().filter(|p| p.pending()).count(),
            "openings_pending": self.openings.iter().filter(|o| o.pending()).count(),
            "checked": self.checked,
            "present_cases": self.cases.iter().filter(|c| c.missing_since.is_none()).count(),
            "missing_cases": self.cases.iter().filter(|c| c.missing_since.is_some()).count(),
            "missing_files": files.filter(|d| d.current.kind == Kind::Missing).count(),
            "unassigned": self.unassigned.len()
        })
    }

    pub fn refresh(&mut self, listing: Listing, at: String) -> Result<()> {
        let mut used = BTreeSet::new();
        let mut counts = BTreeMap::new();
        for case in &self.cases {
            if let Some(pair) = case.pair() {
                *counts.entry(pair).or_insert(0usize) += 1;
            }
            for id in std::iter::once(case.id).chain(case.files.iter().map(|d| d.id)) {
                if id == 0 || id >= self.next || !used.insert(id) {
                    return Err("Сверьте номера записей.".into());
                }
            }
        }
        let mut available = self.next;
        let mut single = BTreeMap::new();
        let mut entries = BTreeMap::new();
        for entry in listing.cases {
            available = available
                .checked_add(entry.files.len() as u64 + 1)
                .ok_or("Нет свободного номера.")?;
            if let Some(pair) = entry.pair()
                && !entry.duplicate_code
                && counts.get(&pair) == Some(&1)
            {
                single.insert(pair, entry.path.clone());
            }
            entries.insert(entry.path.clone(), entry);
        }
        for case in &mut self.cases {
            let renamed = || {
                let path = single.get(&case.pair()?)?;
                case.same_files(entries.get(path)?, &self.pages)
                    .then_some(path.clone())
            };
            let path = if entries.contains_key(&case.path) {
                Some(case.path.clone())
            } else {
                renamed()
            };
            if let Some(mut entry) = path.and_then(|p| entries.remove(&p)) {
                entry
                    .files
                    .retain(|f| !super::cards::generated(&self.pages, case.id, &entry.path, f));
                case.reconcile(&mut self.next, &at, entry);
            } else {
                case.missing(&at);
            }
        }
        for (_, entry) in entries {
            let mut case = Case::new(&mut self.next, &entry);
            case.reconcile(&mut self.next, &at, entry);
            self.cases.push(case);
        }
        self.areas = listing.areas;
        self.unassigned = listing.unassigned;
        self.checked = at;
        Ok(())
    }
}

//! Опись для владельца. Кандидат из имени папки не означает
//! подтверждения связи с производством или с записью в другой базе.
mod cards;
mod history;
mod inbox;
mod initialize;
mod links;
mod opening;
mod overview;
mod receive;
mod reconcile;

use legalflow_archive::Original;
use legalflow_archive::inventory::{self, Folder, key};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::path::Path;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const INBOX: &str = "00 Входящие";

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Client {
    name: String,
    cases: String,
}

#[derive(Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Target {
    Case(u64),
    Client(String),
}

impl Target {
    fn read(flag: &OsStr, id: &OsStr) -> Option<Self> {
        let name = id.to_str()?;
        match flag.to_str()? {
            "--case" => Some(Self::Case(name.parse().ok()?)),
            "--client" => Some(Self::Client(name.to_owned())),
            _ => None,
        }
    }

    fn includes(&self, case: &history::Case) -> bool {
        match self {
            Self::Case(id) => *id == case.id,
            Self::Client(name) => name == &case.client,
        }
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Scope {
    clients: Vec<Client>,
    exclude: Vec<String>,
}

#[derive(Serialize)]
struct Listing {
    case_folders: usize,
    client_codes: usize,
    areas: Vec<Area>,
    cases: Vec<Candidate>,
    unassigned: Vec<LooseFile>,
}

#[derive(Deserialize, Serialize)]
struct Area {
    client: String,
    path: String,
    folders: Vec<String>,
}

#[derive(Deserialize, Serialize)]
struct LooseFile {
    client: String,
    #[serde(flatten)]
    file: Original,
}

#[derive(Serialize)]
struct Candidate {
    client: String,
    path: String,
    code: Option<String>,
    duplicate_code: bool,
    folders: Vec<String>,
    files: Vec<Original>,
}

fn name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or_default()
}

fn code(path: &str) -> Option<String> {
    let token = name(path).split_whitespace().next()?;
    let (prefix, number) = token.split_once('-')?;
    (!prefix.is_empty()
        && key(prefix).chars().all(char::is_alphabetic)
        && !number.is_empty()
        && number.bytes().all(|b| b.is_ascii_digit()))
    .then(|| token.to_owned())
}

fn client_code(client: &str, code: Option<&str>) -> Option<(String, String)> {
    Some((key(client), key(code?)))
}

fn package(path: &str) -> bool {
    let label = inventory::section_name(name(path)).replace(['–', '—'], "-");
    matches!(
        label.as_str(),
        "комплекты отправлений" | "подачи" | "ознакомление с делом" | "осмотр объекта"
    ) || (code(path).is_none()
        && (label.ends_with(" - для подачи в суд") || label.ends_with(" - подача в суд")))
}

impl Candidate {
    fn take(client: &str, folder: Folder, all: &mut Vec<Self>) {
        let mut case = Self {
            client: client.to_owned(),
            code: code(&folder.path),
            path: folder.path,
            duplicate_code: false,
            folders: vec![],
            files: folder.files,
        };
        for child in folder.children {
            case.section(child, false, all);
        }
        all.push(case);
    }

    fn section(&mut self, folder: Folder, in_package: bool, all: &mut Vec<Self>) {
        if !in_package && code(&folder.path).is_some() {
            Self::take(&self.client, folder, all);
            return;
        }
        let keep = in_package || package(&folder.path);
        self.folders.push(folder.path);
        self.files.extend(folder.files);
        for child in folder.children {
            self.section(child, keep, all);
        }
    }

    fn pair(&self) -> Option<(String, String)> {
        client_code(&self.client, self.code.as_deref())
    }

    fn matches(&self, words: &[&str]) -> bool {
        let title = format!("{} {}", self.client, name(&self.path));
        if contains(&title, words) {
            return true;
        }
        self.folders
            .iter()
            .map(String::as_str)
            .chain(self.files.iter().filter_map(|f| f.path.to_str()))
            .filter_map(|p| p.strip_prefix(&self.path))
            .any(|p| contains(&format!("{title} {p}"), words))
    }
}

fn contains(text: &str, words: &[&str]) -> bool {
    let text = key(text);
    words.iter().all(|word| text.contains(word))
}

impl Area {
    fn loose(&mut self, folder: Folder, files: &mut Vec<LooseFile>) {
        if folder.path != self.path {
            self.folders.push(folder.path);
        }
        files.extend(folder.files.into_iter().map(|file| LooseFile {
            client: self.client.clone(),
            file,
        }));
        for child in folder.children {
            self.loose(child, files);
        }
    }
}

fn scan(root: &Path, scope: Scope) -> Result<Listing> {
    let root = inventory::root(root)?;
    if root.iter().any(|part| part.to_str().is_some_and(package)) {
        return Err("Сверьте корень архива.".into());
    }
    let mut areas = Vec::new();
    for client in &scope.clients {
        if client.name.trim().is_empty()
            || client.name.trim() != client.name
            || client.cases.split('/').any(package)
        {
            return Err("Сверьте клиента и раздел дел.".into());
        }
        areas.push(client.cases.as_str());
    }
    let trees = inventory::scan(&root, &areas, &scope.exclude)?;
    let mut sections = Vec::new();
    let mut cases = Vec::new();
    let mut unassigned = Vec::new();
    for (client, mut tree) in scope.clients.iter().zip(trees) {
        let mut area = Area {
            client: client.name.clone(),
            path: tree.path.clone(),
            folders: vec![],
        };
        for folder in std::mem::take(&mut tree.children) {
            if package(&folder.path) {
                area.loose(folder, &mut unassigned);
            } else {
                Candidate::take(&client.name, folder, &mut cases);
            }
        }
        area.loose(tree, &mut unassigned);
        sections.push(area);
    }
    cases.sort_by(|a, b| a.path.cmp(&b.path));
    let mut counts = BTreeMap::new();
    for pair in cases.iter().filter_map(Candidate::pair) {
        *counts.entry(pair).or_insert(0usize) += 1;
    }
    for case in &mut cases {
        case.duplicate_code = case.pair().is_some_and(|k| counts[&k] > 1);
    }
    Ok(Listing {
        case_folders: cases.len(),
        client_codes: counts.len(),
        areas: sections,
        cases,
        unassigned,
    })
}

fn settings(root: &Path, source: &Path) -> Result<Scope> {
    let config = inventory::settings(root, source)?;
    Ok(serde_json::from_slice(
        config.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&config),
    )?)
}

pub fn run(args: &[OsString]) -> std::result::Result<(Vec<u8>, bool), &'static str> {
    if matches!(args.first(), Some(a) if a == "inbox") {
        return inbox::run(args);
    }
    if matches!(args.first(), Some(a) if a == "verify" || a == "recover") {
        return receive::recovery::run(args);
    }
    execute(args).map(|bytes| (bytes, true))
}

fn execute(args: &[OsString]) -> std::result::Result<Vec<u8>, &'static str> {
    if matches!(args.first(), Some(a) if a == "open") {
        return opening::run(args);
    }
    if matches!(args.first(), Some(a) if a == "card") {
        return cards::run(args);
    }
    if matches!(args.first(), Some(a) if a == "links") {
        return links::run(args);
    }
    if matches!(args.first(), Some(a) if a == "receive") {
        return receive::run(args);
    }
    if matches!(args.first(), Some(a) if a == "plan" || a == "create") {
        return initialize::run(args);
    }
    if !matches!(args.first(), Some(a) if a == "scan") {
        return reconcile::run(args);
    }
    query(args).map_err(|_| "Опись не готова. Сверьте команду, доступ, исключения и папки архива.")
}

fn query(args: &[OsString]) -> Result<Vec<u8>> {
    let [_, root, scope, tail @ ..] = args else {
        return Err("Проверьте команду.".into());
    };
    let query = match tail {
        [] => None,
        [flag, value] if flag == "--find" => value.to_str().filter(|v| !v.trim().is_empty()),
        _ => return Err("Проверьте параметры поиска.".into()),
    };
    if !tail.is_empty() && query.is_none() {
        return Err("Проверьте запрос.".into());
    }
    let mut listing = scan(root.as_ref(), settings(root.as_ref(), scope.as_ref())?)?;
    if let Some(text) = query {
        let normalized = key(text);
        let words: Vec<_> = normalized.split_whitespace().collect();
        listing.cases.retain(|c| c.matches(&words));
        listing.areas.retain_mut(|area| {
            let client = &area.client;
            area.folders
                .retain(|p| contains(&format!("{client} {p}"), &words));
            !area.folders.is_empty() || contains(&format!("{client} {}", area.path), &words)
        });
        listing.unassigned.retain(|f| {
            let path = f.file.path.display();
            contains(&format!("{} {path}", f.client), &words)
        });
    }
    Ok(serde_json::to_vec_pretty(&listing)?)
}

//! Владелец проверяет будущие имена, затем подтверждает тот же план.
mod folders;

use super::history::Catalog;
use super::{Client, Scope, code, inventory, key, package, reconcile, scan};
use legalflow_archive::creation::{Location, allowed_name};
use legalflow_storage::archive::{self, Snapshot};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

type Result<T> = std::result::Result<T, &'static str>;

const NAMES: &str = "Сверьте список клиентов, названия дел и длину путей.";
const EMPTY: &str = "Выберите пустую личную папку и свободное имя индекса вне неё.";
const APPROVE: &str = "План изменился. Сверьте его с самого начала.";
const RETRY: &str = "Создание не завершено. Сверьте папки и повторите утверждённый план.";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Blueprint {
    clients: Vec<Office>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Office {
    name: String,
    cases: Vec<String>,
}

pub(super) fn label(name: &str) -> String {
    key(&name.split_whitespace().collect::<Vec<_>>().join(" "))
}

pub(super) fn case_name(number: u64, title: &str) -> Result<String> {
    let folder = format!("Д-{number:03} {title}");
    if !allowed_name(title) || code(title).is_some() || !allowed_name(&folder) {
        return Err(NAMES);
    }
    Ok(folder)
}

impl Blueprint {
    fn read(root: &Path, source: &Path) -> Result<(Scope, Vec<String>)> {
        let data = inventory::settings(root, source).map_err(|_| NAMES)?;
        let data = data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&data);
        let template: Self = serde_json::from_slice(data).map_err(|_| NAMES)?;
        template.layout()
    }

    fn layout(self) -> Result<(Scope, Vec<String>)> {
        let mut folders = vec!["00 Входящие".to_owned()];
        let mut clients = Vec::new();
        let mut names = BTreeSet::from([label(&folders[0])]);
        for item in self.clients {
            let name = item.name;
            if !allowed_name(&name) || package(&name) || !names.insert(label(&name)) {
                return Err(NAMES);
            }
            let cases = format!("{name}/Дела");
            folders.extend([
                name.clone(),
                format!("{name}/00 Входящие"),
                format!("{name}/Общие документы"),
                cases.clone(),
            ]);
            let mut titles = BTreeSet::new();
            for (i, title) in item.cases.into_iter().enumerate() {
                if !titles.insert(label(&title)) {
                    return Err(NAMES);
                }
                let folder = format!("{cases}/{}", case_name((i + 1) as u64, &title)?);
                folders.push(folder.clone());
                folders.push(format!("{folder}/00 Входящие"));
            }
            clients.push(Client { name, cases });
        }
        if clients.is_empty() {
            return Err(NAMES);
        }
        Ok((
            Scope {
                clients,
                exclude: vec![],
            },
            folders,
        ))
    }
}

#[derive(Deserialize, Serialize)]
pub(super) struct Managed {
    pub confirmed: Vec<u64>,
    location: String,
    layout: String,
    approval: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    folders: Option<folders::Folders>,
}

pub(super) fn digest<T: Serialize>(value: &T) -> Result<String> {
    let bytes = serde_json::to_vec(value).map_err(|_| NAMES)?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

impl Managed {
    pub fn approve_case<T: Serialize>(&self, data: &T) -> Result<String> {
        digest(&("legalflow-open-1", &self.approval, data))
    }

    pub fn is_root(&self, location: &str) -> bool {
        self.location == location
    }

    pub fn for_write(&self, root: &Path, source: &Path, index: &Path) -> Result<Scope> {
        let (plan, _) = Preview::read(root, source, index)?;
        if plan.approval()? != self.approval {
            return Err(APPROVE);
        }
        self.check_sections(root, &plan.scope)?;
        Ok(plan.scope)
    }

    pub fn scope(&self, root: &Path, source: &Path) -> Result<Scope> {
        self.verify(root)?;
        let layout = Blueprint::read(root, source)?;
        if digest(&layout)? != self.layout {
            return Err(APPROVE);
        }
        self.check_sections(root, &layout.0)?;
        Ok(layout.0)
    }

    pub fn verify(&self, root: &Path) -> Result<()> {
        if !self.is_root(&digest(&Location::open(root).map_err(|_| EMPTY)?)?) {
            return Err(APPROVE);
        }
        Ok(())
    }
}

#[derive(Serialize)]
struct Preview {
    root: Location,
    index: PathBuf,
    folders: Vec<String>,
    scope: Scope,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Pending {
    creating: String,
}

impl Preview {
    fn approval(&self) -> Result<String> {
        digest(&("legalflow-new-1", self))
    }

    fn read(root: &Path, source: &Path, file: &Path) -> Result<(Self, Option<Snapshot>)> {
        let root = Location::open(root).map_err(|_| EMPTY)?;
        if root.path.iter().any(|p| p.to_str().is_some_and(package)) {
            return Err(EMPTY);
        }
        let (scope, folders) = Blueprint::read(&root.path, source)?;
        root.validate(&folders).map_err(|_| NAMES)?;
        let (index, saved) = match inventory::index_path(Some(&root.path), file, true) {
            Ok(index) => {
                root.empty().map_err(|_| EMPTY)?;
                (index, None)
            }
            Err(_) => {
                let index =
                    inventory::index_path(Some(&root.path), file, false).map_err(|_| EMPTY)?;
                let saved = archive::load(&index).map_err(|_| EMPTY)?;
                (index, Some(saved))
            }
        };
        Ok((
            Self {
                root,
                index,
                folders,
                scope,
            },
            saved,
        ))
    }
}

#[derive(Serialize)]
struct Prepared<'a> {
    #[serde(flatten)]
    plan: &'a Preview,
    approve: &'a str,
    state: &'a str,
}

fn state(saved: Option<&Snapshot>, code: &str) -> Result<&'static str> {
    let Some(saved) = saved else {
        return Ok("new");
    };
    if let Ok(p) = serde_json::from_str::<Pending>(&saved.state) {
        if saved.revision != 1 || p.creating != code {
            return Err(APPROVE);
        }
        return Ok("unfinished");
    }
    let existing = reconcile::decode(&saved.state)?;
    if existing.managed.is_some_and(|m| m.approval == code) {
        return Ok("created");
    }
    Err(EMPTY)
}

pub(super) fn unfinished(text: &str) -> bool {
    serde_json::from_str::<Pending>(text).is_ok()
}

fn complete(plan: Preview, saved: Snapshot, code: String) -> Result<()> {
    if state(Some(&saved), &code)? != "unfinished" {
        return Err(RETRY);
    }
    let path = &plan.root.path;
    let mut managed = Managed {
        confirmed: vec![],
        location: digest(&plan.root)?,
        layout: digest(&(&plan.scope, &plan.folders))?,
        approval: code,
        folders: None,
    };
    plan.root.resume(&plan.folders).map_err(|_| RETRY)?;
    managed.begin(path, &plan.scope)?;
    let mut catalog = Catalog::empty(reconcile::identity(path, &plan.scope)?);
    let listing = scan(path, plan.scope).map_err(|_| RETRY)?;
    catalog
        .refresh(listing, reconcile::now())
        .map_err(|_| RETRY)?;
    managed.verify(path)?;
    for case in &catalog.cases {
        let folder = Location::open(&path.join(&case.path)).map_err(|_| RETRY)?;
        managed.confirm_folder(case.id, &folder)?;
    }
    catalog.managed = Some(managed);
    catalog.check_folders(path)?;
    let index = inventory::index_path(Some(path), &plan.index, false).map_err(|_| RETRY)?;
    let data = serde_json::to_string(&catalog).map_err(|_| RETRY)?;
    archive::replace(&index, &saved, &data).map_err(|_| RETRY)
}

pub(super) fn run(args: &[OsString]) -> Result<Vec<u8>> {
    let [action, root, source, flag, file, tail @ ..] = args else {
        return Err(NAMES);
    };
    let approval = match tail {
        [] if action == "plan" => None,
        [option, token] if action == "create" && option == "--approve" => {
            Some(token.to_str().ok_or(APPROVE)?)
        }
        _ => return Err(APPROVE),
    };
    if flag != "--db" {
        return Err(EMPTY);
    }
    let (plan, saved) = Preview::read(root.as_ref(), source.as_ref(), file.as_ref())?;
    let code = plan.approval()?;
    let phase = state(saved.as_ref(), &code)?;
    let Some(approval) = approval else {
        return serde_json::to_vec_pretty(&Prepared {
            plan: &plan,
            approve: &code,
            state: phase,
        })
        .map_err(|_| NAMES);
    };
    if approval != code {
        return Err(APPROVE);
    }
    if phase == "created" {
        return Ok(br#"{"state":"already_created"}"#.to_vec());
    }
    let saved = match saved {
        Some(saved) => saved,
        None => {
            let pending = Pending {
                creating: code.clone(),
            };
            let text = serde_json::to_string(&pending).map_err(|_| RETRY)?;
            archive::create(&plan.index, &text).map_err(|_| EMPTY)?;
            archive::load(&plan.index).map_err(|_| RETRY)?
        }
    };
    complete(plan, saved, code)?;
    Ok(br#"{"state":"created"}"#.to_vec())
}

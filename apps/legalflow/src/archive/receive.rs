//! Одна регистрация на каждое поступление. Совпадение файла
//! не отменяет сведений о другом источнике.
mod bundle;

use super::history::{Case, Catalog};
use super::initialize::digest;
use super::{Original, inventory, reconcile, scan};
use bundle::{Member, Related};
use chrono::NaiveDate;
use legalflow_archive::creation::{Location, allowed_name, fits};
use legalflow_archive::placement;
use legalflow_storage::archive::{self, Snapshot};
use serde::{Deserialize, Serialize};
use std::ffi::OsString;
use std::path::{Path, PathBuf};

type Result<T> = std::result::Result<T, &'static str>;
const FORM: &str = "Сверьте описание поступления, имя и исходный файл.";
const INDEX: &str = "Проверьте индекс, папку оригиналов и утверждённый план.";
const CASE: &str = "Сверьте клиента, код и папку дела. Нужна однозначная связь.";
const AGAIN: &str = "Запись не подтверждена. Сверьте папки и повторите прежнее поступление.";
const CONFLICT: &str = "Поступление с этим номером уже содержит другие сведения.";
const MANUAL: &str = "Нужна ручная сверка имеющихся экземпляров. Файлы не заменены.";

#[derive(Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Form {
    id: String,
    client: String,
    case: String,
    source: String,
    received: NaiveDate,
    file: String,
    date: Option<NaiveDate>,
    title: String,
    section: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    related: Vec<Related>,
}

#[derive(Deserialize, Serialize)]
pub(super) struct Receipt {
    form: Form,
    case_id: u64,
    #[serde(flatten)]
    main: Member,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    parts: Vec<Member>,
}

impl Form {
    fn read(root: &Path, manifest: &Path) -> Result<Self> {
        let raw = inventory::settings(root, manifest).map_err(|_| FORM)?;
        let item: Self = serde_json::from_slice(raw.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&raw))
            .map_err(|_| FORM)?;
        for text in [
            &item.id,
            &item.client,
            &item.case,
            &item.source,
            &item.title,
        ] {
            if text.trim() != text
                || text.is_empty()
                || text.len() > 500
                || text.chars().any(char::is_control)
            {
                return Err(FORM);
            }
        }
        if !allowed_name(&item.title) || !allowed_name(&item.file) {
            return Err(FORM);
        }
        item.validate_files()?;
        Ok(item)
    }

    fn case<'a>(&self, catalog: &'a Catalog) -> Result<&'a Case> {
        let mut matches = catalog
            .cases
            .iter()
            .filter(|c| c.client == self.client && c.code.as_deref() == Some(self.case.as_str()));
        let found = matches.next().ok_or(CASE)?;
        let confirmed = &catalog.managed.as_ref().ok_or(INDEX)?.confirmed;
        if matches.next().is_some()
            || found.missing_since.is_some()
            || found.duplicate_code
            || !confirmed.contains(&found.id)
        {
            return Err(CASE);
        }
        Ok(found)
    }

    fn folder(&self, case: &Case) -> Result<String> {
        let mut section = match self.section.as_str() {
            "Договоры" => "01 Материалы дела/Договоры".to_owned(),
            "00 Входящие" | "01 Материалы дела" | "02 Досудебная работа" | "04 Исполнение" => {
                self.section.clone()
            }
            "Первая инстанция" | "Апелляция" | "Кассация" => {
                let position = match self.section.as_str() {
                    "Первая инстанция" => 1,
                    "Апелляция" => 2,
                    _ => 3,
                };
                let stage = legalflow_archive::instance(&self.section, position, 1).ok_or(FORM)?;
                format!("03 Суд/{stage}")
            }
            _ => return Err(FORM),
        };
        let mut parent = case.path.clone();
        for component in section.split('/') {
            let position = component.split_once(' ').map(|(n, _)| n);
            for path in &case.folders {
                let Some((base, name)) = path.rsplit_once('/') else {
                    return Err(CASE);
                };
                if base != parent || name == component {
                    continue;
                }
                if inventory::section_name(name) == inventory::section_name(component)
                    || position.is_some_and(|n| name.split_whitespace().next() == Some(n))
                {
                    return Err(MANUAL);
                }
            }
            parent = format!("{parent}/{component}");
        }
        if self.section == "Договоры" && !case.folders.contains(&parent) {
            section.truncate("01 Материалы дела".len());
        }
        Ok(format!("{}/{section}", case.path))
    }
}

fn prior<'a>(root: &Path, case: &'a Case, bytes: &[u8]) -> Result<Option<&'a Original>> {
    let template = placement::describe(PathBuf::new(), bytes);
    let mut seen = None;
    for (_, file) in case.available() {
        if file.size == template.size
            && file.sha256 == template.sha256
            && placement::same(root, file, bytes).map_err(|_| MANUAL)?
            && seen.replace(file).is_some()
        {
            return Err(MANUAL);
        }
    }
    Ok(seen)
}

struct Intake<'a> {
    root: PathBuf,
    vault: Location,
    source: &'a Path,
    index: PathBuf,
    catalog: Catalog,
    saved: Snapshot,
    bytes: Vec<Vec<u8>>,
}

impl Intake<'_> {
    fn verify(&self) -> Result<()> {
        let managed = self.catalog.managed.as_ref().ok_or(INDEX)?;
        managed.verify(&self.root)?;
        if Location::open(&self.vault.path).map_err(|_| INDEX)? != self.vault
            || inventory::index_path(Some(&self.root), &self.index, false).map_err(|_| INDEX)?
                != self.index
        {
            return Err(INDEX);
        }
        Ok(())
    }

    fn refresh(&mut self) -> Result<()> {
        self.verify()?;
        let managed = self.catalog.managed.as_ref().ok_or(INDEX)?;
        let scope = managed.for_write(&self.root, self.source, &self.index)?;
        if reconcile::identity(&self.root, &scope)? != self.catalog.scope {
            return Err(INDEX);
        }
        self.catalog.before_scan(&self.root)?;
        let listing = scan(&self.root, scope).map_err(|_| CASE)?;
        self.catalog
            .refresh(listing, reconcile::now())
            .map_err(|_| INDEX)?;
        self.catalog.check_folders(&self.root)
    }

    fn commit(&mut self) -> Result<()> {
        self.verify()?;
        let state = serde_json::to_string(&self.catalog).map_err(|_| INDEX)?;
        let revision = self.saved.revision.checked_add(1).ok_or(INDEX)?;
        archive::replace(&self.index, &self.saved, &state).map_err(|_| AGAIN)?;
        self.saved = Snapshot { state, revision };
        Ok(())
    }

    fn reserve(&mut self, form: Form) -> Result<usize> {
        let case = form.case(&self.catalog)?;
        if let Some(i) = self
            .catalog
            .receipts
            .iter()
            .position(|r| r.form.id == form.id)
        {
            let prior = &self.catalog.receipts[i];
            if prior.form != form || prior.case_id != case.id || !prior.matches(&self.bytes) {
                return Err(CONFLICT);
            }
            return Ok(i);
        }
        let receipt = Receipt::new(form, case, &self.root, &self.bytes)?;
        if receipt
            .members()
            .any(|m| !fits(&self.vault.path.join(m.original(case.id).path)))
        {
            return Err(INDEX);
        }
        if self.catalog.receipts.iter().any(|r| {
            r.pending()
                && r.case_id == case.id
                && r.members()
                    .any(|old| receipt.members().any(|m| m.conflicts(old)))
        }) {
            return Err(AGAIN);
        }
        let position = self.catalog.receipts.len();
        self.catalog.receipts.push(receipt);
        self.commit()?;
        Ok(position)
    }

    fn replay(&self, receipt: &Receipt, case: &Case) -> Result<&'static str> {
        let mut changed = false;
        for (part, bytes) in receipt.members().zip(&self.bytes) {
            let original = part.original(case.id);
            if !placement::same(&self.vault.path, &original, bytes).map_err(|_| MANUAL)? {
                return Err(MANUAL);
            }
            let id = part.document.ok_or(MANUAL)?;
            let Some((_, file)) = case.available().find(|(n, _)| *n == id) else {
                changed = true;
                continue;
            };
            if !placement::same(&self.root, file, bytes).map_err(|_| MANUAL)? {
                changed = true;
            }
        }
        Ok(if changed {
            "recorded_file_changed"
        } else {
            "already_recorded"
        })
    }

    fn publish(&mut self, i: usize) -> Result<&'static str> {
        self.verify()?;
        self.catalog.check_folders(&self.root)?;
        let receipt = &self.catalog.receipts[i];
        let case = receipt.form.case(&self.catalog)?;
        if !receipt.pending() {
            return self.replay(receipt, case);
        }
        let mut work = Vec::new();
        for (index, (part, bytes)) in receipt.members().zip(&self.bytes).enumerate() {
            let target = &part.placed;
            if let Some(earlier) = self.bytes[..index].iter().position(|data| data == bytes) {
                if receipt.members().nth(earlier).ok_or(MANUAL)?.placed.path != target.path {
                    return Err(MANUAL);
                }
                continue;
            }
            let existing = prior(&self.root, case, bytes)?;
            if existing.is_some_and(|file| file.path != target.path)
                || part.reused && existing.is_none()
                || !target.path.starts_with(&case.path)
            {
                return Err(MANUAL);
            }
            if existing.is_none() {
                let folder = PathBuf::from(receipt.form.folder(case)?);
                if target.path.parent() != Some(&folder) {
                    return Err(MANUAL);
                }
                work.push((target, bytes));
            }
        }
        for (member, bytes) in receipt.members().zip(&self.bytes) {
            placement::publish(&self.vault.path, &member.original(case.id), bytes)
                .map_err(|_| AGAIN)?;
        }
        for (target, bytes) in work {
            placement::publish(&self.root, target, bytes).map_err(|_| AGAIN)?;
        }
        self.refresh()?;
        let receipt = &self.catalog.receipts[i];
        let case = receipt.form.case(&self.catalog)?;
        let ids = receipt.verified(case, &self.root, &self.vault.path, &self.bytes)?;
        let receipt = &mut self.catalog.receipts[i];
        for (member, id) in std::iter::once(&mut receipt.main)
            .chain(&mut receipt.parts)
            .zip(ids)
        {
            member.document = Some(id);
        }
        self.commit()?;
        Ok("recorded")
    }
}

pub(super) fn run(args: &[OsString]) -> Result<Vec<u8>> {
    let [_, root, source, db, index, option, folder, form] = args else {
        return Err(FORM);
    };
    if db != "--db" || option != "--originals" {
        return Err(FORM);
    }
    let root = inventory::root(root.as_ref()).map_err(|_| INDEX)?;
    let vault = Location::open(folder.as_ref()).map_err(|_| INDEX)?;
    let index = inventory::index_path(Some(&root), index.as_ref(), false).map_err(|_| INDEX)?;
    if vault.path.starts_with(&root)
        || root.starts_with(&vault.path)
        || index.starts_with(&vault.path)
    {
        return Err(INDEX);
    }
    let saved = archive::load(&index).map_err(|_| INDEX)?;
    let mut catalog = reconcile::decode(&saved.state)?;
    catalog.managed.as_ref().ok_or(INDEX)?.verify(&root)?;
    let identity = digest(&vault)?;
    if let Some(bound) = &catalog.originals {
        if bound != &identity {
            return Err(INDEX);
        }
    } else {
        vault.empty().map_err(|_| INDEX)?;
        catalog.originals = Some(identity);
    }
    let form_path = placement::form_path(&root, &vault.path, form.as_ref()).map_err(|_| FORM)?;
    let form = Form::read(&root, &form_path)?;
    let source = Path::new(source);
    let mut work = Intake {
        root,
        vault,
        source,
        index,
        catalog,
        saved,
        bytes: Vec::new(),
    };
    work.refresh()?;
    form.case(&work.catalog)?;
    work.bytes = form.read_all(
        &work.root,
        &work.vault.path,
        &form_path,
        &work.index,
        source,
    )?;
    let pos = work.reserve(form)?;
    let state = work.publish(pos)?;
    let receipt = &work.catalog.receipts[pos];
    let case = receipt.form.case(&work.catalog)?;
    let current = |member: &Member, input: &[u8]| {
        case.available()
            .find(|(id, file)| Some(*id) == member.document && file.matches(input))
            .map(|(_, file)| file.path.clone())
    };
    let related: Vec<_> = receipt
        .parts
        .iter()
        .zip(&receipt.form.related)
        .enumerate()
        .map(|(i, (part, description))| {
            serde_json::json!({
                "description": description, "document": part.document,
                "current": current(part, &work.bytes[i + 1]), "original": part.original(case.id)
            })
        })
        .collect();
    serde_json::to_vec_pretty(&serde_json::json!({
        "state": state, "receipt": receipt, "original": receipt.main.original(case.id),
        "current": current(&receipt.main, &work.bytes[0]), "related": related
    }))
    .map_err(|_| AGAIN)
}

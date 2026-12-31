//! Одна регистрация на каждое поступление. Совпадение файла
//! не отменяет сведений о другом источнике.
use super::history::{Case, Catalog};
use super::initialize::digest;
use super::{Original, inventory, reconcile, scan};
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
}

#[derive(Deserialize, Serialize)]
pub(super) struct Receipt {
    form: Form,
    case_id: u64,
    placed: Original,
    reused: bool,
    pub document: Option<u64>,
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
        item.ext()?;
        Ok(item)
    }

    fn ext(&self) -> Result<&str> {
        let (_, ext) = self.file.rsplit_once('.').ok_or(FORM)?;
        match ext.to_ascii_lowercase().as_str() {
            "pdf" | "doc" | "docx" | "odt" | "txt" | "rtf" | "xls" | "xlsx" | "ods" | "png"
            | "tif" | "tiff" | "jpg" | "jpeg" | "xml" | "sig" | "eml" | "zip" => Ok(ext),
            _ => Err(FORM),
        }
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

impl Receipt {
    fn new(form: Form, case: &Case, root: &Path, bytes: &[u8]) -> Result<Self> {
        let folder = form.folder(case)?;
        let existing = prior(root, case, bytes)?;
        let placed = if let Some(file) = existing {
            file.clone()
        } else {
            let day = form
                .date
                .map_or_else(|| "Без даты".to_owned(), |date| date.to_string());
            let title = format!("{day} {}", form.title);
            placement::free(root, &folder, &title, form.ext()?, bytes, case.reserved())
                .map_err(|_| FORM)?
        };
        Ok(Self {
            form,
            case_id: case.id,
            placed,
            reused: existing.is_some(),
            document: None,
        })
    }

    fn original(&self) -> Original {
        let mut original = self.placed.clone();
        original.path = format!("Дело {}/{}", self.case_id, original.sha256).into();
        original
    }
}

struct Intake<'a> {
    root: PathBuf,
    vault: Location,
    source: &'a Path,
    index: PathBuf,
    catalog: Catalog,
    saved: Snapshot,
    bytes: Vec<u8>,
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
        let listing = scan(&self.root, scope).map_err(|_| CASE)?;
        self.catalog
            .refresh(listing, reconcile::now())
            .map_err(|_| INDEX)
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
            if prior.form != form || prior.case_id != case.id || !prior.placed.matches(&self.bytes)
            {
                return Err(CONFLICT);
            }
            return Ok(i);
        }
        let receipt = Receipt::new(form, case, &self.root, &self.bytes)?;
        if !fits(&self.vault.path.join(receipt.original().path)) {
            return Err(INDEX);
        }
        if self.catalog.receipts.iter().any(|r| {
            r.document.is_none()
                && r.case_id == case.id
                && (inventory::key(&r.placed.path.to_string_lossy())
                    == inventory::key(&receipt.placed.path.to_string_lossy())
                    || r.placed.sha256 == receipt.placed.sha256)
        }) {
            return Err(AGAIN);
        }
        let position = self.catalog.receipts.len();
        self.catalog.receipts.push(receipt);
        self.commit()?;
        Ok(position)
    }

    fn publish(&mut self, i: usize) -> Result<&'static str> {
        self.verify()?;
        let receipt = &self.catalog.receipts[i];
        let case = receipt.form.case(&self.catalog)?;
        let original = receipt.original();
        let vault = &self.vault.path;
        if let Some(id) = receipt.document {
            if !placement::same(vault, &original, &self.bytes).map_err(|_| MANUAL)? {
                return Err(MANUAL);
            }
            if let Some((_, file)) = case.available().find(|(n, _)| *n == id)
                && placement::same(&self.root, file, &self.bytes).map_err(|_| MANUAL)?
            {
                return Ok("already_recorded");
            }
            return Ok("recorded_file_changed");
        }
        let target = &receipt.placed;
        let existing = prior(&self.root, case, &self.bytes)?;
        if existing.is_some_and(|file| file.path != target.path)
            || receipt.reused && existing.is_none()
            || !target.path.starts_with(&case.path)
        {
            return Err(MANUAL);
        }
        if existing.is_none() {
            let check = PathBuf::from(receipt.form.folder(case)?);
            if target.path.parent() != Some(&check) {
                return Err(MANUAL);
            }
        }
        placement::publish(vault, &original, &self.bytes).map_err(|_| AGAIN)?;
        if existing.is_none() {
            placement::publish(&self.root, target, &self.bytes).map_err(|_| AGAIN)?;
        }
        self.refresh()?;
        let receipt = &self.catalog.receipts[i];
        let case = receipt.form.case(&self.catalog)?;
        if receipt.case_id != case.id {
            return Err(AGAIN);
        }
        let (document, file) = case
            .available()
            .find(|(_, f)| f.path == receipt.placed.path)
            .ok_or(AGAIN)?;
        if !placement::same(&self.root, file, &self.bytes).map_err(|_| AGAIN)?
            || !placement::same(&self.vault.path, &original, &self.bytes).map_err(|_| AGAIN)?
        {
            return Err(AGAIN);
        }
        self.catalog.receipts[i].document = Some(document);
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
    let bytes = placement::input(&root, &vault.path, &form_path, &form.file, &index, source)
        .map_err(|_| FORM)?;
    let mut work = Intake {
        root,
        vault,
        source,
        index,
        catalog,
        saved,
        bytes,
    };
    work.refresh()?;
    let pos = work.reserve(form)?;
    let state = work.publish(pos)?;
    let receipt = &work.catalog.receipts[pos];
    let current = receipt
        .form
        .case(&work.catalog)?
        .available()
        .find(|(id, file)| Some(*id) == receipt.document && file.matches(&work.bytes))
        .map(|(_, file)| &file.path);
    serde_json::to_vec_pretty(&serde_json::json!({
        "state": state, "receipt": receipt, "original": receipt.original(), "current": current
    }))
    .map_err(|_| AGAIN)
}

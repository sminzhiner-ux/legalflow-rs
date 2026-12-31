//! Проверка по копии индекса. Не нужны ни рабочие файлы, ни дерево
//! первоначального приёма. Копию хранилища не назначаем действующей.
use super::{Catalog, Location, Original, Receipt, Result, Snapshot, allowed_name, archive};
use super::{digest, inventory, placement, reconcile};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{OsStr, OsString};
use std::path::PathBuf;

const ARGS: &str = "Проверьте номер поступления, исходное имя и папку для извлечения.";
const INDEX: &str = "Сверьте индекс, сведения о поступлениях и отдельную папку оригиналов.";
const MISSING: &str = "Оригинал недоступен или изменён. Проверьте другую копию.";
const PENDING: &str = "Приём не завершён. Восстановите сведения о поступлении.";
const TARGET: &str = "Укажите свободную закрытую папку рядом с индексом. Проверьте права и место.";

struct Backup {
    index: PathBuf,
    snapshot: Snapshot,
    catalog: Catalog,
    vault: Location,
    registered: bool,
}

impl Receipt {
    fn items<'a>(&'a self, catalog: &Catalog) -> Result<Vec<(&'a str, Original)>> {
        let case = catalog
            .confirmed(self.case_id, &self.form.client)
            .ok_or(INDEX)?;
        if self.pending() {
            return Err(PENDING);
        }
        if !case
            .code
            .as_ref()
            .is_some_and(|c| inventory::key(c) == inventory::key(&self.form.case))
            || self.form.related.len() != self.parts.len()
        {
            return Err(INDEX);
        }
        self.form.validate_files().map_err(|_| INDEX)?;
        self.form
            .entries()
            .zip(self.members())
            .map(|((name, _, _), part)| {
                if !case.recorded(part.document.ok_or(INDEX)?, &part.placed) {
                    return Err(INDEX);
                }
                Ok((name, part.original(case.id)))
            })
            .collect()
    }
}

impl Backup {
    fn open(file: &OsStr, folder: &OsStr) -> Result<Self> {
        let index = inventory::index_path(None, file.as_ref(), false).map_err(|_| INDEX)?;
        let vault = Location::open(folder.as_ref()).map_err(|_| INDEX)?;
        if index.starts_with(&vault.path) {
            return Err(INDEX);
        }
        let snapshot = archive::load(&index).map_err(|_| INDEX)?;
        let catalog = reconcile::decode(&snapshot.state)?;
        let registered = catalog.originals.as_ref().ok_or(INDEX)? == &digest(&vault)?;
        let mut ids = BTreeSet::new();
        if catalog.receipts.is_empty() || catalog.receipts.iter().any(|r| !ids.insert(&r.form.id)) {
            return Err(INDEX);
        }
        Ok(Self {
            index,
            snapshot,
            catalog,
            vault,
            registered,
        })
    }

    fn current<T>(&self, action: impl FnOnce() -> T) -> Result<T> {
        if inventory::index_path(None, &self.index, false).map_err(|_| INDEX)? != self.index
            || Location::open(&self.vault.path).map_err(|_| INDEX)? != self.vault
        {
            return Err(INDEX);
        }
        archive::with_current(&self.index, &self.snapshot, action).map_err(|_| INDEX)
    }

    fn verify(&self) -> Result<(Value, bool)> {
        let mut checked = BTreeMap::new();
        let mut pending = vec![];
        let mut problems = vec![];
        for receipt in &self.catalog.receipts {
            if receipt.pending() {
                pending.push(&receipt.form.id);
                continue;
            }
            for (name, file) in receipt.items(&self.catalog)? {
                let key = (file.path.clone(), file.size);
                let valid = checked
                    .entry(key)
                    .or_insert_with(|| placement::original(&self.vault.path, &file).is_ok());
                if !*valid {
                    problems.push(json!({"receipt":receipt.form.id,"file":name}));
                }
            }
        }
        let ok = !checked.is_empty() && pending.is_empty() && problems.is_empty();
        self.current(|| (json!({
            "ok":ok, "registered_location":self.registered, "checked":reconcile::now(),
            "unique_files":checked.len(), "valid_files":checked.values().filter(|v| **v).count(),
            "pending":pending, "problems":problems
        }), ok))
    }

    fn separate_target(&self, to: &str) -> Result<Location> {
        if !allowed_name(to) {
            return Err(TARGET);
        }
        let folder = self.index.with_file_name(to);
        let target = Location::open(&folder).map_err(|_| TARGET)?;
        if target.path != folder
            || target.path.starts_with(&self.vault.path)
            || self.vault.path.starts_with(&target.path)
        {
            return Err(TARGET);
        }
        let managed = self.catalog.managed.as_ref().ok_or(INDEX)?;
        let vault = self.catalog.originals.as_ref().ok_or(INDEX)?;
        // Даже если индекс перенесён, не выдаём в зарегистрированные
        // папки и их вложенные разделы, в том числе после потери файлов.
        for place in target.enclosing() {
            let parent = place.map_err(|_| TARGET)?;
            managed.unbound(&parent).map_err(|_| TARGET)?;
            let key = digest(&parent)?;
            if managed.is_root(&key) || &key == vault {
                return Err(TARGET);
            }
        }
        Ok(target)
    }

    fn recover(&self, id: &str, to: &str, one: Option<&str>) -> Result<(Value, bool)> {
        let target = self.separate_target(to)?;
        let receipt = self
            .catalog
            .receipts
            .iter()
            .find(|r| r.form.id == id)
            .ok_or(ARGS)?;
        let mut files = vec![];
        let mut total = 0;
        let mut report = vec![];
        for (i, (name, file)) in receipt.items(&self.catalog)?.into_iter().enumerate() {
            if one.is_some_and(|s| name != s) {
                continue;
            }
            let bytes = placement::original(&self.vault.path, &file).map_err(|_| MISSING)?;
            total += bytes.len();
            if total > super::bundle::MAX_TOTAL {
                return Err(INDEX);
            }
            files.push((name, bytes));
            let part = i.checked_sub(1).and_then(|n| receipt.form.related.get(n));
            report.push(json!({"file":name,"sha256":file.sha256,"size":file.size,"related":part}));
        }
        if files.is_empty() {
            return Err(ARGS);
        }
        let existing = self
            .current(|| placement::extract(&target, &files))?
            .map_err(|_| TARGET)?;
        Ok((
            json!({
                "registered_location":self.registered, "receipt":id, "source":receipt.form.source,
                "received":receipt.form.received, "client":receipt.form.client, "case":receipt.form.case,
                "whole_receipt":files.len() == receipt.parts.len() + 1,
                "files":report, "into":to, "matched":existing, "created":files.len() - existing
            }),
            true,
        ))
    }
}

pub(in crate::archive) fn run(args: &[OsString]) -> Result<(Vec<u8>, bool)> {
    let [action, db, file, option, folder, extra @ ..] = args else {
        return Err(ARGS);
    };
    if db != "--db" || option != "--originals" {
        return Err(ARGS);
    }
    let backup = Backup::open(file, folder)?;
    let (report, ok) = match extra {
        [] if action == "verify" => backup.verify()?,
        [flag, id, out, to, rest @ ..]
            if action == "recover" && flag == "--receipt" && out == "--into" =>
        {
            let one = match rest {
                [all] if all == "--all" => None,
                [key, name] if key == "--file" => Some(name.to_str().ok_or(ARGS)?),
                _ => return Err(ARGS),
            };
            backup.recover(id.to_str().ok_or(ARGS)?, to.to_str().ok_or(ARGS)?, one)?
        }
        _ => return Err(ARGS),
    };
    Ok((serde_json::to_vec_pretty(&report).map_err(|_| INDEX)?, ok))
}

//! Личный снимок сверки. Не публикуем индекс, корень оригиналов и
//! параметры подтверждения. Имена и описания встраиваем только как данные.
use super::cards::Target;
use super::history::{Catalog, in_package};
use super::{links, reconcile};
use legalflow_archive::placement;
use legalflow_storage::archive::{self, Snapshot};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::path::Path;

const SAVE: &str = "Обзор не сохранён. Укажите новое имя .html без пути рядом с индексом.";
const PAGE: &str = include_str!("overview/index.html");
const STYLE: &str = include_str!("overview/style.css");
const SCRIPT: &str = include_str!("overview/view.js");

pub(super) fn save(
    root: &Path,
    index: &Path,
    name: &OsStr,
    catalog: &Catalog,
    saved: &Snapshot,
) -> Result<Vec<u8>, &'static str> {
    let name = name.to_str().ok_or(SAVE)?;
    let folder = root.to_str().ok_or(SAVE)?;
    #[cfg(windows)]
    let folder = folder.strip_prefix(r"\\?\").unwrap_or(folder);
    let (html, _) = render(catalog, Some(folder), None)?;
    archive::with_current(index, saved, || {
        placement::report(root, index, name, html.as_bytes())
    })
    .map_err(|_| "Опись могла измениться. Повторите формирование обзора.")?
    .map_err(|_| SAVE)?;
    serde_json::to_vec(&json!({"report":name,"checked":catalog.checked})).map_err(|_| SAVE)
}

pub(super) fn render(
    catalog: &Catalog,
    folder: Option<&str>,
    selected: Option<(&Target, &str)>,
) -> Result<(String, usize), &'static str> {
    let cases: Vec<_> = catalog
        .cases
        .iter()
        .filter(|c| {
            selected.is_none_or(|(target, _)| {
                target.includes(c) && catalog.confirmed(c.id, &c.client).is_some()
            })
        })
        .collect();
    let ids: BTreeSet<_> = cases.iter().map(|c| c.id).collect();
    let clients: Vec<_> = catalog
        .areas
        .iter()
        .filter(|a| match selected {
            None => true,
            Some((Target::Client(name), _)) => &a.client == name,
            Some((Target::Case(_), _)) => cases.iter().any(|c| c.client == a.client),
        })
        .map(|a| &a.client)
        .collect();
    let confirmed = catalog.managed.as_ref().map(|m| {
        m.confirmed
            .iter()
            .filter(|id| ids.contains(*id))
            .collect::<Vec<_>>()
    });
    let receipts: Vec<_> = catalog
        .receipts
        .iter()
        .filter(|r| ids.contains(&r.case_id))
        .collect();
    let links: Vec<_> = links::active(catalog)
        .into_iter()
        .filter(|l| ids.contains(&l.decision.target_case))
        .collect();
    let loose = if selected.is_some() {
        &[][..]
    } else {
        &catalog.unassigned[..]
    };
    let mut files = BTreeMap::new();
    for case in &cases {
        for (_, file) in case.present() {
            let state = if receipts.iter().any(|r| r.awaiting(case.id, file)) {
                "pending"
            } else if in_package(&file.path) {
                "package"
            } else {
                "present"
            };
            files.insert(&file.path, state);
        }
    }
    for item in loose {
        files.insert(&item.file.path, "unassigned");
    }
    for file in links.iter().filter_map(|l| l.current) {
        files.insert(&file.path, "present");
    }
    let data = json!({
        "folder":folder, "windows":cfg!(windows),
        "here":selected.map(|(_, here)| here), "target":selected.map(|(t, _)| t),
        "checked": catalog.checked, "created": reconcile::now(), "clients":clients,
        "cases":cases, "loose":loose, "confirmed":confirmed,
        "pairs": cases.iter().map(|c| super::client_code(&c.client, c.code.as_deref())).collect::<Vec<_>>(),
        "pending": receipts.iter().map(|r| r.pending()).collect::<Vec<_>>(),
        "files":files, "receipts":receipts, "links":links
    });
    let snapshot = serde_json::to_string(&data)
        .map_err(|_| SAVE)?
        .replace('<', "\\u003c");
    let tag = format!("{:x}", Sha256::digest(snapshot.as_bytes()));
    let html = PAGE
        .replace("{{style}}", STYLE)
        .replace("{{script}}", SCRIPT)
        .replace("{{tag}}", &tag)
        .replace("{{snapshot}}", &snapshot);
    Ok((html, cases.len()))
}

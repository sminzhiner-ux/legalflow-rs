//! Личный снимок сверки. Не публикуем индекс, корень оригиналов и
//! параметры подтверждения. Имена и описания встраиваем только как данные.
use super::history::{Catalog, in_package};
use super::{links, reconcile};
use legalflow_archive::placement;
use legalflow_storage::archive::{self, Snapshot};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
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
    let mut files = BTreeMap::new();
    for case in &catalog.cases {
        for (_, file) in case.present() {
            let state = if catalog.receipts.iter().any(|r| r.awaiting(case.id, file)) {
                "pending"
            } else if in_package(&file.path) {
                "package"
            } else {
                "present"
            };
            files.insert(&file.path, state);
        }
    }
    for item in &catalog.unassigned {
        files.insert(&item.file.path, "unassigned");
    }
    let folder = root.to_str().ok_or(SAVE)?;
    #[cfg(windows)]
    let folder = folder.strip_prefix(r"\\?\").unwrap_or(folder);
    let data = json!({
        "folder": folder, "windows": cfg!(windows),
        "checked": catalog.checked, "created": reconcile::now(),
        "clients": catalog.areas.iter().map(|a| &a.client).collect::<Vec<_>>(),
        "cases": catalog.cases, "loose": catalog.unassigned,
        "pairs": catalog.cases.iter().map(|c| super::client_code(&c.client, c.code.as_deref())).collect::<Vec<_>>(),
        "pending": catalog.receipts.iter().map(|r| r.pending()).collect::<Vec<_>>(),
        "confirmed": catalog.managed.as_ref().map(|m| &m.confirmed),
        "files": files, "receipts": catalog.receipts,
        "links": links::active(catalog)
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
    archive::with_current(index, saved, || {
        placement::report(root, index, name, html.as_bytes())
    })
    .map_err(|_| "Опись могла измениться. Повторите формирование обзора.")?
    .map_err(|_| SAVE)?;
    serde_json::to_vec(&json!({"report":name,"checked":catalog.checked})).map_err(|_| SAVE)
}

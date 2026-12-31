//! Один источник поступления и упорядоченный состав. Файл подписи
//! связан с указанным документом, достоверность подписи здесь не проверяется.
use super::{CASE, FORM, Form, MANUAL, Receipt, Result, prior};
use super::{Case, NaiveDate, Original, Path, allowed_name, inventory, placement};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub(super) const MAX_TOTAL: usize = 64 * 1024 * 1024;

#[derive(Deserialize, Serialize, PartialEq)]
enum Role {
    #[serde(rename = "подпись")]
    Signature,
    #[serde(rename = "приложение")]
    Attachment,
    #[serde(rename = "xml")]
    Xml,
}

#[derive(Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(super) struct Related {
    role: Role,
    file: String,
    #[serde(rename = "for")]
    parent: String,
    title: String,
    date: Option<NaiveDate>,
}

#[derive(Deserialize, Serialize)]
pub(super) struct Member {
    pub placed: Original,
    pub reused: bool,
    pub document: Option<u64>,
}

fn extension(name: &str) -> Result<&str> {
    let (_, ext) = name.rsplit_once('.').ok_or(FORM)?;
    match ext.to_ascii_lowercase().as_str() {
        "pdf" | "doc" | "docx" | "odt" | "txt" | "rtf" | "xls" | "xlsx" | "ods" | "png" | "tif"
        | "tiff" | "jpg" | "jpeg" | "xml" | "sig" | "eml" | "zip" | "p7s" | "sgn" | "sign" => {
            Ok(ext)
        }
        _ => Err(FORM),
    }
}

impl Form {
    pub(super) fn entries(&self) -> impl Iterator<Item = (&str, &str, Option<NaiveDate>)> {
        std::iter::once((self.file.as_str(), self.title.as_str(), self.date)).chain(
            self.related
                .iter()
                .map(|p| (p.file.as_str(), p.title.as_str(), p.date)),
        )
    }

    pub(super) fn validate_files(&self) -> Result<()> {
        if self.related.len() > 31 {
            return Err(FORM);
        }
        let mut names = BTreeSet::new();
        for (name, title, _) in self.entries() {
            if !allowed_name(name) || !allowed_name(title) || !names.insert(inventory::key(name)) {
                return Err(FORM);
            }
            extension(name)?;
        }
        for part in &self.related {
            let ext = extension(&part.file)?.to_ascii_lowercase();
            match part.role {
                Role::Signature if !matches!(ext.as_str(), "sig" | "sgn" | "sign" | "p7s") => {
                    return Err(FORM);
                }
                Role::Xml if ext != "xml" => return Err(FORM),
                _ => {}
            }
            // Родитель может идти дальше по описи. Порядок из источника не меняем.
            let mut link = &part.parent;
            let mut visited = BTreeSet::new();
            while link != &self.file {
                if !visited.insert(link) {
                    return Err(FORM);
                }
                let parent = self.related.iter().find(|p| &p.file == link).ok_or(FORM)?;
                if parent.role == Role::Signature {
                    return Err(FORM);
                }
                link = &parent.parent;
            }
        }
        Ok(())
    }

    pub(super) fn read_all(
        &self,
        root: &Path,
        vault: &Path,
        path: &Path,
        db: &Path,
        config: &Path,
    ) -> Result<Vec<Vec<u8>>> {
        let mut total = 0;
        let mut files = Vec::new();
        for (name, _, _) in self.entries() {
            let bytes = placement::input(root, vault, path, name, db, config).map_err(|_| FORM)?;
            total += bytes.len();
            if total > MAX_TOTAL {
                return Err(FORM);
            }
            files.push(bytes);
        }
        Ok(files)
    }
}

impl Member {
    pub fn original(&self, case_id: u64) -> Original {
        let mut original = self.placed.clone();
        original.path = format!("Дело {case_id}/{}", original.sha256).into();
        original
    }

    pub fn conflicts(&self, other: &Original) -> bool {
        inventory::key(&self.placed.path.to_string_lossy())
            == inventory::key(&other.path.to_string_lossy())
            || self.placed.sha256 == other.sha256
    }
}

impl Receipt {
    pub(super) fn new(form: Form, case: &Case, root: &Path, data: &[Vec<u8>]) -> Result<Self> {
        if form.related.len() + 1 != data.len() {
            return Err(FORM);
        }
        let folder = form.folder(case)?;
        let mut members: Vec<Member> = Vec::new();
        for (index, (name, title, date)) in form.entries().enumerate() {
            let bytes = &data[index];
            let copy = data[..index].iter().position(|item| item == bytes);
            let existing = match copy {
                Some(i) => Some(&members[i].placed),
                None => prior(root, case, bytes)?,
            };
            let reused = existing.is_some();
            let placed = if let Some(file) = existing {
                file.clone()
            } else {
                let day = date.map_or_else(|| "Без даты".to_owned(), |d| d.to_string());
                let title = format!("{day} {title}");
                let reserved = case
                    .reserved()
                    .chain(members.iter().map(|m| m.placed.path.clone()));
                placement::free(root, &folder, &title, extension(name)?, bytes, reserved)
                    .map_err(|_| FORM)?
            };
            members.push(Member {
                placed,
                reused,
                document: None,
            });
        }
        Ok(Self {
            form,
            case_id: case.id,
            main: members.remove(0),
            parts: members,
        })
    }

    pub(super) fn members(&self) -> impl Iterator<Item = &Member> {
        std::iter::once(&self.main).chain(&self.parts)
    }

    pub(super) fn matches(&self, files: &[Vec<u8>]) -> bool {
        self.form.related.len() == self.parts.len()
            && self.parts.len() + 1 == files.len()
            && self
                .members()
                .zip(files)
                .all(|(m, data)| m.placed.matches(data))
    }

    pub(in crate::archive) fn pending(&self) -> bool {
        self.members().any(|m| m.document.is_none())
    }

    pub(in crate::archive) fn awaiting(&self, case: u64, file: &Original) -> bool {
        self.case_id == case
            && self.pending()
            && self
                .members()
                .any(|part| !part.reused && part.conflicts(file))
    }

    pub(super) fn verified(
        &self,
        case: &Case,
        root: &Path,
        vault: &Path,
        data: &[Vec<u8>],
    ) -> Result<Vec<u64>> {
        if case.id != self.case_id || !self.matches(data) {
            return Err(CASE);
        }
        let mut ids = Vec::new();
        for (member, bytes) in self.members().zip(data) {
            let (id, file) = case
                .available()
                .find(|(_, f)| f.path == member.placed.path)
                .ok_or(MANUAL)?;
            if !placement::same(root, file, bytes).map_err(|_| MANUAL)?
                || !placement::same(vault, &member.original(case.id), bytes).map_err(|_| MANUAL)?
            {
                return Err(MANUAL);
            }
            ids.push(id);
        }
        Ok(ids)
    }
}

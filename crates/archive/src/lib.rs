//! Документы в папках дел и проверка выбранных разделов архива.
pub mod creation;
pub mod inventory;
pub mod placement;

#[cfg(test)]
mod tests;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use tempfile::NamedTempFile;
use unicode_normalization::UnicodeNormalization;

#[derive(Clone, Deserialize, Serialize)]
pub struct Original {
    pub path: PathBuf,
    pub size: u64,
    pub sha256: String,
}

impl Original {
    pub fn matches(&self, data: &[u8]) -> bool {
        self.size == data.len() as u64 && self.sha256 == checksum(data)
    }

    /// Возвращаем именно проверенные байты. Не доверяем сохранённому имени,
    /// размеру, переходам к родителю и ссылкам из папки дела.
    pub fn read_verified(&self, root: &Path) -> io::Result<Vec<u8>> {
        if self.size > 32 * 1024 * 1024 {
            return Err(invalid());
        }
        directory(root)?;
        let mut path = root.to_owned();
        let mut parts = self.path.components().peekable();
        while let Some(part) = parts.next() {
            let Component::Normal(name) = part else {
                return Err(invalid());
            };
            path.push(name);
            if parts.peek().is_some() {
                directory(&path)?;
            }
        }
        if regular(&path)?.len() != self.size || path.canonicalize()? != path {
            return Err(invalid());
        }
        let mut bytes = Vec::new();
        fs::File::open(path)?
            .take(self.size + 1)
            .read_to_end(&mut bytes)?;
        if !self.matches(&bytes) {
            return Err(invalid());
        }
        Ok(bytes)
    }
}

pub struct Plan {
    pub file: Original,
    root: PathBuf,
    temp: Option<NamedTempFile>,
}

fn invalid() -> io::Error {
    io::ErrorKind::InvalidData.into()
}

fn directory(path: &Path) -> io::Result<()> {
    if !path.symlink_metadata()?.is_dir() || path.canonicalize()? != path {
        return Err(invalid());
    }
    Ok(())
}

fn child(parent: &Path, name: &str, create: bool) -> io::Result<Option<PathBuf>> {
    let path = parent.join(name);
    if !path.try_exists()? {
        if !create {
            return Ok(None);
        }
        fs::create_dir(&path)?;
    }
    directory(&path)?;
    Ok(Some(path))
}

fn regular(path: &Path) -> io::Result<fs::Metadata> {
    let meta = path.symlink_metadata()?;
    if !meta.is_file() {
        return Err(invalid());
    }
    Ok(meta)
}

fn checksum(data: &[u8]) -> String {
    format!("{:x}", Sha256::digest(data))
}

fn matching(path: &Path, file: &Original, bytes: Option<&[u8]>) -> io::Result<bool> {
    if regular(path)?.len() != file.size {
        return Ok(false);
    }
    let mut buf = Vec::new();
    fs::File::open(path)?
        .take(file.size.saturating_add(1))
        .read_to_end(&mut buf)?;
    Ok(buf.len() as u64 == file.size
        && checksum(&buf) == file.sha256
        && bytes.is_none_or(|data| buf == data))
}

fn search(root: &Path, file: &Original, bytes: Option<&[u8]>) -> io::Result<Option<PathBuf>> {
    directory(root)?;
    let mut pending = vec![root.to_owned()];
    let mut found = None;
    let mut multiple = false;
    while let Some(folder) = pending.pop() {
        for entry in fs::read_dir(folder)? {
            let entry = entry?;
            let path = entry.path();
            let kind = entry.file_type()?;
            if kind.is_dir() {
                directory(&path)?;
                pending.push(path);
            } else if kind.is_file()
                && path
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("pdf"))
                && matching(&path, file, bytes)?
            {
                let relative = path.strip_prefix(root).map_err(|_| invalid())?.to_owned();
                if relative == file.path {
                    return Ok(Some(relative));
                }
                if found.replace(relative).is_some() {
                    multiple = true;
                }
            }
        }
    }
    if multiple { Err(invalid()) } else { Ok(found) }
}

/// После прерывания или ручного переименования сверяем локальный экземпляр.
pub fn recover(root: &Path, file: &Original) -> io::Result<Option<PathBuf>> {
    search(root, file, None)
}

pub fn instance(stage: &str, position: usize, occurrence: usize) -> Option<String> {
    let name = match stage.trim().to_lowercase().as_str() {
        "первая инстанция" => "Первая инстанция",
        "апелляционная инстанция" | "апелляция" => "Апелляция",
        "кассационная инстанция" | "кассация" => "Кассация",
        "надзорная инстанция" | "надзор" => "Надзор",
        "верховный суд" | "верховный суд рф" => "Верховный суд",
        _ => return None,
    };
    let suffix = if occurrence > 1 {
        " повторно"
    } else {
        ""
    };
    Some(format!("{position:02} {name}{suffix}"))
}

fn portable(text: &str) -> String {
    text.nfc()
        .map(|c| match c {
            '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => ' ',
            '\u{2013}' | '\u{2014}' => '-',
            c if c.is_control() || ('\u{202a}'..='\u{202e}').contains(&c) => ' ',
            c => c,
        })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(76)
        .collect::<String>()
        .trim_end_matches(['.', ' '])
        .to_owned()
}

fn next_name(target: &Path, title: &str) -> io::Result<PathBuf> {
    let mut used = std::collections::BTreeSet::new();
    for entry in fs::read_dir(target)? {
        let name = entry?.file_name();
        let name = name.to_string_lossy().nfc().collect::<String>();
        used.insert(name.to_lowercase());
    }
    let title = portable(title);
    for n in 1..=10000 {
        let suffix = if n == 1 {
            String::new()
        } else {
            format!(" - {n}")
        };
        let name = format!("{title}{suffix}.pdf");
        if !used.contains(&name.to_lowercase()) {
            let path = target.join(name);
            if path.to_string_lossy().encode_utf16().count() > 259 {
                return Err(invalid());
            }
            return Ok(path);
        }
    }
    Err(invalid())
}

/// Сначала сравниваем файлы всего дела, затем готовим публикацию без замены.
pub fn prepare(root: &Path, folder: &str, title: &str, bytes: &[u8]) -> io::Result<Plan> {
    let mut parts = Path::new(folder).components();
    if !matches!(parts.next(), Some(Component::Normal(s)) if s == folder)
        || parts.next().is_some()
        || portable(folder) != folder
    {
        return Err(invalid());
    }
    let mut file = Original {
        size: bytes.len() as u64,
        sha256: checksum(bytes),
        path: PathBuf::new(),
    };
    let temp = if let Some(relative) = search(root, &file, Some(bytes))? {
        file.path = relative;
        None
    } else {
        let court = child(root, "03 Суд", true)?.ok_or_else(invalid)?;
        let group = child(&court, folder, true)?.ok_or_else(invalid)?;
        let target = child(&group, "Судебные акты", false)?.unwrap_or(group);
        let path = next_name(&target, title)?;
        file.path = path.strip_prefix(root).map_err(|_| invalid())?.into();
        let mut temp = NamedTempFile::new_in(target)?;
        temp.write_all(bytes)?;
        temp.as_file().sync_all()?;
        if !matching(temp.path(), &file, Some(bytes))? {
            return Err(invalid());
        }
        Some(temp)
    };
    Ok(Plan {
        root: root.to_owned(),
        file,
        temp,
    })
}

impl Plan {
    pub fn publish(self) -> io::Result<()> {
        let target = self.root.join(&self.file.path);
        directory(target.parent().ok_or_else(invalid)?)?;
        if let Some(temp) = self.temp {
            temp.persist_noclobber(&target).map_err(|e| e.error)?;
        }
        if !matching(&target, &self.file, None)? {
            return Err(invalid());
        }
        Ok(())
    }
}

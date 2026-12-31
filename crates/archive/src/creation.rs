//! Начало нового архива только в выбранной пустой папке владельца.
use super::invalid;
use super::inventory::{archive_root, component, hidden, key, local_disk, root};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use unicode_normalization::UnicodeNormalization;

#[derive(Clone, Deserialize, PartialEq, Serialize)]
pub struct Location {
    pub path: PathBuf,
    directory: (u64, u64),
    created: Option<std::time::SystemTime>,
}

impl Location {
    /// Проверяем одно место в действующем разделе. Остальные папки
    /// клиента оставляем на месте, в них могут быть рабочие материалы.
    pub fn vacant(&self, name: &str) -> io::Result<bool> {
        if !allowed_name(name) || Self::open(&self.path)? != *self {
            return Err(invalid());
        }
        super::inventory::unique_spelling(&self.path, name)?;
        let child = self.path.join(name);
        match child.symlink_metadata() {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(true),
            Ok(_) if root(&child)? == child => Ok(false),
            _ => Err(invalid()),
        }
    }

    pub fn add(&self, name: &str, contents: &[String], resume: bool) -> io::Result<Self> {
        let path = self.path.join(name);
        if self.vacant(name)? {
            if !fits(&path) {
                return Err(invalid());
            }
            fs::create_dir(&path)?;
        } else if !resume {
            return Err(invalid());
        }
        let folder = Self::open(&path)?;
        folder.resume(contents)?;
        Ok(folder)
    }

    pub fn complete(&self, folders: &[String]) -> io::Result<bool> {
        self.validate(folders)?;
        let allowed = folders.iter().map(|p| self.path.join(p)).collect();
        let mut found = BTreeSet::new();
        inspect(&self.path, &allowed, &mut found)?;
        Ok(allowed == found && Self::open(&self.path)? == *self)
    }

    pub fn open(base: &Path) -> io::Result<Self> {
        let path = archive_root(base)?;
        let name = path.file_name().and_then(|n| n.to_str());
        if !name.is_some_and(allowed_name) {
            return Err(invalid());
        }
        Self::identify(path)
    }

    /// Для чтения существующей папки применяем правила описи.
    /// Юрист может выбрать другое написание или длинное имя.
    pub fn existing(base: &Path, relative: &str) -> io::Result<Option<Self>> {
        if !relative.split('/').all(component) {
            return Err(invalid());
        }
        match archive_root(&base.join(relative)) {
            Ok(path) => Self::identify(path).map(Some),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// От выбранного места до корня тома. Имя существующего предка
    /// может отличаться от правил для создания новых папок.
    pub fn enclosing(&self) -> impl Iterator<Item = io::Result<Self>> + '_ {
        self.path
            .ancestors()
            .filter(|p| p.file_name().is_some())
            .map(|p| Self::identify(archive_root(p)?))
    }

    fn identify(path: PathBuf) -> io::Result<Self> {
        if !local_disk(&path) {
            return Err(invalid());
        }
        #[cfg(unix)]
        let directory = {
            use std::os::unix::fs::MetadataExt;
            let meta = path.metadata()?;
            (meta.dev(), meta.ino())
        };
        #[cfg(windows)]
        let directory = {
            use winapi_util::{Handle, file};
            let info = file::information(Handle::from_path_any(&path)?)?;
            (info.volume_serial_number(), info.file_index())
        };
        if directory.1 == 0 {
            return Err(invalid());
        }
        let created = path.metadata()?.created().ok();
        Ok(Self {
            path,
            directory,
            created,
        })
    }

    pub fn empty(&self) -> io::Result<()> {
        if Self::open(&self.path)? != *self || fs::read_dir(&self.path)?.next().is_some() {
            return Err(invalid());
        }
        Ok(())
    }

    /// Удостоверяем каталог независимо от его текущего имени.
    pub fn identity(&self) -> impl Serialize {
        (self.directory, self.created)
    }

    pub fn validate(&self, folders: &[String]) -> io::Result<()> {
        let mut names = BTreeSet::new();
        let mut paths = BTreeSet::new();
        for item in folders {
            let folder = Path::new(item);
            let parent = folder.parent().ok_or_else(invalid)?;
            if !item.split('/').all(allowed_name)
                || !names.insert(key(item))
                || (!parent.as_os_str().is_empty() && !paths.contains(parent))
                || !fits(&self.path.join(item))
            {
                return Err(invalid());
            }
            paths.insert(folder);
        }
        Ok(())
    }

    /// После прерывания принимаем только подмножество утверждённых
    /// папок. Даже один неизвестный файл останавливает продолжение.
    pub fn resume(&self, folders: &[String]) -> io::Result<()> {
        self.validate(folders)?;
        if Self::open(&self.path)? != *self {
            return Err(invalid());
        }
        let allowed: BTreeSet<_> = folders.iter().map(|p| self.path.join(p)).collect();
        let mut found = BTreeSet::new();
        inspect(&self.path, &allowed, &mut found)?;
        for relative in folders {
            let path = self.path.join(relative);
            if !found.contains(&path) {
                let parent = path.parent().ok_or_else(invalid)?;
                if root(parent)? != parent {
                    return Err(invalid());
                }
                fs::create_dir(&path)?;
            }
        }
        if !self.complete(folders)? {
            return Err(invalid());
        }
        Ok(())
    }
}

fn inspect(
    path: &Path,
    allowed: &BTreeSet<PathBuf>,
    found: &mut BTreeSet<PathBuf>,
) -> io::Result<()> {
    for entry in fs::read_dir(path)? {
        let child = entry?.path();
        if !allowed.contains(&child) || root(&child)? != child || !found.insert(child.clone()) {
            return Err(invalid());
        }
        inspect(&child, allowed, found)?;
    }
    Ok(())
}

pub fn allowed_name(name: &str) -> bool {
    if !component(name)
        || name.trim() != name
        || name.len() > 255
        || hidden(name)
        || name.starts_with("~$")
        || name.contains(['*', '?', '"', '<', '>', '|'])
        || name
            .chars()
            .any(|c| matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
        || name.chars().count() > 100
        || !name.nfc().eq(name.chars())
    {
        return false;
    }
    let base = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_uppercase();
    !matches!(
        base.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) && !["COM", "LPT"].into_iter().any(|p| {
        base.strip_prefix(p)
            .is_some_and(|s| s.chars().count() == 1 && "0123456789¹²³".contains(s))
    })
}

pub fn fits(path: &Path) -> bool {
    path.to_str()
        .is_some_and(|s| s.encode_utf16().count() <= 247)
}

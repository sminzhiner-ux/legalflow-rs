//! Просмотр явно разрешённых разделов. Никакой записи в исходное дерево.
use crate::{Original, directory, invalid};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::fs::{self, File, Metadata};
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};
use unicode_normalization::UnicodeNormalization;

pub struct Folder {
    pub path: String,
    pub files: Vec<Original>,
    pub children: Vec<Folder>,
}

pub fn key(text: &str) -> String {
    text.nfc().collect::<String>().to_lowercase()
}

pub fn section_name(name: &str) -> String {
    let name = key(name).replace('ё', "е");
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    name.trim_start_matches(|c: char| c.is_ascii_digit() || " .-_".contains(c))
        .to_owned()
}

pub(super) fn hidden(name: &str) -> bool {
    let name = section_name(name);
    if name.starts_with("договоры и расчеты") {
        return true;
    }
    matches!(
        name.as_str(),
        "закрыто"
            | "закрытые"
            | "личное"
            | "личные"
            | "резервные копии"
            | "архив"
            | "@eadir"
            | "#recycle"
    )
}

pub(super) fn component(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with(['.', ' '])
        && !name.ends_with(['.', ' '])
        && !name.contains(['\\', '/', ':'])
        && !name.chars().any(char::is_control)
}

fn checked(text: &str) -> io::Result<String> {
    if !text.split('/').all(component) {
        return Err(invalid());
    }
    Ok(key(text))
}

fn plain(meta: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // Включая точки соединения каталогов.
        if meta.file_attributes() & 0x400 != 0 {
            return false;
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.is_file() && meta.nlink() != 1 {
            return false;
        }
    }
    meta.is_dir() || meta.is_file()
}

/// Проверяем каждый компонент до перехода в него. Абсолютный путь
/// после canonicalize отличается от входа, в частности на Windows.
pub fn root(path: &Path) -> io::Result<PathBuf> {
    if !path.is_absolute() || path.components().any(|c| c == Component::ParentDir) {
        return Err(invalid());
    }
    for part in path.ancestors().collect::<Vec<_>>().into_iter().rev() {
        let meta = part.symlink_metadata()?;
        if !meta.is_dir() || !plain(&meta) {
            return Err(invalid());
        }
    }
    path.canonicalize()
}

pub(super) fn archive_root(path: &Path) -> io::Result<PathBuf> {
    let path = root(path)?;
    for part in path.components() {
        if let Component::Normal(name) = part
            && hidden(name.to_str().ok_or_else(invalid)?)
        {
            return Err(invalid());
        }
    }
    Ok(path)
}

fn external(file: &Path) -> io::Result<PathBuf> {
    let path = std::path::absolute(file)?;
    let parent = root(path.parent().ok_or_else(invalid)?)?;
    let path = parent.join(path.file_name().ok_or_else(invalid)?);
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(invalid)?;
    if !component(name) {
        return Err(invalid());
    }
    Ok(path)
}

pub(super) fn outside(base: &Path, file: &Path) -> io::Result<PathBuf> {
    let base = archive_root(base)?;
    let path = external(file)?;
    if base.parent().is_none() || path.starts_with(base) {
        return Err(invalid());
    }
    Ok(path)
}

pub(super) fn local_disk(path: &Path) -> bool {
    #[cfg(windows)]
    {
        use std::path::Prefix;
        matches!(
            path.components().next(),
            Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::VerbatimDisk(_) | Prefix::Disk(_))
        )
    }
    #[cfg(not(windows))]
    {
        path.is_absolute()
    }
}

/// Индекс владельца хранится отдельно от каталога документов.
pub fn index_path(base: Option<&Path>, file: &Path, new: bool) -> io::Result<PathBuf> {
    let path = match base {
        Some(base) => outside(base, file)?,
        None if !new => external(file)?,
        _ => return Err(invalid()),
    };
    if !local_disk(&path) {
        return Err(invalid());
    }
    for suffix in ["-journal", "-shm", "-wal"] {
        if path
            .to_string_lossy()
            .to_ascii_lowercase()
            .ends_with(suffix)
        {
            return Err(invalid());
        }
        let mut side = path.as_os_str().to_owned();
        side.push(suffix);
        if !matches!(Path::new(&side).symlink_metadata(), Err(e) if e.kind() == io::ErrorKind::NotFound)
        {
            return Err(invalid());
        }
    }
    if new {
        if !matches!(path.symlink_metadata(), Err(e) if e.kind() == io::ErrorKind::NotFound) {
            return Err(invalid());
        }
    } else {
        let info = regular_external(&path)?;
        unchanged(&info, &open_single(&path)?.metadata()?)?;
    }
    Ok(path)
}

pub(super) fn regular_external(path: &Path) -> io::Result<Metadata> {
    let info = path.symlink_metadata()?;
    if !info.is_file() || !plain(&info) || path.canonicalize()? != path {
        return Err(invalid());
    }
    Ok(info)
}

pub fn settings(base: &Path, file: &Path) -> io::Result<Vec<u8>> {
    let path = outside(base, file)?;
    read_single(&path, 1_048_576)
}

pub(super) fn read_single(path: &Path, limit: u64) -> io::Result<Vec<u8>> {
    let info = regular_external(path)?;
    if info.len() > limit {
        return Err(invalid());
    }
    let mut bytes = Vec::new();
    open_single(path)?
        .take(info.len() + 1)
        .read_to_end(&mut bytes)?;
    unchanged(&info, &path.symlink_metadata()?)?;
    if bytes.len() as u64 != info.len() {
        return Err(invalid());
    }
    Ok(bytes)
}

fn unchanged(before: &Metadata, after: &Metadata) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if (before.dev(), before.ino()) != (after.dev(), after.ino()) {
            return Err(invalid());
        }
    }
    if !plain(after) || before.len() != after.len() || before.modified()? != after.modified()? {
        return Err(invalid());
    }
    Ok(())
}

fn open_single(path: &Path) -> io::Result<File> {
    let file = File::open(path)?;
    #[cfg(windows)]
    if winapi_util::file::information(&file)?.number_of_links() != 1 {
        return Err(invalid());
    }
    Ok(file)
}

fn describe(path: &Path, relative: &str, before: &Metadata) -> io::Result<Original> {
    if !before.is_file() || !plain(before) || path.canonicalize()? != path {
        return Err(invalid());
    }
    let file = open_single(path)?;
    unchanged(before, &file.metadata()?)?;
    let mut hash = Sha256::new();
    let mut input = (&file).take(before.len().saturating_add(1));
    let size = io::copy(&mut input, &mut hash)?;
    unchanged(before, &file.metadata()?)?;
    unchanged(before, &path.symlink_metadata()?)?;
    if size != before.len() {
        return Err(invalid());
    }
    Ok(Original {
        path: relative.into(),
        size,
        sha256: format!("{:x}", hash.finalize()),
    })
}

fn inspect(
    base: &Path,
    relative: &str,
    excluded: &BTreeSet<String>,
    depth: usize,
) -> io::Result<Folder> {
    let path = base.join(relative);
    let before = path.symlink_metadata()?;
    if depth > 64 || !plain(&before) {
        return Err(invalid());
    }
    directory(&path)?;
    let mut names = Vec::new();
    for entry in fs::read_dir(&path)? {
        let name = entry?.file_name().into_string().map_err(|_| invalid())?;
        if name.starts_with('.') || name.starts_with("~$") {
            continue;
        }
        let child = format!("{relative}/{name}");
        if excluded.contains(&child) {
            continue;
        }
        if !component(&name) {
            return Err(invalid());
        }
        names.push(child);
    }
    names.sort();
    let mut folder = Folder {
        path: relative.to_owned(),
        files: vec![],
        children: vec![],
    };
    for child in names {
        let target = base.join(&child);
        let info = target.symlink_metadata()?;
        if !plain(&info) {
            return Err(invalid());
        }
        if info.is_dir() {
            if hidden(child.rsplit('/').next().ok_or_else(invalid)?) {
                continue;
            }
            let nested = inspect(base, &child, excluded, depth + 1)?;
            folder.children.push(nested);
        } else {
            folder.files.push(describe(&target, &child, &info)?);
        }
    }
    unchanged(&before, &path.symlink_metadata()?)?;
    Ok(folder)
}

fn exclusions(paths: &[String]) -> io::Result<BTreeSet<String>> {
    let excluded: BTreeSet<_> = paths.iter().cloned().collect();
    for path in &excluded {
        checked(path)?;
        for (end, _) in path.match_indices('/') {
            let parent = &path[..end];
            let name = parent.rsplit('/').next().ok_or_else(invalid)?;
            if excluded.contains(parent) || hidden(name) || name.starts_with("~$") {
                return Err(invalid());
            }
        }
    }
    Ok(excluded)
}

fn exclusion(base: &Path, areas: &[&str], path: &str) -> io::Result<()> {
    let Some((area, rest)) = areas.iter().find_map(|area| {
        path.strip_prefix(*area)?
            .strip_prefix('/')
            .map(|rest| (area, rest))
    }) else {
        return Err(invalid());
    };
    let mut parent = base.join(area);
    for part in rest.split('/') {
        let mut present = false;
        for entry in fs::read_dir(&parent)? {
            if entry?.file_name() == part {
                present = true;
                break;
            }
        }
        if !present {
            return Err(invalid());
        }
        parent.push(part);
        if parent != base.join(path) && root(&parent)? != parent {
            return Err(invalid());
        }
    }
    Ok(())
}

pub fn scan(base: &Path, areas: &[&str], exclude: &[String]) -> io::Result<Vec<Folder>> {
    let excluded = exclusions(exclude)?;
    let base = archive_root(base)?;
    let mut selected = Vec::new();
    for area in areas {
        let area_key = PathBuf::from(checked(area)?);
        if area.split('/').any(|s| hidden(s) || s.starts_with("~$"))
            || selected
                .iter()
                .any(|p: &PathBuf| p.starts_with(&area_key) || area_key.starts_with(p))
        {
            return Err(invalid());
        }
        let path = base.join(area);
        if root(&path)? != path {
            return Err(invalid());
        }
        selected.push(area_key);
    }
    for path in &excluded {
        exclusion(&base, areas, path)?;
    }
    if selected.is_empty() {
        return Err(invalid());
    }
    areas
        .iter()
        .map(|s| inspect(&base, s, &excluded, 0))
        .collect()
}

pub(super) fn unique_spelling(parent: &Path, name: &str) -> io::Result<()> {
    let wanted = key(name);
    for entry in fs::read_dir(parent)? {
        let present = entry?.file_name();
        if present != name && key(present.to_str().ok_or_else(invalid)?) == wanted {
            return Err(invalid());
        }
    }
    Ok(())
}

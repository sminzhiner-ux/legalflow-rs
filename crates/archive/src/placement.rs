//! Проверка исходных байтов и запись без замены в личный архив.
use super::creation::{allowed_name, fits};
use super::inventory::{archive_root, key, local_disk, outside, read_single, root};
use super::{Original, checksum, invalid};
use std::fs;
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};
use tempfile::NamedTempFile;

const MAX: u64 = 32 * 1024 * 1024;

/// Имя без пути. Отчёт остаётся в той же закрытой папке, что и индекс.
pub fn report(base: &Path, index: &Path, name: &str, bytes: &[u8]) -> io::Result<()> {
    if !allowed_name(name)
        || !name.ends_with(".html")
        || bytes.len() as u64 > MAX
        || !local_disk(base)
    {
        return Err(invalid());
    }
    let path = outside(base, &index.with_file_name(name))?;
    let dir = archive_root(path.parent().ok_or_else(invalid)?)?;
    if !local_disk(&dir)
        || !matches!(path.symlink_metadata(), Err(e) if e.kind() == io::ErrorKind::NotFound)
    {
        return Err(invalid());
    }
    publish(&dir, &describe(name.into(), bytes), bytes)
}

pub fn input(
    base: &Path,
    vault: &Path,
    form: &Path,
    name: &str,
    index: &Path,
    config: &Path,
) -> io::Result<Vec<u8>> {
    if !allowed_name(name) {
        return Err(invalid());
    }
    let form = outside(base, form)?;
    let dir = archive_root(form.parent().ok_or_else(invalid)?)?;
    let file = outside(base, &dir.join(name))?;
    if file.starts_with(vault) || file == form || file == index || file == outside(base, config)? {
        return Err(invalid());
    }
    let data = read_single(&file, MAX)?;
    if data.is_empty() || data.starts_with(b"SQLite format 3\0") {
        return Err(invalid());
    }
    Ok(data)
}

pub fn describe(path: PathBuf, data: &[u8]) -> Original {
    Original {
        path,
        sha256: checksum(data),
        size: data.len() as u64,
    }
}

fn directory(base: &Path, relative: &Path, write: bool) -> io::Result<PathBuf> {
    let mut path = root(base)?;
    for part in relative.components() {
        let Component::Normal(name) = part else {
            return Err(invalid());
        };
        let name = name.to_str().ok_or_else(invalid)?;
        if !allowed_name(name) {
            return Err(invalid());
        }
        if write {
            unique_spelling(&path, name)?;
        }
        path.push(name);
        if write && matches!(path.symlink_metadata(), Err(e) if e.kind() == io::ErrorKind::NotFound)
        {
            if !fits(&path) {
                return Err(invalid());
            }
            fs::create_dir(&path)?;
        }
        if root(&path)? != path {
            return Err(invalid());
        }
    }
    Ok(path)
}

fn unique_spelling(parent: &Path, name: &str) -> io::Result<()> {
    let wanted = key(name);
    for entry in fs::read_dir(parent)? {
        let present = entry?.file_name();
        if present != name && key(present.to_str().ok_or_else(invalid)?) == wanted {
            return Err(invalid());
        }
    }
    Ok(())
}

fn contents(base: &Path, file: &Original) -> io::Result<Vec<u8>> {
    let Some(parent) = file.path.parent() else {
        return Err(invalid());
    };
    let dir = directory(base, parent, false)?;
    let name = file.path.file_name().ok_or_else(invalid)?;
    read_single(&dir.join(name), MAX)
}

pub fn same(base: &Path, file: &Original, data: &[u8]) -> io::Result<bool> {
    Ok(file.matches(data) && contents(base, file)? == data)
}

/// Исходники приёма лежат под именем контрольной суммы в каталоге дела.
pub fn original(base: &Path, file: &Original) -> io::Result<Vec<u8>> {
    if file.sha256.len() != 64
        || !file.sha256.bytes().all(|b| b.is_ascii_hexdigit())
        || file.path.file_name().and_then(|n| n.to_str()) != Some(file.sha256.as_str())
        || file.size == 0
        || file.size > MAX
    {
        return Err(invalid());
    }
    let bytes = contents(base, file)?;
    if !file.matches(&bytes) {
        return Err(invalid());
    }
    Ok(bytes)
}

/// Выбираем свободное имя ещё до регистрации намерения.
pub fn free(
    base: &Path,
    folder: &str,
    stem: &str,
    ext: &str,
    bytes: &[u8],
    reserved: impl Iterator<Item = PathBuf>,
) -> io::Result<Original> {
    let parent = Path::new(folder);
    let mut used = std::collections::BTreeSet::new();
    for path in reserved.filter(|p| p.parent() == Some(parent)) {
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(invalid)?;
        used.insert(key(name));
    }
    match directory(base, parent, false) {
        Ok(dir) => {
            for entry in fs::read_dir(dir)? {
                let name = entry?.file_name();
                used.insert(key(name.to_str().ok_or_else(invalid)?));
            }
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    for i in 1..=10000 {
        let suffix = if i == 1 {
            String::new()
        } else {
            format!(" - {i}")
        };
        let name = format!("{stem}{suffix}.{ext}");
        let path = PathBuf::from(format!("{folder}/{name}"));
        if !allowed_name(&name) || !fits(&base.join(&path)) {
            return Err(invalid());
        }
        if !used.contains(&key(&name)) {
            return Ok(describe(path, bytes));
        }
    }
    Err(invalid())
}

pub fn publish(base: &Path, file: &Original, bytes: &[u8]) -> io::Result<()> {
    publish_in(base, file, bytes, None)
}

fn publish_in(
    base: &Path,
    file: &Original,
    bytes: &[u8],
    temporary: Option<&Path>,
) -> io::Result<()> {
    let name = file
        .path
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(invalid)?;
    if !file.matches(bytes) || !allowed_name(name) || !fits(&base.join(&file.path)) {
        return Err(invalid());
    }
    let dir = directory(base, file.path.parent().ok_or_else(invalid)?, true)?;
    unique_spelling(&dir, name)?;
    let path = dir.join(name);
    if matches!(path.symlink_metadata(), Err(e) if e.kind() == io::ErrorKind::NotFound) {
        let mut tmp = NamedTempFile::new_in(temporary.unwrap_or(&dir))?;
        tmp.write_all(bytes)?;
        tmp.as_file().sync_all()?;
        if read_single(tmp.path(), MAX)? != bytes {
            return Err(invalid());
        }
        tmp.persist_noclobber(&path).map_err(|e| e.error)?;
    }
    if !same(base, file, bytes)? {
        return Err(invalid());
    }
    Ok(())
}

pub fn form_path(base: &Path, vault: &Path, path: &Path) -> io::Result<PathBuf> {
    let form = outside(base, path)?;
    if form.starts_with(vault) {
        return Err(invalid());
    }
    archive_root(form.parent().ok_or_else(invalid)?)?;
    Ok(form)
}

/// В отдельной папке могут быть только уже извлечённые исходные
/// экземпляры с теми же именами и байтами. Ничего не удаляем.
pub fn extract(target: &super::creation::Location, files: &[(&str, Vec<u8>)]) -> io::Result<usize> {
    let check = || -> io::Result<usize> {
        if super::creation::Location::open(&target.path)? != *target {
            return Err(invalid());
        }
        let mut existing = 0;
        for entry in fs::read_dir(&target.path)? {
            let path = entry?.path();
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .ok_or_else(invalid)?;
            let (_, bytes) = files.iter().find(|(n, _)| *n == name).ok_or_else(invalid)?;
            if read_single(&path, MAX)? != *bytes {
                return Err(invalid());
            }
            existing += 1;
        }
        Ok(existing)
    };
    let mut keys = std::collections::BTreeSet::new();
    for (name, data) in files {
        if !allowed_name(name)
            || !fits(&target.path.join(name))
            || !keys.insert(key(name))
            || data.len() as u64 > MAX
        {
            return Err(invalid());
        }
    }
    let existing = check()?;
    // При остановке во время записи временный файл останется рядом
    // с индексом. В папке извлечения появятся только готовые экземпляры.
    let temporary = target.path.parent().ok_or_else(invalid)?;
    for (name, bytes) in files {
        if super::creation::Location::open(&target.path)? != *target {
            return Err(invalid());
        }
        let copy = describe(PathBuf::from(name), bytes);
        publish_in(&target.path, &copy, bytes, Some(temporary))?;
    }
    if check()? != files.len() {
        return Err(invalid());
    }
    Ok(existing)
}

/// Страница живёт в существующей папке. Чужой вариант регистра и ссылки
/// на другие файлы не дают права на замену.
pub fn page_state(base: &Path, relative: &Path) -> io::Result<Option<String>> {
    let parent = directory(base, relative.parent().ok_or_else(invalid)?, false)?;
    let name = relative
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(invalid)?;
    if !name.ends_with(".html") || !allowed_name(name) || !fits(&parent.join(name)) {
        return Err(invalid());
    }
    unique_spelling(&parent, name)?;
    let path = parent.join(name);
    if matches!(path.symlink_metadata(), Err(e) if e.kind() == io::ErrorKind::NotFound) {
        return Ok(None);
    }
    let bytes = read_single(&path, MAX)?;
    if path.symlink_metadata()?.permissions().readonly() {
        return Err(invalid());
    }
    Ok(Some(checksum(&bytes)))
}

pub fn page_fits(size: usize) -> bool {
    size as u64 <= MAX
}

/// В папке в это время не должно быть сторонних писателей. Непосредственно
/// перед заменой вновь сверяем байты прежней, зарегистрированной страницы.
pub fn page(base: &Path, relative: &Path, before: Option<&str>, html: &[u8]) -> io::Result<()> {
    if !page_fits(html.len()) || page_state(base, relative)?.as_deref() != before {
        return Err(invalid());
    }
    let path = base.join(relative);
    let mut temp = NamedTempFile::new_in(path.parent().ok_or_else(invalid)?)?;
    temp.write_all(html)?;
    temp.as_file().sync_all()?;
    if read_single(temp.path(), MAX)? != html || page_state(base, relative)?.as_deref() != before {
        return Err(invalid());
    }
    if before.is_some() {
        let old = fs::OpenOptions::new().write(true).open(&path)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let a = old.metadata()?;
            let b = temp.as_file().metadata()?;
            if (a.uid(), a.gid(), a.mode()) != (b.uid(), b.gid(), b.mode()) {
                return Err(invalid());
            }
        }
        drop(old);
        temp.persist(&path).map_err(|e| e.error)?;
    } else {
        temp.persist_noclobber(&path).map_err(|e| e.error)?;
    }
    if read_single(&path, MAX)? != html {
        return Err(invalid());
    }
    Ok(())
}

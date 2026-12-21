//! Очередь обращений к одному профилю. Для карточек блокировка охватывает
//! обход, для старых актов - только один запрос и фиксацию результата.
use super::{Action, Case, Pages, Request, Result};
use legalflow_storage::Store;
use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

fn guard(db: &Path) -> Result<File> {
    let mut path = db.canonicalize()?.into_os_string();
    path.push(".kad-lock");
    let guard = File::options()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path)?;
    guard.lock()?;
    Ok(guard)
}

fn directory(mut guard: &File) -> Result<PathBuf> {
    let root = std::env::var_os("LEGALFLOW_KAD_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .ok_or("Нужна отдельная папка для сеанса КАД")?;
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    if !root.try_exists()? {
        builder.create(&root)?;
    }
    if !root.symlink_metadata()?.is_dir() {
        return Err("Недоступна папка сеанса КАД".into());
    }
    let root = root.canonicalize()?;
    let mut name = String::new();
    Read::by_ref(&mut guard)
        .take(128)
        .read_to_string(&mut name)?;
    if name.is_empty() {
        let profile = legalflow_kad::live::new_profile(&root)?;
        guard.write_all(profile.as_bytes())?;
        guard.sync_all()?;
        name = profile;
    }
    let valid = name
        .strip_prefix("kad-")
        .is_some_and(|s| s.len() == 24 && s.as_bytes().iter().all(u8::is_ascii_alphanumeric));
    let path = root.join(name);
    if !valid || !path.symlink_metadata()?.is_dir() || path.canonicalize()? != path {
        return Err("Проверьте каталог профиля КАД".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if path.metadata()?.permissions().mode() & 0o077 != 0
            || root.metadata()?.permissions().mode() & 0o077 != 0
        {
            return Err("Ограничьте доступ к профилю КАД".into());
        }
    }
    for child in ["profile", "assets"] {
        let child = path.join(child);
        match child.symlink_metadata() {
            Ok(meta) if meta.is_dir() && child.canonicalize()? == child => (),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            _ => return Err("Недопустимый каталог сеанса КАД".into()),
        }
    }
    Ok(path)
}

impl Request {
    pub(super) fn open_source(&mut self, db: &Path) -> Result<(Store, Option<File>)> {
        if !matches!(self.pages, Some(Pages::Live)) {
            return Ok((Store::open(db)?, None));
        }
        let mut store = Store::open_live(db)?;
        if self.action == Action::Stop {
            return Ok((store, None));
        }
        let lock = guard(db)?;
        let home = directory(&lock)?;
        let tx = store.case_session()?;
        if db.canonicalize()?.starts_with(&home)
            || self.folder.as_ref().is_some_and(|dir| {
                dir.canonicalize()
                    .is_ok_and(|p| p.starts_with(&home) || home.starts_with(p))
            })
        {
            return Err("Профиль КАД должен храниться отдельно".into());
        }
        for key in tx.keys()? {
            if Case::read(&tx, &key)?.is_some_and(|c| c.archive.overlaps(&home)) {
                return Err("Профиль КАД пересекается с папкой дела".into());
            }
        }
        tx.finish()?;
        self.home = home;
        Ok((store, (self.action != Action::Documents).then_some(lock)))
    }

    pub(super) fn document_guard(&self, db: &Path) -> Result<Option<File>> {
        if matches!(self.pages, Some(Pages::Live)) {
            return Ok(Some(guard(db)?));
        }
        Ok(None)
    }
}

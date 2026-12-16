use super::*;

#[test]
fn repeats_renames_and_different_bytes_under_the_same_name() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = &tmp.path().canonicalize()?;
    let folder = "01 Первая инстанция";
    let title = "2030-01-14 Определение";
    let plan = prepare(root, folder, title, b"original")?;
    let first = plan.file.clone();
    assert!(!root.join(&first.path).exists());
    plan.publish()?;
    assert_eq!(fs::read(root.join(&first.path))?, b"original");
    let repeat = prepare(root, "02 Апелляция", "Под другим именем", b"original")?;
    assert_eq!(repeat.file.path, first.path);
    repeat.publish()?;
    let other = prepare(root, folder, title, b"modified")?;
    assert_ne!(other.file.path, first.path);
    let second = other.file.clone();
    other.publish()?;
    assert_eq!(fs::read(root.join(second.path))?, b"modified");
    let renamed = root.join("Моя правка.pdf");
    fs::rename(root.join(&first.path), &renamed)?;
    assert_eq!(recover(root, &first)?.unwrap(), Path::new("Моя правка.pdf"));
    assert_eq!(fs::read(renamed)?, b"original");
    Ok(())
}

#[test]
fn known_path_precedes_multiple_identical_copies() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = &tmp.path().canonicalize()?;
    let plan = prepare(root, "01 Первая инстанция", "2030-01-10 Акт", b"same")?;
    let saved = plan.file.clone();
    plan.publish()?;
    fs::write(root.join("one.pdf"), b"same")?;
    fs::write(root.join("two.pdf"), b"same")?;
    assert_eq!(recover(root, &saved)?, Some(saved.path.clone()));
    fs::remove_file(root.join(&saved.path))?;
    assert!(recover(root, &saved).is_err());
    Ok(())
}

#[test]
fn publication_never_replaces_a_concurrent_file_or_follows_a_link() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = &tmp.path().canonicalize()?;
    let folder = "01 Первая инстанция";
    let plan = prepare(root, folder, "2030-01-14 Акт / ..", b"original")?;
    let target = root.join(&plan.file.path);
    fs::write(&target, b"other")?;
    assert!(plan.publish().is_err());
    assert_eq!(fs::read(target)?, b"other");
    assert!(prepare(root, "../wrong", "Акт", b"body").is_err());
    #[cfg(unix)]
    {
        let outside = tempfile::tempdir()?;
        let link = root.join("03 Суд").join(folder).join("Судебные акты");
        std::os::unix::fs::symlink(outside.path(), link)?;
        assert!(prepare(root, folder, "Акт", b"body").is_err());
        assert_eq!(fs::read_dir(outside.path())?.count(), 0);
    }
    Ok(())
}

use legalflow_storage::{Store, archive};
use std::fs;

#[test]
fn unfinished_or_stale_survey_does_not_replace_a_confirmed_one() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("index");
    assert!(archive::create(&path, "{").is_err());
    assert!(!path.exists());
    archive::create(&path, "[1]").unwrap();
    assert!(archive::create(&path, "[0]").is_err());
    assert!(Store::open(&path).is_err());
    let old = archive::load(&path).unwrap();
    assert_eq!(old.state, "[1]");
    assert!(archive::replace(&path, &old, "broken").is_err());
    assert_eq!(archive::load(&path).unwrap().revision, 1);
    archive::replace(&path, &old, "[2]").unwrap();
    assert!(archive::replace(&path, &old, "[3]").is_err());
    let current = archive::load(&path).unwrap();
    assert_eq!(current.state, "[2]");
    assert_eq!(current.revision, 2);
    let copy = tmp.path().join("copy");
    fs::copy(&path, &copy).unwrap();
    assert_eq!(archive::load(&copy).unwrap().state, current.state);
}

#[test]
fn archive_never_replaces_service_or_foreign_files() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("service");
    drop(Store::open(&path).unwrap());
    let empty = tmp.path().join("empty");
    fs::write(&empty, []).unwrap();
    for target in [path, empty] {
        let before = fs::read(&target).unwrap();
        assert!(archive::create(&target, "{}").is_err());
        assert!(archive::load(&target).is_err());
        assert_eq!(fs::read(&target).unwrap(), before);
    }
}

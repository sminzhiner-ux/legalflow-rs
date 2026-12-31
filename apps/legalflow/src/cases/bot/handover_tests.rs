use super::{Case, Policy, Request, Result, State, Store};
use crate::cases::{Page, service};
use legalflow_hearings::Source;
use serde_json::json;
use std::path::Path;

fn opened(db: &mut Store, proceeding: &str) -> Result<String> {
    let data = include_str!("../../../../../examples/case.json");
    let mut open: Request = serde_json::from_str(data)?;
    open.cards.as_mut().unwrap()[0]["proceeding_id"] = json!(proceeding);
    let view = open.process(db, &mut vec![], &mut vec![], |_| unreachable!())?;
    Ok(view["link"].as_str().unwrap().to_owned())
}

// Останавливаемся сразу после фиксации приёма, до выбора между общей
// новостью и уведомлением по заседанию. Оригиналы не нужны для этого шага.
fn intake(db: &mut Store, inbox: &Request, link: &str, uid: u32, title: &str) -> Result<usize> {
    let tx = db.case_session()?;
    let mut case = Case::read(&tx, link)?.unwrap();
    let profile = case.profile.clone();
    let mut page: Page = serde_json::from_value(json!({"complete":true,"events":[]}))?;
    page.inbox = true;
    let previous = case.mail.history();
    page.events = previous.iter().map(|s| s.event.clone()).collect();
    page.events.push(serde_json::from_value(json!({
        "id":format!("a{uid}"),"date":"2030-01-14","title":title
    }))?);
    case.apply_page(&tx, inbox, &profile, Source::Mail, &page)?;
    let pending = case.mail_updates.len();
    tx.record_mail(uid, None)?;
    case.save(tx)?;
    Ok(pending)
}

fn finish(db: &mut Store, inbox: &Request, link: &str) -> Result<Vec<String>> {
    let tx = db.case_session()?;
    let mut case = Case::read(&tx, link)?.unwrap();
    let mut view = case.finish_files(&tx, inbox)?;
    tx.finish()?;
    let mut received = Vec::new();
    inbox.dispatch(db, &mut view, &mut received)?;
    Ok(received.into_iter().map(|r| r.text).collect())
}

#[test]
fn first_binding_also_checks_the_start_of_the_grant_before_intake() -> Result<()> {
    for reserved in [false, true] {
        for future in ["chat", "case"] {
            let tmp = tempfile::tempdir()?;
            let path = tmp.path().join("rights");
            let mut db = Store::open(&tmp.path().join("db"))?;
            let link = opened(&mut db, "first")?;
            if reserved {
                super::reserve(&mut db, &path, true)?;
                assert!(State::load(&db.case_session()?)?.policy.is_none());
            }
            let source = include_str!("../../../../../examples/inbox.json");
            let mut inbox: Request = serde_json::from_str(source)?;
            inbox.chat.network = true;
            let since = inbox.as_of.timestamp() + 60;
            let policy = json!({
                "owner":17, "private_chat":17, "since":if future == "chat" { since } else { 100 },
                "cases":{(&link):{
                    "since":if future == "case" { since } else { 100 }, "subscribed":true
                }}
            });
            std::fs::write(&path, policy.to_string())?;
            super::reserve(&mut db, &path, true)?;
            let before = intake(&mut db, &inbox, &link, 44, "До подписки")?;
            assert_eq!(before, 0);
            inbox.as_of = "2030-01-15T10:02:00Z".parse()?;
            assert!(finish(&mut db, &inbox, &link)?.is_empty());
            let after = intake(&mut db, &inbox, &link, 45, "После подписки")?;
            assert_eq!(after, 1);
            let messages = finish(&mut db, &inbox, &link)?;
            assert_eq!(messages.len(), 1);
            assert!(messages[0].contains("После подписки"));
            assert!(finish(&mut db, &inbox, &link)?.is_empty());
            let tx = db.case_session()?;
            assert_eq!(tx.mail_receipts()?, vec![(44, None), (45, None)]);
            assert_eq!(Case::read(&tx, &link)?.unwrap().mail.len(), 2);
        }
    }
    Ok(())
}

#[test]
fn regrant_does_not_release_mail_waiting_for_its_attachment() -> Result<()> {
    for change in ["case", "subscription", "period", "binding", "unchanged"] {
        check_regrant(change)?;
    }
    Ok(())
}

fn pending(path: &Path) -> Result<bool> {
    let view = service::information(path)?;
    let automatic = &view["автоматическая_доставка"];
    Ok(automatic["есть_задания_на_текст"].as_bool().unwrap())
}

fn check_rollback(
    db: &mut Store,
    policy: &Policy,
    revoked: &Policy,
    link: &str,
    other: &str,
) -> Result<()> {
    // Ошибка в последней карточке должна откатить и предыдущие
    // изменения, включая снятие текста и обновление прав.
    let tx = db.case_session()?;
    tx.put("zzz", &tx.load(other)?.unwrap())?;
    let mut interrupted = State::load(&tx)?;
    let error = interrupted.synchronize(tx, revoked).unwrap_err();
    let expected = "Сверьте ключ сохранённого производства.";
    assert_eq!(error.to_string(), expected);
    let tx = db.case_session()?;
    assert!(State::load(&tx)?.policy.as_ref() == Some(policy));
    assert_eq!(Case::read(&tx, link)?.unwrap().mail_updates.len(), 1);
    assert!(tx.load("zzz")?.is_none());
    tx.finish()
}

fn check_bad_files(db: &mut Store, path: &Path, policy: &Policy, link: &str) -> Result<()> {
    let unchanged = |db: &mut Store| -> Result<()> {
        let tx = db.case_session()?;
        assert!(State::load(&tx)?.policy.as_ref() == Some(policy));
        assert_eq!(Case::read(&tx, link)?.unwrap().mail_updates.len(), 1);
        tx.finish()?;
        assert!(pending(path)?);
        Ok(())
    };
    let rights = path.with_extension("rights");
    super::reserve(db, &rights, true)?;
    unchanged(db)?;
    std::fs::write(&rights, b"{")?;
    super::reserve(db, &rights, true)?;
    unchanged(db)?;
    let mut foreign = policy.clone();
    foreign.owner = 18;
    foreign.private_chat = 18;
    foreign.cases.clear();
    let mut old = policy.clone();
    old.since = 99;
    let mut earlier = policy.clone();
    // Позже начала привязки (100), но раньше действующей подписки (150).
    earlier.cases.get_mut(link).unwrap().since = 120;
    for input in [json!({}), json!(foreign), json!(old), json!(earlier)] {
        std::fs::write(&rights, input.to_string())?;
        super::reserve(db, &rights, true)?;
        unchanged(db)?;
    }
    let mut current = State::load(&db.case_session()?)?;
    let backward = current.synchronize(db.case_session()?, &earlier);
    let error = backward.unwrap_err();
    assert_eq!(error.to_string(), "Сверьте привязку владельца.");
    unchanged(db)
}

fn check_once(db: &mut Store, inbox: &Request, link: &str, text: Option<&str>) -> Result<()> {
    let messages = finish(db, inbox, link)?;
    assert_eq!(messages.len(), usize::from(text.is_some()));
    if let Some(title) = text {
        assert!(messages[0].contains(title));
    }
    assert!(finish(db, inbox, link)?.is_empty());
    Ok(())
}

fn check_regrant(change: &str) -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("db");
    let mut db = Store::open(&path)?;
    let link = opened(&mut db, "first")?;
    let other = opened(&mut db, "second")?;
    let mut policy: Policy = serde_json::from_value(json!({
        "owner":17, "private_chat":17, "since":100,
        "cases":{
            (&link):{"since":150,"subscribed":true},
            (&other):{"since":100,"subscribed":true}
        }
    }))?;
    let mut state = State {
        mock: true,
        ..State::default()
    };
    state.synchronize(db.case_session()?, &policy)?;
    let source = include_str!("../../../../../examples/inbox.json");
    let mut inbox: Request = serde_json::from_str(source)?;
    inbox.chat.network = true;
    let first = intake(&mut db, &inbox, &link, 42, "Определение об ознакомлении")?;
    let second = intake(&mut db, &inbox, &other, 43, "Определение по второму спору")?;
    assert_eq!((first, second), (1, 1));
    assert!(pending(&path)?);

    let mut revoked = policy.clone();
    match change {
        "case" => {
            revoked.cases.remove(&link);
            check_rollback(&mut db, &policy, &revoked, &link, &other)?;
        }
        "subscription" => revoked.cases.get_mut(&link).unwrap().subscribed = false,
        "period" => revoked.cases.get_mut(&link).unwrap().since = 200,
        "binding" => revoked.private_chat = 0,
        "unchanged" => check_bad_files(&mut db, &path, &policy, &link)?,
        _ => unreachable!(),
    }
    state.synchronize(db.case_session()?, &revoked)?;
    let tx = db.case_session()?;
    let case = Case::read(&tx, &link)?.unwrap();
    assert_eq!(case.mail_updates.is_empty(), change != "unchanged");
    tx.finish()?;
    assert_eq!(pending(&path)?, change != "binding");
    drop(db);

    let mut db = Store::open(&path)?;
    let mut state = State::load(&db.case_session()?)?;
    if change == "binding" {
        policy.since = 200;
        for grant in policy.cases.values_mut() {
            grant.since = 200;
        }
    } else if change != "unchanged" {
        policy.cases.get_mut(&link).unwrap().since = 200;
    }
    state.synchronize(db.case_session()?, &policy)?;
    let tx = db.case_session()?;
    assert_eq!(tx.mail_receipts()?, vec![(42, None), (43, None)]);
    let case = Case::read(&tx, &link)?.unwrap();
    assert_eq!(case.mail.len(), 1);
    assert_eq!(case.mail.success(), Some(inbox.as_of));
    assert_eq!(case.mail_updates.is_empty(), change != "unchanged");
    tx.finish()?;
    let original = (change == "unchanged").then_some("об ознакомлении");
    let independent = (change != "binding").then_some("по второму спору");
    check_once(&mut db, &inbox, &link, original)?;
    check_once(&mut db, &inbox, &other, independent)?;
    assert!(!pending(&path)?);

    inbox.as_of = "2030-01-15T10:01:00Z".parse()?;
    let queued = intake(&mut db, &inbox, &link, 44, "Новое определение")?;
    assert_eq!(queued, 1);
    let title = "Новое определение";
    check_once(&mut db, &inbox, &link, Some(title))?;
    assert!(!pending(&path)?);
    Ok(())
}

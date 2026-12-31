use super::{Case, Policy, Request, Result, State, Store};
use crate::cases::Page;
use legalflow_hearings::Source;
use serde_json::json;

#[test]
fn regrant_does_not_release_mail_waiting_for_its_attachment() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("db");
    let mut db = Store::open(&path)?;
    let open: Request = serde_json::from_str(include_str!("../../../../../examples/case.json"))?;
    let view = open.process(&mut db, &mut vec![], &mut vec![], |_| unreachable!())?;
    let link = view["link"].as_str().unwrap();
    let mut policy: Policy = serde_json::from_value(json!({
        "owner":17, "private_chat":17, "since":100,
        "cases":{(link):{"since":100,"subscribed":true}}
    }))?;
    let mut state = State {
        mock: true,
        ..State::default()
    };
    state.synchronize(db.case_session()?, &policy)?;
    let source = include_str!("../../../../../examples/inbox.json");
    let mut inbox: Request = serde_json::from_str(source)?;
    inbox.chat.network = true;
    let page: Page = serde_json::from_value(json!({
        "complete":true,
        "events":[{"id":"a41","date":"2030-01-14","title":"Определение об ознакомлении"}]
    }))?;
    let tx = db.case_session()?;
    let mut case = Case::read(&tx, link)?.unwrap();
    let profile = case.profile.clone();
    case.apply_page(&tx, &inbox, &profile, Source::Mail, &page)?;
    assert_eq!(case.mail_updates.len(), 1);
    tx.record_mail(42, None)?;
    case.save(tx)?;
    let mut revoked = policy.clone();
    revoked.cases.clear();
    state.synchronize(db.case_session()?, &revoked)?;
    drop(db);

    let mut db = Store::open(&path)?;
    let mut state = State::load(&db.case_session()?)?;
    policy.cases.get_mut(link).unwrap().since = 200;
    state.synchronize(db.case_session()?, &policy)?;
    let tx = db.case_session()?;
    assert_eq!(tx.mail_receipts()?, vec![(42, None)]);
    let mut case = Case::read(&tx, link)?.unwrap();
    assert_eq!(case.mail.len(), 1);
    let mut view = case.finish_files(&tx, &inbox)?;
    tx.finish()?;
    let mut received = Vec::new();
    inbox.dispatch(&mut db, &mut view, &mut received)?;
    assert!(received.is_empty(), "Старое письмо отправлено после отзыва");
    Ok(())
}

use super::*;
use legalflow_matching::{Check, Entry};
use legalflow_storage::Store;
use serde_json::{Value, json};

fn scenario() -> Result<(Context, Check, Check)> {
    let mut input: Value =
        serde_json::from_str(include_str!("../../../../examples/telegram.json"))?;
    input.as_object_mut().unwrap().remove("reply");
    input["hearing"]["case_id"] = json!("romashka11");
    input["hearing"]["number"] = json!("Д-011/2030");
    let mut data: Value = serde_json::from_str(include_str!("../../../../examples/outage.json"))?;
    let mut kad = data["checks"][2].take();
    kad["reports"][0]["decision"]["local"] = json!("2030-01-28T10:00:00");
    kad["reports"][1]["decision"]["local"] = json!("2030-01-30T11:00:00");
    let data = include_str!("../../../../examples/cancel-move.json");
    let mut data: Value = serde_json::from_str(data)?;
    let mut report = data["reports"][0].take();
    report["source"] = json!("mail");
    report["received_at"] = json!("2030-01-15T06:01:00Z");
    let mail = json!({
        "source":"mail", "at":"2030-01-15T06:01:00Z", "reports":[report]
    });
    Ok((
        serde_json::from_value(input)?,
        serde_json::from_value(kad)?,
        serde_json::from_value(mail)?,
    ))
}

#[test]
fn cancellation_commits_before_telegram_returns() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("chat.sqlite");
    let mut db = Store::open(&path)?;
    let mut other = Store::open(&path)?;
    let (context, kad, mail) = scenario()?;
    let id = &context.hearing;
    db.check(id, &kad)?;
    let mut called = false;
    deliver(&mut db, &context, |part| {
        let Part::File(file) = part else {
            return Some(Outcome::Accepted);
        };
        called = true;
        assert!(file.contains("20300130T080000Z"));
        let (history, _) = other.check(id, &mail).expect("отмена до ответа Telegram");
        let progress = other.progress(id, Source::Mail).unwrap().unwrap();
        assert_eq!(progress.success, Some(mail.at));
        assert!(history.hearing().calendar(context.as_of).is_none());
        assert!(history.hearing().upcoming(context.as_of).is_none());
        Some(Outcome::Unknown)
    })?;
    assert!(called);
    Ok(())
}

fn deliver(
    store: &mut Store,
    context: &Context,
    mut send: impl FnMut(Part<'_>) -> Option<Outcome>,
) -> Result<()> {
    Sender {
        chat: &context.chat,
        now: context.as_of,
        send: &mut send,
    }
    .deliver(store, context, false)
}

#[test]
fn late_mail_before_claim_changes_both_notice_and_receipt() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("chat.sqlite");
    let mut db = Store::open(&path)?;
    let mut other = Store::open(&path)?;
    let data = include_str!("../../../../examples/telegram.json");
    let mut input: serde_json::Value = serde_json::from_str(data)?;
    input.as_object_mut().unwrap().remove("reply");
    let context: Context = serde_json::from_value(input)?;
    let id = &context.hearing;
    let check = |data: &str| -> Result<Check> {
        let mut data: serde_json::Value = serde_json::from_str(data)?;
        Ok(serde_json::from_value(data["checks"][0].take())?)
    };
    let initial = check(include_str!("../../../../examples/initial.json"))?;
    db.check(id, &initial)?;
    let data = include_str!("../../../../examples/cancel-move.json");
    let mut data: serde_json::Value = serde_json::from_str(data)?;
    let cancel: Entry = serde_json::from_value(data["reports"][0].take())?;
    db.record(id, 1, &cancel)?;
    let batch = db.delivery(id)?;
    let job = *batch.pending().last().unwrap();
    let title = details(
        batch.history().hearing(),
        batch.attempts(),
        job,
        context.as_of,
    )
    .unwrap();
    assert!(title.contains("25.01.2030"));
    drop(batch);
    let mail = check(include_str!("../../../../examples/recovered.json"))?;
    other.check(id, &mail)?;
    let mut received = String::new();
    deliver(&mut db, &context, |part| {
        if let Part::Text(text, _) = part {
            received = text.to_owned();
        }
        Some(Outcome::Accepted)
    })?;
    assert!(received.contains("28.01.2030"));
    drop(db);
    let mut reopened = Store::open(&path)?;
    let batch = reopened.delivery(id)?;
    let receipt = &batch.attempts()[0];
    assert_eq!(receipt.outcome, Outcome::Accepted);
    assert!(received.contains(&receipt.summary), "{}", receipt.summary);
    Ok(())
}

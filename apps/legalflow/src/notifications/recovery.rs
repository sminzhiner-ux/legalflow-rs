use super::*;
use legalflow_matching::Check;
use serde_json::{Value, json};

fn scenario() -> Result<(Context, Check, Check)> {
    let mut input: Value = serde_json::from_str(include_str!("../../../../examples/telegram.json"))?;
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
    deliver(&mut db, &context, |message| {
        called = true;
        assert!(message.ics.unwrap().contains("20300130T080000Z"));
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

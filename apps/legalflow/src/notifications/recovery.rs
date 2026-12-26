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
    let mut independent = id.clone();
    independent.proceeding_id = "other".into();
    db.check(&independent, &kad)?;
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
    drop(db);
    drop(other);
    let mut db = Store::open(&path)?;
    assert!(db.check(id, &mail)?.1.is_empty());
    let other = db.load(&independent)?;
    assert!(other.hearing().calendar(context.as_of).is_some());
    let last = db.delivery(id)?;
    assert_eq!(last.attempts()[0].file, Some(Outcome::Unknown));
    assert_eq!(last.pending().len(), 1);
    drop(db);

    // Два обработчика после перезапуска видят одно и то же задание.
    let start = std::sync::Arc::new(std::sync::Barrier::new(2));
    let mut workers = Vec::new();
    for _ in 0..2 {
        let path = path.clone();
        let start = start.clone();
        workers.push(std::thread::spawn(move || {
            let (mut input, _, _) = scenario().unwrap();
            input.as_of = "2030-01-15T06:02:00Z".parse().unwrap();
            let mut messages = Vec::new();
            start.wait();
            let mut db = Store::open(&path).unwrap();
            deliver(&mut db, &input, |part| {
                let Part::Text(text, false, _) = part else {
                    panic!("после отмены файл недоступен");
                };
                messages.push(text.to_owned());
                Some(Outcome::Accepted)
            })
            .unwrap();
            messages
        }));
    }
    let sent: Vec<_> = workers
        .into_iter()
        .flat_map(|t| t.join().unwrap())
        .collect();
    assert_eq!(sent.len(), 1);
    assert!(sent[0].contains("Отменено заседание 30.01.2030"));
    assert!(sent[0].contains("календар"));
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
        delayed: None,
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
        None,
    )
    .unwrap();
    assert!(title.contains("25.01.2030"));
    drop(batch);
    let mail = check(include_str!("../../../../examples/recovered.json"))?;
    other.check(id, &mail)?;
    let mut received = String::new();
    deliver(&mut db, &context, |part| {
        if let Part::Text(text, _, _) = part {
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

#[test]
fn late_reply_only_completes_its_own_attempt() -> Result<()> {
    for outcome in [Outcome::Accepted, Outcome::Rejected] {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("chat.sqlite");
        let (mut input, kad, mail) = scenario()?;
        let mut db = Store::open(&path)?;
        let mut other = Store::open(&path)?;
        db.check(&input.hearing, &kad)?;
        input.as_of = mail.at;
        deliver(&mut db, &input, |part| {
            if let Part::File(_) = part {
                other.check(&input.hearing, &mail).unwrap();
                deliver(&mut other, &input, |part| {
                    assert!(matches!(part, Part::Text(_, false, _)));
                    Some(Outcome::Accepted)
                })
                .unwrap();
                return Some(outcome);
            }
            Some(Outcome::Accepted)
        })?;
        let batch = db.delivery(&input.hearing)?;
        assert!(batch.pending().is_empty());
        assert_eq!(batch.attempts().len(), 2);
        assert_eq!(batch.attempts()[0].file, Some(outcome));
        assert_eq!(batch.attempts()[1].outcome, Outcome::Accepted);
        assert_eq!(batch.history().hearing().status(), Status::Cancelled);
        deliver(&mut db, &input, |_| panic!("повтор отмены"))?;
    }
    Ok(())
}

#[test]
fn late_text_reply_cannot_requeue_the_move_or_send_its_file() -> Result<()> {
    for outcome in [Outcome::Rejected, Outcome::Accepted] {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("chat.sqlite");
        let (mut input, kad, mail) = scenario()?;
        let mut db = Store::open(&path)?;
        let mut other = Store::open(&path)?;
        db.check(&input.hearing, &kad)?;
        deliver(&mut db, &input, |part| {
            assert!(matches!(part, Part::Text(_, true, _)));
            other.check(&input.hearing, &mail).unwrap();
            Some(outcome)
        })?;
        let saved = db.delivery(&input.hearing)?;
        assert_eq!(saved.pending().len(), 1);
        assert_eq!(saved.attempts()[0].outcome, outcome);
        assert!(saved.attempts()[0].calendar_label.is_none());
        input.as_of = mail.at;
        deliver(&mut db, &input, |part| {
            let Part::Text(text, false, _) = part else {
                panic!("отмена не допускает файла");
            };
            assert!(text.contains("Отменено заседание"));
            Some(Outcome::Accepted)
        })?;
        assert!(db.delivery(&input.hearing)?.pending().is_empty());
    }
    Ok(())
}

#[test]
fn revocation_blocks_text_and_is_rechecked_between_parts() -> Result<()> {
    for field in [
        "recipient",
        "confirmed_private_chat",
        "access",
        "subscribed",
        "channel_allowed",
        "unavailable",
    ] {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("chat.sqlite");
        let (input, kad, _) = scenario()?;
        let mut db = Store::open(&path)?;
        let mut other = Store::open(&path)?;
        db.check(&input.hearing, &kad)?;
        let allowed = serde_json::to_string(&input.chat)?;
        let mut policy = json!(input.chat);
        policy[field] = if field == "recipient" {
            json!("another")
        } else {
            json!(false)
        };
        let denied = if field == "unavailable" {
            "недоступно".to_owned()
        } else {
            policy.to_string()
        };
        let mut change = |policy: &str| -> Result<()> {
            let tx = other.case_session()?;
            tx.set_demo_access(policy)?;
            tx.finish()
        };
        change(&denied)?;
        deliver(&mut db, &input, |_| panic!("права отозваны"))?;
        assert!(db.delivery(&input.hearing)?.attempts().is_empty());
        change(&allowed)?;
        deliver(&mut db, &input, |part| {
            assert!(matches!(part, Part::Text(_, true, _)));
            change(&denied).unwrap();
            Some(Outcome::Accepted)
        })?;
        let batch = db.delivery(&input.hearing)?;
        assert_eq!(batch.attempts()[0].outcome, Outcome::Accepted);
        assert_eq!(batch.attempts()[0].file, None);
        drop(db);
        change(&allowed)?;
        let mut db = Store::open(&path)?;
        deliver(&mut db, &input, |part| {
            assert!(matches!(part, Part::File(_)));
            Some(Outcome::Accepted)
        })?;
        let batch = db.delivery(&input.hearing)?;
        assert_eq!(batch.attempts()[0].file, Some(Outcome::Accepted));
    }
    Ok(())
}

use super::*;
use crate::notifications::{Part, Sender};
use crate::telegram::Reply;
use legalflow_storage::Outcome;

fn sample() -> Result<Request> {
    let data = include_str!("../../../../examples/case.json");
    Ok(serde_json::from_str(data)?)
}

fn moved() -> Result<Request> {
    let mut req = sample()?;
    let page = &mut req.cards.as_mut().unwrap()[0]["kad"]["events"];
    let mut event = page[39].clone();
    event["id"] = json!("a41");
    event["date"] = json!("2030-01-14");
    event["hearing"]["order"] = json!(3);
    event["hearing"]["decision"]["local"] = json!("2030-01-30T11:00:00");
    page.as_array_mut().unwrap().push(event);
    Ok(req)
}

fn cancellation(link: &str) -> Result<Request> {
    let mut req = sample()?;
    req.query = link.into();
    req.action = Action::Mail;
    req.as_of = "2030-01-15T06:02:00Z".parse()?;
    let page = &mut req.cards.as_mut().unwrap()[0]["mail"]["events"];
    page.as_array_mut().unwrap().push(json!({
        "id":"a42", "date":"2030-01-15", "title":"Определение об отмене",
        "hearing":{"id":"session", "order":4, "decision":{"kind":"cancelled"}}
    }));
    Ok(req)
}

fn prepare(req: &Request, db: &mut Store) -> Result<Value> {
    req.accept_source(db, &mut vec![], |_| unreachable!())
}

#[test]
fn cancellation_during_first_summary_or_update_survives_restart() -> Result<()> {
    for first in [true, false] {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("case.sqlite");
        let mut db = Store::open(&path)?;
        let mut other = Store::open(&path)?;
        let mut req = moved()?;
        if !first {
            let mut receipts = Vec::new();
            let open = sample()?;
            let initial = open.process(&mut db, &mut vec![], &mut receipts, |_| unreachable!())?;
            assert!(receipts[0].files[0].contains("20300128T080000Z"));
            req.query = initial["link"].as_str().unwrap().to_owned();
            req.action = Action::Poll;
            req.as_of = "2030-01-15T06:01:00Z".parse()?;
        }
        let snapshot = prepare(&req, &mut db)?;
        let link = snapshot["link"].as_str().unwrap();
        let count = snapshot["delivery"].as_array().unwrap().len();
        assert_eq!(count, usize::from(!first));
        let cancel = cancellation(link)?;
        let tx = db.case_session()?;
        let case = Case::read(&tx, link)?.unwrap();
        let id = case.profile.identity("session");
        let jobs = tx.notices(link)?;
        tx.finish()?;
        let mut captured = false;
        let mut sender = Sender {
            chat: &req.chat,
            now: req.as_of,
            delayed: None,
            send: &mut |part| match part {
                Part::Text(text, true, _) => {
                    assert!(text.contains("30.01.2030"));
                    assert_eq!(text.contains("Первая сводка"), first);
                    Some(Outcome::Accepted)
                }
                Part::File(file) => {
                    assert!(file.contains("20300130T080000Z"));
                    let saved = prepare(&cancel, &mut other).unwrap();
                    assert_eq!(saved["plan"], json!([]));
                    assert_eq!(saved["mail_success"], "2030-01-15T06:02:00Z");
                    let h = other.load(&id).unwrap();
                    assert!(h.hearing().calendar(cancel.as_of).is_none());
                    captured = true;
                    None
                }
                _ => panic!("ожидалось приглашение"),
            },
        };
        if first {
            req.notice(&mut db, &mut sender, link, jobs[0].id)?;
        } else {
            let context = case.context(id.clone(), req.as_of, &req.chat);
            sender.deliver(&mut db, &context, false)?;
        }
        assert!(captured);
        drop(other);
        drop(db);

        let mut db = Store::open(&path)?;
        let mut received = Vec::new();
        let view = cancel.process(&mut db, &mut vec![], &mut received, |_| unreachable!())?;
        assert_eq!(received.len(), 1);
        assert!(received[0].files.is_empty());
        assert!(received[0].text.contains("Отменено заседание 30.01.2030"));
        assert_eq!(received[0].text.contains("28.01.2030"), !first);
        let move_index = usize::from(!first);
        let attempt = &view["attempts"][move_index];
        assert_eq!(attempt["text"], "Принято");
        assert_eq!(attempt["file"], "Результат неизвестен");
        assert!(attempt["check"].as_str().unwrap().contains("Сверьте файл"));
        assert_eq!(view["confirmed"][move_index]["attachments"], 0);
        cancel.process(&mut db, &mut vec![], &mut received, |_| unreachable!())?;
        assert_eq!(received.len(), 1);
    }
    Ok(())
}

#[test]
fn late_summary_refusal_does_not_repeat_a_separate_cancellation() -> Result<()> {
    for reply in [Reply::Accepted, Reply::Lost] {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("case.sqlite");
        let mut db = Store::open(&path)?;
        let mut other = Store::open(&path)?;
        let req = moved()?;
        let snapshot = prepare(&req, &mut db)?;
        let link = snapshot["link"].as_str().unwrap();
        let job = db.case_session()?.notices(link)?[0].id;
        let mut cancel = cancellation(link)?;
        cancel.reply = reply;
        let mut received = Vec::new();
        let mut sender = Sender {
            chat: &req.chat,
            now: req.as_of,
            delayed: None,
            send: &mut |part| {
                assert!(matches!(part, Part::Text(_, true, _)));
                cancel
                    .process(&mut other, &mut vec![], &mut received, |_| unreachable!())
                    .unwrap();
                Some(Outcome::Rejected)
            },
        };
        req.notice(&mut db, &mut sender, link, job)?;
        assert_eq!(received.len(), 1);
        assert!(received[0].text.contains("Отменено заседание 30.01.2030"));
        cancel.reply = Reply::Accepted;
        cancel.process(&mut db, &mut vec![], &mut received, |_| unreachable!())?;
        assert_eq!(received.len(), 2);
        assert!(received[1].text.contains("Первая сводка"));
        assert!(!received[1].text.contains("30.01.2030"));
        assert!(!received[1].text.contains("отмен"));
        assert!(received.iter().all(|r| r.files.is_empty()));
    }
    Ok(())
}

#[test]
fn missing_grant_during_intake_preserves_the_cancellation_until_recovery() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut db = Store::open(&tmp.path().join("case.sqlite"))?;
    let mut received = Vec::new();
    let first = moved()?.process(&mut db, &mut vec![], &mut received, |_| unreachable!())?;
    let req = cancellation(first["link"].as_str().unwrap())?;
    assert!(req.can_view(&mut db));
    let tx = db.case_session()?;
    tx.set_demo_access("недоступно")?;
    tx.finish()?;
    let mut view = prepare(&req, &mut db)?;
    assert_eq!(view["plan"], json!([]));
    assert_eq!(view["mail_success"], "2030-01-15T06:02:00Z");
    req.dispatch(&mut db, &mut view, &mut received)?;
    assert_eq!(received.len(), 1);
    let tx = db.case_session()?;
    tx.set_demo_access(&serde_json::to_string(&req.chat)?)?;
    tx.finish()?;
    req.process(&mut db, &mut vec![], &mut received, |_| unreachable!())?;
    assert_eq!(received.len(), 2);
    assert!(received[1].text.contains("Отменено заседание 30.01.2030"));
    assert!(received[1].files.is_empty());
    Ok(())
}

#[test]
fn interruption_between_summary_files_only_leaves_the_second_one_to_send() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("case.sqlite");
    let mut db = Store::open(&path)?;
    let mut req = sample()?;
    let page = &mut req.cards.as_mut().unwrap()[0]["kad"]["events"];
    let mut event = page[39].clone();
    event["id"] = json!("independent");
    event["hearing"]["id"] = json!("second");
    event["hearing"]["decision"]["local"] = json!("2030-01-31T13:00:00");
    page.as_array_mut().unwrap().push(event);
    req.reply = Reply::Interrupted;
    let mut received = Vec::new();
    let initial = req.process(&mut db, &mut vec![], &mut received, |_| unreachable!())?;
    assert_eq!(initial["confirmed"][0]["attachments"], 0);
    assert_eq!(received.len(), 1);
    assert_eq!(received[0].files.len(), 1);
    let first = received[0].files[0].clone();
    drop(db);
    let info = service::information(&path)?;
    assert_eq!(info["неизвестная_доставка"], true);
    assert_eq!(info["автоматическая_доставка"]["файлы_заседаний"], 1);
    let mut db = Store::open(&path)?;
    req.reply = Reply::Accepted;
    let after = req.process(&mut db, &mut vec![], &mut received, |_| unreachable!())?;
    assert_eq!(after["confirmed"][0]["attachments"], 1);
    assert_eq!(received.len(), 2);
    assert_eq!(received[1].text, "");
    assert_eq!(received[1].files.len(), 1);
    assert_ne!(first, received[1].files[0]);
    let info = service::information(&path)?;
    assert_eq!(info["неизвестная_доставка"], true);
    assert_eq!(info["автоматическая_доставка"]["файлы_заседаний"], 0);
    req.process(&mut db, &mut vec![], &mut received, |_| unreachable!())?;
    assert_eq!(received.len(), 2);
    Ok(())
}

#[test]
fn rejected_alert_does_not_report_a_pause_after_recovery() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("case.sqlite");
    let mut db = Store::open(&path)?;
    let queued = || -> Result<Value> {
        Ok(service::information(&path)?["автоматическая_доставка"]["есть_задания_на_текст"].take())
    };
    let mut req = sample()?;
    let start = "2030-01-15T05:30:00Z";
    let tx = db.case_session()?;
    tx.pause(start, "Перерыв КАД")?;
    tx.defer_alert()?;
    tx.finish()?;
    assert_eq!(queued()?, true);
    req.reply = Reply::Rejected;
    assert!(req.alerts(&mut db)?.is_empty());
    assert_eq!(queued()?, true);
    let tx = db.case_session()?;
    tx.resume(start, "2030-01-15T06:00:00Z")?;
    tx.finish()?;
    req.reply = Reply::Accepted;
    assert!(req.alerts(&mut db)?.is_empty());
    assert_eq!(queued()?, false);
    let history = delivery::service_history(&mut db)?;
    assert_eq!(history[0]["result"], "Временный отказ");
    assert_eq!(history.as_array().unwrap().len(), 1);
    Ok(())
}

#[test]
fn rejected_file_disappears_after_cancellation_or_withdrawal() -> Result<()> {
    for cancel in [true, false] {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("case.sqlite");
        let mut db = Store::open(&path)?;
        let mut req = moved()?;
        req.reply = Reply::FileRejected;
        let mut received = Vec::new();
        let card = req.process(&mut db, &mut vec![], &mut received, |_| unreachable!())?;
        let link = card["link"].as_str().unwrap();
        drop(db);
        let info = service::information(&path)?;
        assert_eq!(info["неизвестная_доставка"], false);
        assert_eq!(info["автоматическая_доставка"]["файлы_заседаний"], 1);
        let mut db = Store::open(&path)?;
        if cancel {
            prepare(&cancellation(link)?, &mut db)?;
        } else {
            let tx = db.case_session()?;
            tx.skip_files(link)?;
            tx.finish()?;
        }
        let queue = &service::information(&path)?["автоматическая_доставка"];
        assert_eq!(queue["есть_задания_на_текст"], cancel);
        assert_eq!(queue["файлы_заседаний"], 0);
    }
    Ok(())
}

#[test]
fn trusted_unsubscribe_preserves_the_plan_without_catch_up() -> Result<()> {
    for (access, subscribed) in [(true, false), (false, true), (false, false)] {
        check_resubscription(access, subscribed)?;
    }
    Ok(())
}

fn check_resubscription(access: bool, subscribed: bool) -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut db = Store::open(&tmp.path().join("case.sqlite"))?;
    let mut received = Vec::new();
    let first = sample()?.process(&mut db, &mut vec![], &mut received, |_| unreachable!())?;
    let mut req = moved()?;
    req.action = Action::Poll;
    req.query = first["link"].as_str().unwrap().to_owned();
    req.as_of = "2030-01-15T06:01:00Z".parse()?;
    let mut muted = json!(req.chat);
    muted["subscribed"] = json!(subscribed);
    muted["access"] = json!(access);
    let tx = db.case_session()?;
    tx.set_demo_access(&muted.to_string())?;
    tx.finish()?;
    let view = req.process(&mut db, &mut vec![], &mut received, |_| unreachable!())?;
    if access {
        assert_eq!(view["plan"][0]["start"], "2030-01-30T08:00:00Z");
    } else {
        assert!(view["plan"].is_null());
    }
    let tx = db.case_session()?;
    tx.set_demo_access(&serde_json::to_string(&req.chat)?)?;
    tx.finish()?;
    let after = req.process(&mut db, &mut vec![], &mut received, |_| unreachable!())?;
    assert_eq!(after["plan"][0]["start"], "2030-01-30T08:00:00Z");
    assert_eq!(received.len(), 1);
    Ok(())
}

#[test]
fn rejected_summary_rebuilds_the_cancelled_date_without_issuing_a_file() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut db = Store::open(&tmp.path().join("case.sqlite"))?;
    let mut req = moved()?;
    req.reply = Reply::Rejected;
    let mut received = Vec::new();
    let first = req.process(&mut db, &mut vec![], &mut received, |_| unreachable!())?;
    assert!(received.is_empty());
    assert_eq!(first["confirmed"], json!([]));
    let mut cancel = cancellation(first["link"].as_str().unwrap())?;
    cancel.reply = Reply::Rejected;
    cancel.process(&mut db, &mut vec![], &mut received, |_| unreachable!())?;
    assert!(received.is_empty());
    cancel.reply = Reply::Accepted;
    cancel.process(&mut db, &mut vec![], &mut received, |_| unreachable!())?;
    cancel.process(&mut db, &mut vec![], &mut received, |_| unreachable!())?;
    assert_eq!(received.len(), 1);
    assert!(received[0].text.contains("Первая сводка"));
    assert!(received[0].text.contains("Почта"));
    assert!(received[0].text.contains("Отменено заседание 30.01.2030"));
    assert!(received[0].files.is_empty());
    Ok(())
}

#[test]
fn trusted_permissions_are_required_for_summary_update_and_service_alert() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("case.sqlite");
    let mut db = Store::open(&path)?;
    let mut other = Store::open(&path)?;
    let req = sample()?;
    let allowed = serde_json::to_string(&req.chat)?;
    let mut view = prepare(&req, &mut db)?;
    let link = view["link"].as_str().unwrap().to_owned();
    let mut received = Vec::new();
    for step in 0..2 {
        for field in [
            "recipient",
            "confirmed_private_chat",
            "access",
            "subscribed",
            "channel_allowed",
            "unavailable",
        ] {
            let mut changed = json!(req.chat);
            changed[field] = if field == "recipient" {
                json!("other")
            } else {
                json!(false)
            };
            let policy = if field == "unavailable" {
                "secret-reply-marker".to_owned()
            } else {
                changed.to_string()
            };
            let tx = other.case_session()?;
            tx.set_demo_access(&policy)?;
            if step == 0 && field == "recipient" {
                tx.pause("2030-01-15T06:00:00Z", "Пауза")?;
                tx.defer_alert()?;
            }
            tx.finish()?;
            let mut copy = view.clone();
            let mut send = req.clone();
            send.as_of = "2030-01-15T06:03:00Z".parse()?;
            send.dispatch(&mut db, &mut copy, &mut received)?;
            assert!(received.is_empty());
            assert!(!copy.to_string().contains("secret-reply-marker"));
            if field != "subscribed" {
                assert!(send.alerts(&mut db)?.is_empty());
                assert!(!send.can_view(&mut db));
            }
        }
        let tx = other.case_session()?;
        tx.set_demo_access(&allowed)?;
        tx.finish()?;
        if step == 0 {
            assert_eq!(req.alerts(&mut db)?.len(), 1);
            req.dispatch(&mut db, &mut view, &mut received)?;
            assert_eq!(received.len(), 1);
            received.clear();
            view = prepare(&cancellation(&link)?, &mut db)?;
        }
    }
    Ok(())
}

#[test]
fn stopping_between_cards_only_commits_finished_checks() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("cases.db");
    let mut db = Store::open(&path)?;
    let mut req = sample()?;
    let mut links = Vec::new();
    for key in ["first", "second"] {
        req.cards.as_mut().unwrap()[0]["proceeding_id"] = json!(key);
        links.push(prepare(&req, &mut db)?["link"].clone());
    }
    req.action = Action::Schedule;
    req.as_of = "2030-01-15T09:00:00Z".parse()?;
    let mut cards = req.cards.take().unwrap();
    cards.push(sample()?.cards.unwrap().remove(0));
    req.cards = Some(cards);
    let mut calls = Vec::new();
    let mut stop = false;
    req.sweep(&path, &mut db, &mut calls, &mut vec![], || {
        std::mem::replace(&mut stop, true)
    })?;
    assert_eq!(json!(calls), json!([links[0]]));
    drop(db);

    let mut db = Store::open(&path)?;
    let status = req.status(&mut db, true)?;
    assert!(status["cases"][0]["gap"].is_null());
    assert_eq!(status["cases"][1]["gap"]["from"], "2030-01-15T06:00:00Z");
    req.as_of = "2030-01-15T09:05:00Z".parse()?;
    let resumed = req.schedule(&path, &mut db, None)?;
    assert_eq!(resumed["calls"], json!([links[1]]));
    Ok(())
}

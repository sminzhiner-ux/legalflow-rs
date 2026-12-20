use super::{Action, Case, Mailbox, Request, Result, Store, Value};
use serde_json::json;
use std::fs;
use std::path::Path;

#[test]
fn polling_after_mail_commit_cannot_deliver_the_intermediate_time() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().canonicalize()?;
    let path = root.join("db");
    let folder = root.join("archive");
    let mail = root.join("mail");
    fs::create_dir(&folder)?;
    fs::create_dir(&mail)?;
    let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    for entry in fs::read_dir(examples.join("mail"))? {
        let entry = entry?;
        let text = fs::read_to_string(entry.path())?;
        fs::write(
            mail.join(entry.file_name()),
            text.replace("30.01.2030 11:00", "30.01.2030 10:00"),
        )?;
    }
    fs::copy(examples.join("pdf-study/romashka.pdf"), mail.join("2.pdf"))?;
    let mut store = Store::open(&path)?;
    let mut open: Request = serde_json::from_slice(&fs::read(examples.join("case.json"))?)?;
    open.folder = Some(folder);
    let mut view = open.process(&mut store, &mut vec![], &mut vec![], |_| unreachable!())?;
    open.start_downloads(&path, &mut store, &mut view);
    let mut req: Request = serde_json::from_slice(&fs::read(examples.join("inbox.json"))?)?;
    let mut received = Vec::new();
    req.intake(
        &mut store,
        &mut Mailbox::examine(&mail, req.as_of)?,
        &mut received,
        &mut vec![],
        &mut vec![],
    )?;
    assert!(received.is_empty());
    drop(store);

    let mut other = Store::open(&path)?;
    open.action = Action::Poll;
    open.query = view["link"].as_str().unwrap().to_owned();
    open.as_of = "2030-01-15T10:01:00Z".parse()?;
    let interim = open.process(&mut other, &mut vec![], &mut received, |_| unreachable!())?;
    assert_eq!(interim["plan"], json!([]));
    assert_eq!(interim["hearing_review"][0]["calendar"], false);
    assert!(received.is_empty());
    let tx = other.case_session()?;
    let case = Case::read(&tx, &open.query)?.unwrap();
    let id = case.profile.identity("session");
    let jobs = tx.pending(&id)?;
    assert!(!jobs.is_empty());
    tx.finish()?;
    let query = root.join("request.json");
    let mut calendar = json!({"as_of":open.as_of, "hearing":id, "reports":[]});
    fs::write(&query, calendar.to_string())?;
    let error = crate::replay::run(query.as_os_str(), true, Some(&path)).unwrap_err();
    assert!(error.contains("Вложение ещё обрабатывается"));
    let replay = crate::replay::run(query.as_os_str(), false, Some(&path))?;
    let plan = replay.lines().last().unwrap();
    assert!(plan.contains("Вложение ещё обрабатывается"));
    assert!(!plan.contains("10:00"));
    let mut send = json!(open.chat);
    send["hearing"] = json!(id);
    send["as_of"] = json!(open.as_of);
    send["parties"] = json!(case.parties());
    send["title"] = json!(case.profile.title);
    send["reply"] = json!("accepted");
    fs::write(&query, send.to_string())?;
    let status: Value = serde_json::from_str(&crate::telegram::run(query.as_os_str(), &path)?)?;
    assert_eq!(status["received"], json!([]));
    assert_eq!(other.case_session()?.pending(&id)?, jobs);
    open.action = Action::Documents;
    open.download(&path, &mut other, &mut vec![], &mut received, None)?;
    assert!(received.is_empty());
    drop(other);

    let lock = fs::File::open(root.join("db.pdf-lock"))?;
    lock.lock()?;
    let busy: Request = serde_json::from_slice(&fs::read(examples.join("inbox.json"))?)?;
    let delayed: Value = serde_json::from_str(&busy.inbox(&path, &mail)?)?;
    assert_eq!(delayed["received"], json!([]));
    drop(lock);

    req.action = Action::MailFiles;
    req.as_of = "2030-01-15T10:02:00Z".parse()?;
    let result: Value = serde_json::from_str(&req.inbox(&path, &mail)?)?;
    assert_eq!(result["received"].as_array().unwrap().len(), 1);
    let file = result["received"][0]["files"][0].as_str().unwrap();
    assert!(file.contains("DTSTART:20300130T080000Z"));
    calendar["as_of"] = json!("2030-01-15T10:03:00Z");
    fs::write(&query, calendar.to_string())?;
    let latest = crate::replay::run(query.as_os_str(), true, Some(&path))?;
    assert!(latest.contains("DTSTART:20300130T080000Z"));
    let replay = crate::replay::run(query.as_os_str(), false, Some(&path))?;
    assert!(replay.lines().last().unwrap().contains("11:00"));
    Ok(())
}

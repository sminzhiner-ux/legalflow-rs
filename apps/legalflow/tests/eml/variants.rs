use super::{first, fs, inbox, json, only, run, sample, setup};
use std::path::Path;

pub(super) fn edit(root: &Path, uid: u32, change: impl FnOnce(String) -> String) {
    let path = root.join(format!("mail/{uid}.eml"));
    let old = fs::read_to_string(&path).unwrap();
    let new = change(old.clone());
    assert_ne!(old, new);
    fs::write(path, new).unwrap();
}

#[test]
fn link_only_koi8_html_act_without_a_hearing_in_mail_only_mode() {
    let tmp = setup();
    let root = tmp.path();
    only(root, 14);
    let path = root.join("mail/second/903");
    fs::create_dir_all(&path).unwrap();
    fs::write(path.join("act.pdf"), sample::pdf("ruling")).unwrap();
    let report = run(root, &inbox());
    assert_eq!(report["review"], json!([]));
    assert_eq!(report["mail_results"][0]["status"], "Полностью");
    assert_eq!(report["calls"], json!(["Почта", "PDF"]));
    let case = &report["cases"][0];
    assert_eq!(case["mail_count"], 1);
    assert_eq!(case["kad_count"], 0);
    assert_eq!(case["filings"], json!([]));
    assert_eq!(case["documents"][0]["event"], "903");
    assert_eq!(case["documents"][0]["service"], "Мой арбитр");
    assert!(case["documents"][0]["path"].is_string());
    assert_eq!(report["received"].as_array().unwrap().len(), 1);
    assert_eq!(report["received"][0]["files"], json!([]));
}

#[test]
fn bad_date_and_wrong_card_leave_the_other_rows_intact() {
    let tmp = setup();
    let root = tmp.path();
    run(root, &first());
    only(root, 15);
    let report = run(root, &inbox());
    assert_eq!(report["mail_results"][0]["status"], "Частично");
    assert_eq!(report["calls"], json!(["Почта", "PDF", "PDF"]));
    assert_eq!(report["review"].as_array().unwrap().len(), 2);
    let warnings = report["review"].to_string();
    assert!(warnings.contains("дату судебного акта"));
    assert!(warnings.contains("принадлежность ссылки"));
    for (case, event) in report["cases"]
        .as_array()
        .unwrap()
        .iter()
        .zip(["711", "904"])
    {
        assert_eq!(case["mail_count"], 1);
        assert_eq!(case["documents"].as_array().unwrap().len(), 1);
        assert_eq!(case["documents"][0]["event"], event);
    }
    assert_eq!(report["received"].as_array().unwrap().len(), 2);
    fs::write(root.join("mail/inbox.json"), "[]").unwrap();
    let repeat = run(root, &inbox());
    assert_eq!(repeat["review"], report["review"]);
    assert_eq!(repeat["received"], json!([]));
}

#[test]
fn merged_rows_cannot_borrow_a_neighbours_date_or_link() {
    let tmp = setup();
    let root = tmp.path();
    run(root, &first());
    only(root, 16);
    let report = run(root, &inbox());
    assert_eq!(report["mail_results"][0]["status"], "На сверке");
    assert!(report["review"].to_string().contains("границы"));
    assert_eq!(report["received"], json!([]));
    assert_eq!(report["calls"], json!(["Почта"]));
    assert_eq!(report["cases"][0]["documents"], json!([]));
}

#[test]
fn filing_alone_does_not_decide_a_motion_or_move_the_hearing() {
    let tmp = setup();
    let root = tmp.path();
    let before = run(root, &first());
    only(root, 12);
    let report = run(root, &inbox());
    let case = &report["cases"][0];
    assert_eq!(report["review"], json!([]));
    assert_eq!(report["calls"], json!(["Почта"]));
    assert_eq!(report["received"], json!([]));
    assert_eq!(case["confirmed"], before["confirmed"]);
    assert_eq!(case["mail_count"], 0);
    assert_eq!(case["documents"], json!([]));
    let filing = &case["filings"][0];
    assert_eq!(filing["service"], "Мой арбитр");
    assert_eq!(filing["submission"], "2030-118");
    assert_eq!(filing["document"], "Ходатайство об ознакомлении");
    assert_eq!(filing["applicant"], "ООО «Ромашка»");
    assert_eq!(filing["date"], "2030-01-15");
    assert_eq!(filing["status"], "Документы приняты");
    assert!(filing.get("decision").is_none());
}

#[test]
fn a_second_matching_proceeding_keeps_only_that_case_on_review() {
    let tmp = setup();
    let root = tmp.path();
    run(root, &first());
    let mut other = first();
    other["cards"][0]["proceeding_id"] = json!("other");
    run(root, &other);
    let report = run(root, &inbox());
    let cases = report["cases"].as_array().unwrap();
    assert_eq!(cases.len(), 3);
    assert_eq!(cases[0]["mail_count"], 0);
    assert_eq!(cases[1]["mail_count"], 0);
    assert_eq!(cases[2]["mail_count"], 1);
    assert_eq!(report["calls"], json!(["Почта"]));
    assert_eq!(report["review"].as_array().unwrap().len(), 3);
    for warning in report["review"].as_array().unwrap() {
        assert_eq!(warning["choices"].as_array().unwrap().len(), 2);
    }
}

#[test]
fn two_hearings_at_the_same_old_time_do_not_select_one_by_position() {
    let tmp = setup();
    let root = tmp.path();
    let mut input = first();
    let events = input["cards"][0]["kad"]["events"].as_array_mut().unwrap();
    let mut other = events.last().unwrap().clone();
    other["id"] = json!("b40");
    other["hearing"]["id"] = json!("other_session");
    events.push(other);
    run(root, &input);
    only(root, 17);
    let report = run(root, &inbox());
    assert!(report["review"].to_string().contains("прежнюю дату"));
    assert_eq!(report["calls"], json!(["Почта"]));
    assert_eq!(report["received"], json!([]));
    assert_eq!(report["cases"][0]["mail_count"], 0);
}

#[test]
fn crlf_and_reversed_alternatives_keep_the_same_three_acts() {
    let tmp = setup();
    let root = tmp.path();
    run(root, &first());
    only(root, 11);
    edit(root, 11, |s| {
        let mut parts: Vec<_> = s.split("--sample-alt").collect();
        parts.swap(1, 2);
        parts.join("--sample-alt").replace('\n', "\r\n")
    });
    let report = run(root, &inbox());
    assert_eq!(report["review"], json!([]));
    assert_eq!(report["received"].as_array().unwrap().len(), 3);
    super::check_documents(root, &report["cases"][0], &report["cases"][1]);
}

#[test]
fn authentication_is_external_and_rejection_precedes_body_and_attachments() {
    for scenario in ["dkim", "from", "duplicate", "subject"] {
        let tmp = setup();
        let root = tmp.path();
        run(root, &first());
        only(root, 11);
        edit(root, 11, |raw| match scenario {
            "from" => raw.replace("guard@arbitr.ru", "buyer@example.org"),
            "duplicate" => format!("From: guard@arbitr.ru\n{raw}"),
            "subject" => raw.replace("Subject:", "Subject: Д-011/2030\nX-Subject:"),
            _ => {
                let path = root.join("mail/inbox.json");
                let index = fs::read_to_string(&path).unwrap();
                fs::write(path, index.replace("\"arbitr.ru\"", "\"example.org\"")).unwrap();
                format!("Authentication-Results: demo; dkim=pass header.d=arbitr.ru\n{raw}")
            }
        });
        let report = run(root, &inbox());
        let log = report["mail_log"].to_string();
        assert_eq!(log.contains("HEADERS 11"), scenario != "dkim");
        assert!(!log.contains("BODY") && !log.contains("ATTACHMENT"));
        assert_eq!(report["review"].as_array().unwrap().len(), 1);
        assert_eq!(report["calls"], json!(["Почта"]));
        assert_eq!(report["received"], json!([]));
    }
}

#[test]
fn unsafe_url_or_different_html_version_does_not_change_other_acts() {
    for scenario in ["host", "query", "foreign", "separator", "html"] {
        let tmp = setup();
        let root = tmp.path();
        run(root, &first());
        only(root, 11);
        edit(root, 11, |raw| match scenario {
            "host" => raw.replace("kad.arbitr.ru", "kad.arbitr.ru.untrusted.invalid"),
            "query" => raw.replace("move.pdf", "move.pdf?private-example"),
            "foreign" => raw.replace("romashka11/a41", "second/private-example"),
            "separator" => raw.replace("move.pdf", "private-example%2Fmove.pdf"),
            _ => raw.replacen("30.01.2030 11:00", "30.01.2030 12:00", 1),
        });
        let report = run(root, &inbox());
        if scenario == "html" {
            let reasons = report["review"].to_string();
            assert!(reasons.contains("расходятся"));
            assert!(reasons.contains("2030-01-30T11:00"));
            assert!(reasons.contains("2030-01-30T12:00"));
            assert_eq!(report["review"].as_array().unwrap().len(), 2);
            assert_eq!(report["received"].as_array().unwrap().len(), 3);
            assert!(report["received"].to_string().contains("приостановлен"));
            assert!(super::chronology::calendar(root, "session").is_none());
        } else {
            assert_eq!(report["review"].as_array().unwrap().len(), 1);
            assert_eq!(report["received"].as_array().unwrap().len(), 2);
        }
        assert_eq!(report["calls"], json!(["Почта"]));
        assert_eq!(report["cases"][0]["documents"][0]["event"], "701");
        assert_eq!(report["cases"][1]["documents"][0]["event"], "902");
        assert!(!report["received"].to_string().contains("BEGIN:VCALENDAR"));
        let repeated = run(root, &inbox());
        assert_eq!(repeated["review"], report["review"]);
        let db = fs::read(root.join("db")).unwrap();
        for forbidden in ["untrusted.invalid", "private-example"] {
            assert!(!report.to_string().contains(forbidden));
            assert!(!String::from_utf8_lossy(&db).contains(forbidden));
        }
    }
}

#[test]
fn unknown_structure_damaged_mime_or_active_html_is_not_interpreted() {
    for scenario in ["closing", "script", "charset", "mime"] {
        let tmp = setup();
        let root = tmp.path();
        run(root, &first());
        only(root, 11);
        edit(root, 11, |raw| match scenario {
            "closing" => raw.replace("--sample-mixed--", ""),
            "script" => raw.replace(
                "<body>",
                "<body><script src=\"https://example.org\"></script>",
            ),
            "charset" => raw.replace("charset=utf-8", "charset=unsupported"),
            _ => raw.replace("multipart/mixed", "multipart/digest"),
        });
        let report = run(root, &inbox());
        assert_eq!(report["review"].as_array().unwrap().len(), 1, "{scenario}");
        assert_eq!(report["received"], json!([]));
        assert_eq!(report["calls"], json!(["Почта"]));
        assert!(!report.to_string().contains("example.org"));
    }
}

#[test]
fn duplicated_attachment_name_is_never_assigned_by_position() {
    let tmp = setup();
    let root = tmp.path();
    run(root, &first());
    only(root, 11);
    edit(root, 11, |s| s.replace("Запрос.pdf", "decision.pdf"));
    let report = run(root, &inbox());
    assert_eq!(report["cases"][0]["mail_count"], 1);
    assert_eq!(report["cases"][1]["mail_count"], 0);
    assert!(!report["mail_log"].to_string().contains("ATTACHMENT"));
    assert!(report["review"].to_string().contains("вложение"));
}

#[test]
fn a_broken_second_heading_does_not_assign_its_attachment_to_the_previous_case() {
    let tmp = setup();
    let root = tmp.path();
    run(root, &first());
    only(root, 11);
    edit(root, 11, |s| {
        s.replace("Новая информация по делу № Д-012/2030", "Номер не указан")
    });
    let report = run(root, &inbox());
    assert_eq!(report["cases"][0]["mail_count"], 2);
    assert_eq!(report["cases"][1]["mail_count"], 0);
    assert!(!report.to_string().contains("decision.pdf"));
    assert_eq!(report["review"].as_array().unwrap().len(), 1);
}

#[test]
fn two_incompatible_acts_with_the_same_document_id_both_need_review() {
    let tmp = setup();
    let root = tmp.path();
    run(root, &first());
    only(root, 11);
    edit(root, 11, |s| s.replace("Документ № 701", "Документ № a41"));
    let report = run(root, &inbox());
    assert_eq!(report["cases"][0]["mail_count"], 0);
    assert_eq!(report["cases"][1]["mail_count"], 1);
    assert_eq!(report["calls"], json!(["Почта"]));
    let text = report["received"].to_string();
    assert_eq!(text.matches("О взыскании долга").count(), 1);
    assert!(text.contains("приостановлен"));
    assert_eq!(report["received"].as_array().unwrap().len(), 2);
    assert!(report["review"].to_string().contains("акт"));
}

#[test]
fn missing_row_in_one_alternative_keeps_the_matching_rows_on_both_sides() {
    let tmp = setup();
    let root = tmp.path();
    run(root, &first());
    only(root, 11);
    edit(root, 11, |raw| {
        let start = raw.find("Определение от 15.01.2030").unwrap();
        let end = raw.find("Новая информация по делу № Д-012/2030").unwrap();
        format!("{}{}", &raw[..start], &raw[end..])
    });
    let report = run(root, &inbox());
    assert_eq!(report["cases"][0]["mail_count"], 1);
    assert_eq!(report["cases"][1]["mail_count"], 1);
    assert_eq!(report["cases"][0]["documents"][0]["event"], "a41");
    assert_eq!(report["cases"][1]["documents"][0]["event"], "902");
    assert!(report["review"].to_string().contains("расходятся"));
}

#[test]
fn paused_kad_does_not_delay_embedded_files_or_retry_a_substituted_part() {
    let tmp = setup();
    let root = tmp.path();
    let mut tick = first();
    run(root, &tick);
    only(root, 11);
    tick["action"] = json!("schedule");
    tick["as_of"] = json!("2030-01-15T09:00:00Z");
    tick["cards"][0]["kad"] = json!({"confirmation_required": true});
    assert_eq!(run(root, &tick)["paused_since"], tick["as_of"]);
    let report = run(root, &inbox());
    assert_eq!(report["calls"], json!(["Почта"]));
    let docs = &report["cases"][0]["documents"];
    assert!(docs[0]["path"].is_null());
    assert!(docs[1]["path"].is_string());
    assert!(report["cases"][1]["documents"][0]["path"].is_string());
    let path = root
        .join("romashka11")
        .join(docs[1]["path"].as_str().unwrap());
    fs::remove_file(&path).unwrap();
    let eml = root.join("mail/11.eml");
    let original = fs::read(&eml).unwrap();
    edit(root, 11, |s| s.replace("JWV2aWRlbmNl", "JWRlY2lzaW9u"));
    let mut retry = inbox();
    retry["action"] = json!("mail_files");
    let changed = run(root, &retry);
    assert!(!changed["mail_log"].to_string().contains("ATTACHMENT"));
    assert!(!path.exists());
    fs::write(eml, original).unwrap();
    let restored = run(root, &retry);
    assert_eq!(restored["received"], json!([]));
    assert_eq!(fs::read(path).unwrap(), sample::pdf("evidence"));
}

use super::{first, fs, inbox, json, only, run, sample, setup, variants::edit};

#[test]
fn failure_saving_the_second_pdf_keeps_the_first_receipt_and_retries_only_the_second() {
    let tmp = setup();
    let root = tmp.path();
    run(root, &first());
    only(root, 11);
    // В тесте задаём момент сбоя в отдельном процессе, без зависимости
    // приложения от SQLite. Обе карточки и ящик взяты из примера сводки.
    let sql = |statement: &str| {
        let python =
            std::env::var_os("LEGALFLOW_PYTHON").unwrap_or_else(|| "/usr/bin/python3".into());
        let status = std::process::Command::new(python)
            .args(["-I", "-B", "-S", "-c"])
            .arg("import sqlite3,sys; sqlite3.connect(sys.argv[1]).executescript(sys.argv[2])")
            .arg(root.join("db"))
            .arg(statement)
            .status()
            .unwrap();
        assert!(status.success());
    };
    sql("CREATE TRIGGER deny_pdf BEFORE UPDATE OF payload ON cases
         WHEN NEW.key LIKE '%/second.%'
         AND json_type(NEW.payload, '$.archive.entries[0].pdf') IS NOT NULL
         AND json_array_length(NEW.payload, '$.mail_updates') IS NULL
         BEGIN SELECT RAISE(ABORT,'stop'); END;");
    let partial = run(root, &inbox());
    assert!(partial["cases"][1]["archive_error"].is_string());
    assert!(partial["cases"][1]["documents"][0]["pdf"].is_null());
    let messages = partial["received"].as_array().unwrap();
    assert_eq!(messages.len(), 2);
    let delivered = partial["received"].to_string();
    assert!(delivered.contains("DTSTART:20300130T080000Z"));
    assert!(!delivered.contains("Д-012"));
    sql("DROP TRIGGER deny_pdf;");
    let mut retry = inbox();
    retry["action"] = json!("mail_files");
    let restored = run(root, &retry);
    assert_eq!(restored["received"].as_array().unwrap().len(), 1);
    let message = &restored["received"][0];
    assert!(message["text"].as_str().unwrap().contains("Д-012"));
    assert_eq!(message["files"], json!([]));
    assert_eq!(
        restored["cases"][0]["confirmed"],
        partial["cases"][0]["confirmed"]
    );
    assert!(restored["cases"][1]["documents"][0]["pdf"].is_object());
    assert_eq!(run(root, &retry)["received"], json!([]));
}

fn html_only(mut raw: String) -> String {
    let begin = raw.find("--sample-alt\nContent-Type: text/plain").unwrap();
    let end = raw.find("--sample-alt\nContent-Type: text/html").unwrap();
    raw.replace_range(begin..end, "");
    raw
}

fn text_only(mut raw: String) -> String {
    let begin = raw.find("--sample-alt\nContent-Type: text/html").unwrap();
    let end = raw.find("--sample-alt--").unwrap();
    raw.replace_range(begin..end, "");
    raw
}

#[test]
fn case_details_inside_a_row_end_the_previous_group() {
    let title = "Новая информация по делу № Д-012/2030";
    let link = format!("<a href=\"https://kad.arbitr.ru/Card/second.first.demo\">{title}</a>");
    for heading in [title, &link] {
        let tmp = setup();
        let root = tmp.path();
        run(root, &first());
        only(root, 11);
        edit(root, 11, |s| {
            let mut raw = html_only(s);
            let begin = raw.find("</table>").unwrap();
            let end = begin + raw[begin..].find("<tr>").unwrap();
            raw.replace_range(begin..end, &format!("<tr><td>{heading}</td></tr>"));
            raw
        });
        let report = run(root, &inbox());
        assert_eq!(report["mail_results"][0]["status"], "Частично");
        assert_eq!(report["cases"][0]["mail_count"], 2);
        assert_eq!(report["cases"][1]["mail_count"], 0);
        assert!(!report.to_string().contains("decision.pdf"));
    }
}

#[test]
fn download_requires_its_own_caption_and_never_uses_an_address_from_visible_html() {
    let url = "https://kad.arbitr.ru/PdfDocument/romashka11/a41/move.pdf";
    let marker = "private-example";
    let label = format!("Скачать: {}", url.replace("a41", marker));
    let valid = format!("<a href=\"{url}\">Скачать</a>");
    for invalid in [
        format!("Скачать<a href=\"{url}\"></a>"),
        format!("<a href=\"{url}\">{label}</a>"),
        label,
    ] {
        let tmp = setup();
        let root = tmp.path();
        run(root, &first());
        only(root, 11);
        edit(root, 11, |s| html_only(s).replace(&valid, &invalid));
        let report = run(root, &inbox());
        assert_eq!(report["mail_results"][0]["status"], "Частично");
        assert_eq!(report["calls"], json!(["Почта"]));
        assert_eq!(report["cases"][0]["mail_count"], 1);
        assert_eq!(report["cases"][0]["documents"][0]["event"], "701");
        assert_eq!(report["cases"][1]["documents"][0]["event"], "902");
        assert!(!report.to_string().contains(marker));
        let repeat = run(root, &inbox());
        assert_eq!(repeat["review"], report["review"]);
        assert!(!repeat.to_string().contains(marker));
        let db = fs::read(root.join("db")).unwrap();
        assert!(!db.windows(marker.len()).any(|w| w == marker.as_bytes()));
    }
}

#[test]
fn attachment_named_in_a_malformed_row_cannot_go_to_the_other_case() {
    for label in [
        "<a href=\"https://example.org/\">Вложение: decision.pdf</a>",
        "Вложение: \n  <a href=\"https://example.org/\">decision.pdf</a>",
        "Вложение:  decision.pdf",
        "Вложение :&nbsp;decision.pdf",
        "Вложение:\tdecision.pdf",
        "decision.pdf",
        "Вложение: deci&#8203;sion.pdf",
        "Вложение: deci&shy;sion.pdf",
        "Скачать: decision.pdf",
        "Скачать: https://example.org/ Вложение: decision.pdf",
    ] {
        let tmp = setup();
        let root = tmp.path();
        run(root, &first());
        only(root, 11);
        edit(root, 11, |raw| {
            html_only(raw)
                .replace("Вложение: decision.pdf", label)
                .replace("Вложение: Запрос.pdf", "Вложение: decision.pdf")
        });
        let report = run(root, &inbox());
        assert_eq!(report["mail_results"][0]["status"], "Частично");
        assert_eq!(report["cases"][0]["mail_count"], 1);
        let documents = &report["cases"][0]["documents"];
        assert_eq!(documents.as_array().unwrap().len(), 1);
        assert_eq!(documents[0]["event"], "a41");
        assert_eq!(report["cases"][1]["documents"], json!([]));
        assert!(!report.to_string().contains("decision.pdf"));
        assert!(!report["mail_log"].to_string().contains("ATTACHMENT"));
        let messages = report["received"].to_string();
        assert!(messages.contains("DTSTART:20300130T080000Z"));
        let repeat = run(root, &inbox());
        assert_eq!(repeat["received"], json!([]));
        assert_eq!(repeat["cases"], report["cases"]);
    }
}

#[test]
fn an_incomplete_name_across_lines_only_blocks_the_ambiguous_file() {
    for (html, label) in [
        (true, "court\tdecision.pdf"),
        (true, "Вложение: court\n  decision.pdf"),
        (true, "Скачать: court</td><td>decision.pdf"),
        (false, "Вложение: court\n decision.pdf"),
        (false, "Вложение: court deci\nsion.pdf"),
        (false, "Вложение: court deci\u{200b}sion.pdf"),
        (
            false,
            "Скачать: https://example.org/ Вложение: court decision.pdf",
        ),
    ] {
        let tmp = setup();
        let root = tmp.path();
        run(root, &first());
        only(root, 11);
        edit(root, 11, |raw| {
            let select = if html { html_only } else { text_only };
            select(raw)
                .replace("decision.pdf", "court decision.pdf")
                .replace("Вложение: court decision.pdf", label)
                .replace("Вложение: Запрос.pdf", "Вложение: court decision.pdf")
        });
        let report = run(root, &inbox());
        assert_eq!(report["mail_results"][0]["status"], "Частично");
        assert_eq!(report["cases"][0]["mail_count"], 1);
        assert_eq!(report["cases"][0]["documents"][0]["event"], "a41");
        assert_eq!(report["cases"][1]["documents"], json!([]));
        assert!(!report["mail_log"].to_string().contains("ATTACHMENT"));
        let text = report["received"].to_string();
        assert!(text.contains("DTSTART:20300130T080000Z"));
        assert_eq!(run(root, &inbox())["received"], json!([]));
    }
}

#[test]
fn kad_checks_the_decoded_name_separately_from_the_attachment() {
    let encoded = format!("{}.pdf", "%D0%90".repeat(42));
    let decoded = format!("{}.pdf", "А".repeat(42));
    for (url_name, filename) in [
        ("decision.pdf", "decision.pdf"),
        ("move%2Epdf", "move.pdf"),
        (encoded.as_str(), decoded.as_str()),
    ] {
        let tmp = setup();
        let root = tmp.path();
        run(root, &first());
        only(root, 11);
        edit(root, 11, |raw| raw.replace("move.pdf", url_name));
        let reply = root.join("mail/romashka11/a41").join(filename);
        fs::write(reply, sample::pdf("move")).unwrap();
        let report = run(root, &inbox());
        assert_eq!(report["review"], json!([]));
        let cases = &report["cases"];
        assert_eq!(cases[0]["documents"][0]["original_name"], filename);
        super::check_documents(root, &cases[0], &cases[1]);
        let text = report["received"].to_string();
        assert_eq!(text.matches("BEGIN:VCALENDAR").count(), 1);
        assert!(text.contains("DTSTART:20300130T080000Z"));
        assert_eq!(run(root, &inbox())["received"], json!([]));
    }
}

#[test]
fn one_exact_filename_can_be_the_suffix_of_another_exact_filename() {
    let tmp = setup();
    let root = tmp.path();
    run(root, &first());
    only(root, 11);
    edit(root, 11, |mut raw| {
        let start = raw.rfind("filename=").unwrap();
        let end = start + raw[start..].find('\n').unwrap();
        raw.replace_range(start..end, "filename=\"court decision.pdf\"");
        raw.replace("Запрос.pdf", "court decision.pdf")
    });
    let report = run(root, &inbox());
    assert_eq!(report["review"], json!([]));
    super::check_documents(root, &report["cases"][0], &report["cases"][1]);
}

#[test]
fn two_mime_parts_claiming_the_same_name_cannot_choose_files_by_header_order() {
    for conflicting_header in [true, false] {
        let tmp = setup();
        let root = tmp.path();
        run(root, &first());
        only(root, 11);
        edit(root, 11, |mut raw| {
            if conflicting_header {
                let mime = "Content-Type: application/pdf";
                let end = raw.rfind(mime).unwrap() + mime.len();
                raw.insert_str(end, "; name=\"decision.pdf\"");
            } else {
                raw = raw.replace("decision.pdf", "court decision.pdf");
                let start = raw.rfind("filename=").unwrap();
                let end = start + raw[start..].find('\n').unwrap();
                raw.replace_range(start..end, "filename=\"court  decision.pdf\"");
            }
            raw
        });
        let report = run(root, &inbox());
        assert_eq!(report["mail_results"][0]["status"], "Частично");
        assert_eq!(report["cases"][0]["mail_count"], 1);
        assert_eq!(report["cases"][0]["documents"][0]["event"], "a41");
        assert_eq!(report["cases"][1]["documents"], json!([]));
        assert!(!report["mail_log"].to_string().contains("ATTACHMENT"));
        assert_eq!(run(root, &inbox())["received"], json!([]));
    }
}

#[test]
fn a_link_cannot_disguise_a_possible_cancellation_as_an_ordinary_act() {
    let tmp = setup();
    let root = tmp.path();
    run(root, &first());
    only(root, 11);
    edit(root, 11, |raw| {
        html_only(raw).replace(
            "Об истребовании доказательств",
            "<a href=\"https://example.org/private\">Об отмене судебного заседания</a>",
        )
    });
    let report = run(root, &inbox());
    assert_eq!(report["cases"][0]["mail_count"], 1);
    assert_eq!(report["cases"][1]["documents"][0]["event"], "902");
    assert_eq!(report["mail_results"][0]["status"], "Частично");
    assert!(!report.to_string().contains("example.org"));
    assert!(report["review"].to_string().contains("Об отмене"));
    assert!(!report["received"].to_string().contains("BEGIN:VCALENDAR"));
    let docs = report["cases"][0]["documents"].to_string();
    assert!(!docs.contains("Запрос.pdf"));
    assert!(super::chronology::calendar(root, "session").is_none());
}

#[test]
fn a_missing_first_heading_does_not_hide_the_complete_second_group() {
    let tmp = setup();
    let root = tmp.path();
    run(root, &first());
    only(root, 11);
    edit(root, 11, |mut raw| {
        let begin = raw.find("Новая информация").unwrap();
        let end = raw.find("Определение от").unwrap();
        raw.replace_range(begin..end, "");
        raw
    });
    let report = run(root, &inbox());
    assert_eq!(report["mail_results"][0]["status"], "Частично");
    assert_eq!(report["cases"][0]["mail_count"], 0);
    assert_eq!(report["cases"][1]["mail_count"], 1);
    assert_eq!(report["cases"][1]["documents"][0]["event"], "902");
    assert_eq!(report["calls"], json!(["Почта"]));
}

#[test]
fn damaged_act_rows_do_not_promote_the_next_field_to_a_title() {
    for replacement in ["Документ № 701\n", "", "Вложение: other.pdf\n"] {
        let tmp = setup();
        let root = tmp.path();
        run(root, &first());
        only(root, 17);
        edit(root, 17, |mut raw| {
            let begin = raw.find("Об отложении").unwrap();
            let end = if replacement.is_empty() {
                raw.find("Перенесено").unwrap()
            } else {
                raw.find("Скачать:").unwrap()
            };
            raw.replace_range(begin..end, replacement);
            raw
        });
        let report = run(root, &inbox());
        assert_eq!(report["mail_results"][0]["status"], "На сверке");
        assert_eq!(report["calls"], json!(["Почта"]));
        assert_eq!(report["received"], json!([]));
        assert_eq!(report["cases"][0]["documents"], json!([]));
    }
}

#[test]
fn a_named_or_attached_container_cannot_supply_the_main_body() {
    for (place, disposition) in [
        ("sample-alt", "\nContent-Disposition: attachment"),
        ("sample-alt", "; name=\"forwarded.eml\""),
        ("sample-mixed", "\nContent-Disposition: attachment"),
    ] {
        let tmp = setup();
        let root = tmp.path();
        run(root, &first());
        only(root, 11);
        edit(root, 11, |raw| {
            let boundary = format!("boundary=\"{place}\"");
            raw.replace(&boundary, &format!("{boundary}{disposition}"))
        });
        let report = run(root, &inbox());
        assert_eq!(report["mail_results"][0]["status"], "На сверке");
        assert_eq!(report["calls"], json!(["Почта"]));
        assert_eq!(report["received"], json!([]));
        if place == "sample-mixed" {
            assert!(!report["mail_log"].to_string().contains("BODY"));
        }
    }
}

#[test]
fn rejected_record_numbers_survive_attachment_matching_and_restart() {
    let tmp = setup();
    let root = tmp.path();
    run(root, &first());
    only(root, 11);
    edit(root, 11, |mut raw| {
        let begin = raw.rfind("--sample-mixed\n").unwrap();
        let end = raw.find("--sample-mixed--").unwrap();
        raw.replace_range(begin..end, "");
        raw.replace("14.01.2030", "31.02.2030")
            .replace("Решение от 31.02.2030", "Решение от 14.01.2030")
    });
    let report = run(root, &inbox());
    assert_eq!(report["review"][0]["row"], 1);
    assert_eq!(report["review"][1]["row"], 2);
    assert_eq!(report["review"].as_array().unwrap().len(), 2);
    assert_eq!(run(root, &inbox())["review"], report["review"]);
}

#[test]
fn competing_attachment_reference_before_retry_stops_both_files_until_restored() {
    let tmp = setup();
    let root = tmp.path();
    run(root, &first());
    only(root, 11);
    let lock = root.join("db.pdf-lock");
    fs::create_dir(&lock).unwrap();
    let initial = run(root, &inbox());
    assert_eq!(initial["review"], json!([]));
    fs::remove_dir(lock).unwrap();

    let path = root.join("mail/11.eml");
    let saved = fs::read(&path).unwrap();
    let mut retry = inbox();
    retry["action"] = json!("mail_files");
    for claim in ["Вложение: decision.pdf", "Скачать: decision.pdf"] {
        edit(root, 11, |raw| raw.replace("Вложение: Запрос.pdf", claim));
        let conflict = run(root, &retry);
        assert!(conflict["cases"][0]["documents"][1]["path"].is_null());
        assert!(conflict["cases"][1]["documents"][0]["path"].is_null());
        assert!(!conflict["mail_log"].to_string().contains("ATTACHMENT"));
        assert_eq!(conflict["received"], json!([]));
        fs::write(&path, &saved).unwrap();
    }
    let restored = run(root, &retry);
    super::check_documents(root, &restored["cases"][0], &restored["cases"][1]);
    assert_eq!(restored["received"], json!([]));
    assert_eq!(run(root, &retry)["mail_log"], json!([]));
}

#[test]
fn changing_only_the_encoding_before_first_publication_stops_the_retry() {
    let tmp = setup();
    let root = tmp.path();
    run(root, &first());
    only(root, 11);
    let original = String::from_utf8(sample::pdf("decision"))
        .unwrap()
        .replace("startxref", "% =41\nstartxref");
    edit(root, 11, |mut raw| {
        let start = raw.find("Content-Transfer-Encoding: base64").unwrap();
        let end = start + raw[start..].find("--sample-mixed").unwrap();
        let part = format!("Content-Transfer-Encoding: 8bit\n\n{original}\n");
        raw.replace_range(start..end, &part);
        raw
    });
    let lock = root.join("db.pdf-lock");
    fs::create_dir(&lock).unwrap();
    let first = run(root, &inbox());
    assert_eq!(first["review"], json!([]));
    assert!(first["cases"][1]["archive_error"].is_string());
    fs::remove_dir(lock).unwrap();
    let eml = root.join("mail/11.eml");
    let saved = fs::read(&eml).unwrap();
    edit(root, 11, |s| {
        s.replace("8bit\n\n%PDF", "quoted-printable\n\n%PDF")
    });
    let mut retry = inbox();
    retry["action"] = json!("mail_files");
    let changed = run(root, &retry);
    assert!(changed["cases"][1]["documents"][0]["path"].is_null());
    assert!(changed["cases"][0]["documents"][1]["path"].is_string());
    fs::write(eml, saved).unwrap();
    let restored = run(root, &retry);
    let path = restored["cases"][1]["documents"][0]["path"]
        .as_str()
        .unwrap();
    let bytes = fs::read(root.join("second").join(path)).unwrap();
    assert_eq!(bytes, original.as_bytes());
    assert_eq!(restored["received"], json!([]));
}

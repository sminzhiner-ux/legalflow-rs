//! Те же дело, письмо и определение. В уведомлениях оставляем только реквизиты.
use super::{example, inbox, run, setup};
use serde_json::{Value, json};
use std::fs;
use std::path::Path;

const PDF: &[u8] = include_bytes!("../../../../examples/pdf-study/romashka.pdf");

fn attachment(root: &Path) {
    for n in [1, 2] {
        let path = root.join(format!("mail/{n}.txt"));
        let message = fs::read_to_string(&path).unwrap();
        let lines: Vec<_> = message
            .lines()
            .filter(|line| !line.starts_with("Заседание:"))
            .collect();
        fs::write(path, lines.join("\n")).unwrap();
    }
    fs::write(root.join("mail/2.pdf"), PDF).unwrap();
}

fn previous(root: &Path, time: &str) -> Value {
    let mut input = example();
    let rows = input["cards"][0]["kad"]["events"].as_array_mut().unwrap();
    let mut moved = rows.last().unwrap().clone();
    moved["id"] = json!("a41");
    moved["date"] = json!("2030-01-14");
    moved["hearing"]["order"] = json!(3);
    moved["hearing"]["decision"]["local"] = json!(time);
    rows.push(moved);
    run(root, &input)
}

fn field<'a>(ics: &'a str, name: &str) -> &'a str {
    ics.lines().find_map(|s| s.strip_prefix(name)).unwrap()
}

#[test]
fn stored_order_corrects_kad_once_and_survives_restart() {
    let tmp = setup();
    let root = tmp.path();
    attachment(root);
    let first = previous(root, "2030-01-30T10:00:00");
    let old = first["received"][0]["files"][0].as_str().unwrap();
    assert_eq!(field(old, "DTSTART:"), "20300130T070000Z");
    let report = run(root, &inbox());
    let case = &report["cases"][0];
    let doc = &case["documents"][1];
    let path = root.join("archive").join(doc["path"].as_str().unwrap());
    assert_eq!(fs::read(path).unwrap(), PDF);
    assert_eq!(report["received"].as_array().unwrap().len(), 1);
    let message = &report["received"][0];
    let text = message["text"].as_str().unwrap();
    for part in ["10:00", "11:00", "по тексту определения", "стр. 2"] {
        assert!(text.contains(part), "{text}");
    }
    let new = message["files"][0].as_str().unwrap();
    assert_eq!(field(new, "UID:"), field(old, "UID:"));
    assert_eq!(field(new, "DTSTART:"), "20300130T080000Z");
    assert_eq!(field(new, "SEQUENCE:"), "4");
    let plan = case["plan"].as_array().unwrap();
    assert_eq!(plan.len(), 1);
    assert!(plan[0]["time"].as_str().unwrap().contains("30.01.2030 11:00"));
    let fact = &doc["pdf"]["findings"][0];
    assert_eq!(fact["page"], 2);
    assert!(fact["quote"].as_str().unwrap().contains("Перенести"));
    let repeat = run(root, &inbox());
    assert_eq!(repeat["received"], json!([]));
    assert_eq!(repeat["cases"][0]["plan"], case["plan"]);
}

#[test]
fn same_time_keeps_quote_without_another_invitation() {
    let tmp = setup();
    let root = tmp.path();
    attachment(root);
    previous(root, "2030-01-30T11:00:00");
    let report = run(root, &inbox());
    assert_eq!(report["received"], json!([]));
    let case = &report["cases"][0];
    assert_eq!(case["documents"][1]["pdf"]["findings"][0]["page"], 2);
    assert_eq!(case["plan"].as_array().unwrap().len(), 1);
    assert_eq!(case["confirmed"].as_array().unwrap().len(), 1);
}

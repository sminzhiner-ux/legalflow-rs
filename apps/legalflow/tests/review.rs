use serde_json::{Value, json};
use std::path::Path;
use std::process::{Command, Output};

fn example() -> Value {
    serde_json::from_str(include_str!("../../../examples/review.json")).unwrap()
}

fn automatic() -> Value {
    serde_json::from_str(include_str!("../../../examples/automatic.json")).unwrap()
}

fn run(dir: &Path, data: &Value, command: &str, save: bool) -> Output {
    let path = dir.join("review.json");
    std::fs::write(&path, data.to_string()).unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_legalflow"));
    cmd.arg(command).arg(path);
    if save {
        cmd.arg("--db").arg(dir.join("review.db"));
    }
    cmd.output().unwrap()
}

fn success(output: Output) -> String {
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout).unwrap()
}

fn edit(data: &mut Value, hour: u8, action: Value) {
    data["reports"].as_array_mut().unwrap().push(json!({
        "act_id":"a2", "author":"Юрист Б",
        "edited_at":format!("2030-01-11T{hour}:00:00Z"), "action":action
    }));
}

#[test]
fn court_text_sets_time_without_confirmation_in_either_order() {
    for reverse in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let replay = |d: &Value| success(run(dir.path(), d, "replay", true));
        let file = |d: &Value| success(run(dir.path(), d, "calendar", true));
        let mut data = automatic();
        if reverse {
            data["reports"].as_array_mut().unwrap().swap(1, 2);
        }
        replay(&data);
        let plan = replay(&data);
        assert!(plan.contains("Расхождение") && plan.contains("10:00"));
        assert!(plan.contains("по тексту определения"));
        assert!(plan.lines().last().unwrap().contains("28.01.2030 11:00"));
        assert!(!plan.contains("Требуется сверка"));
        let calendar = file(&data);
        assert!(calendar.contains("DTSTART:20300128T080000Z"));
        let unfolded = calendar.replace("\r\n ", "");
        assert!(unfolded.contains("по тексту определения"));
        assert_eq!(calendar, success(run(dir.path(), &data, "calendar", false)));
        if !reverse {
            assert!(calendar.contains("SEQUENCE:3\r\n"));
        }
        edit(
            &mut data,
            13,
            json!({"kind":"manual","local":"2030-01-28T12:30:00"}),
        );
        replay(&data);
        assert!(file(&data).contains("DTSTART:20300128T093000Z"));
        edit(&mut data, 14, json!({"kind":"automatic"}));
        assert!(replay(&data).lines().last().unwrap().contains("11:00"));
        assert!(file(&data).contains("DTSTART:20300128T080000Z"));
    }
}

#[test]
fn earlier_source_times_remain_visible_after_automatic_choice_and_cancellation() {
    for reverse in [false, true] {
        check_cancelled_history(reverse);
    }
}

fn check_cancelled_history(reverse: bool) {
    let dir = tempfile::tempdir().unwrap();
    let mut data = automatic();
    let mut cancel = data["reports"][1].clone();
    cancel["act_id"] = "a3".into();
    cancel["record_id"] = "k3".into();
    cancel["act"] = "Отмена заседания".into();
    cancel["order"] = 3.into();
    cancel["decision"] = json!({"kind":"cancelled"});
    if reverse {
        data["reports"].as_array_mut().unwrap().swap(1, 2);
    }
    data["reports"].as_array_mut().unwrap().push(cancel);
    success(run(dir.path(), &data, "replay", true));
    data["reports"] = json!([]);
    let plan = success(run(dir.path(), &data, "replay", true));
    assert!(plan.lines().last().unwrap().contains("отменено"));
    let times = [
        ("КАД k2", "28.01.2030 10:00"),
        ("text-2", "28.01.2030 11:00"),
    ];
    for (source, time) in times {
        assert!(plan.lines().any(|s| s.contains(source) && s.contains(time)));
    }
    assert!(plan.contains("по тексту определения"));
    assert!(!run(dir.path(), &data, "calendar", true).status.success());
}

#[test]
fn contradictory_act_texts_or_unclear_zone_do_not_supply_a_time() {
    let dir = tempfile::tempdir().unwrap();
    for zone in ["Europe/Moscow", "unknown", "Asia/Yekaterinburg"] {
        let mut data = automatic();
        let mut text = data["reports"][2].clone();
        text["record_id"] = "other".into();
        text["decision"]["local"] = "2030-01-28T12:00:00".into();
        text["decision"]["zone"] = zone.into();
        data["reports"].as_array_mut().unwrap().push(text);
        let plan = success(run(dir.path(), &data, "replay", false));
        assert!(plan.contains("нужна сверка"));
        assert!(!run(dir.path(), &data, "calendar", false).status.success());
    }
}

#[test]
fn automatic_time_can_be_corrected_even_without_a_disagreement() {
    for count in [2, 3] {
        let dir = tempfile::tempdir().unwrap();
        let replay = |d: &Value| success(run(dir.path(), d, "replay", true));
        let calendar = |d: &Value| success(run(dir.path(), d, "calendar", true));
        let mut data = example();
        data["reports"][2]["decision"]["local"] = "2030-01-28T10:00:00".into();
        data["reports"].as_array_mut().unwrap().truncate(count);
        assert!(replay(&data).lines().last().unwrap().contains("10:00"));
        assert!(calendar(&data).contains("DTSTART:20300128T070000Z"));
        edit(
            &mut data,
            13,
            json!({"kind":"manual","local":"2030-01-28T12:30:00"}),
        );
        let plan = replay(&data);
        assert!(plan.lines().any(|line| {
            line.contains("Юрист Б") && line.contains("10:00") && line.contains("12:30")
        }));
        assert!(calendar(&data).contains("DTSTART:20300128T093000Z"));
        let repeat = data["reports"][1].clone();
        data["reports"].as_array_mut().unwrap().push(repeat);
        assert!(replay(&data).lines().last().unwrap().contains("12:30"));
        edit(&mut data, 14, json!({"kind":"undo"}));
        let plan = replay(&data);
        assert!(plan.lines().last().unwrap().contains("10:00"));
        assert!(plan.lines().any(|line| {
            line.contains("Отмена правки") && line.contains("12:30") && line.contains("10:00")
        }));
        assert!(calendar(&data).contains("SEQUENCE:4\r\n"));
        assert!(replay(&data).contains("Проверьте прежнюю запись в календаре"));
        edit(
            &mut data,
            15,
            json!({"kind":"manual","local":"2030-01-28T12:30:00"}),
        );
        replay(&data);
        edit(&mut data, 16, json!({"kind":"automatic"}));
        assert!(replay(&data).contains("Проверьте прежнюю запись в календаре"));
    }
}

#[test]
fn manual_date_undo_and_automatic_mode_retain_the_audit_trail() {
    let dir = tempfile::tempdir().unwrap();
    let replay = |d: &Value| success(run(dir.path(), d, "replay", true));
    let calendar = |d: &Value| run(dir.path(), d, "calendar", true);
    let mut data = example();
    edit(
        &mut data,
        13,
        json!({"kind":"manual", "local":"2030-01-29T12:30:00"}),
    );
    replay(&data);
    let plan = replay(&data);
    assert!(plan.lines().last().unwrap().contains("29.01.2030 12:30"));
    assert!(plan.lines().any(|line| {
        line.contains("Юрист Б")
            && line.contains("2030-01-11 13:00:00 UTC")
            && line.contains("28.01.2030 11:00")
            && line.contains("29.01.2030 12:30")
    }));
    assert!(success(calendar(&data)).contains("DTSTART:20300129T093000Z"));
    edit(&mut data, 14, json!({"kind":"undo"}));
    assert!(replay(&data).lines().last().unwrap().contains("11:00"));
    assert!(success(calendar(&data)).contains("SEQUENCE:5\r\n"));
    edit(&mut data, 15, json!({"kind":"automatic"}));
    assert!(replay(&data).lines().last().unwrap().contains("сверка"));
    assert!(replay(&data).contains("Проверьте прежнюю запись в календаре"));
    assert!(!calendar(&data).status.success());
    edit(&mut data, 16, json!({"kind":"select", "source":"kad"}));
    assert!(replay(&data).lines().last().unwrap().contains("10:00"));
    assert!(success(calendar(&data)).contains("DTSTART:20300128T070000Z"));
}

#[test]
fn an_edit_cannot_hide_another_conflict_or_override_a_later_act() {
    let dir = tempfile::tempdir().unwrap();
    let rejected = |d: &Value| assert!(!run(dir.path(), d, "replay", false).status.success());
    let mut data = example();
    data["reports"][3]["act_id"] = "a1".into();
    rejected(&data);
    let mut data = example();
    data["reports"][3]["action"]["source"] = "pdf".into();
    rejected(&data);
    for zone in ["unknown", "Asia/Yekaterinburg"] {
        let mut data = example();
        data["reports"][2]["decision"]["zone"] = zone.into();
        rejected(&data);
    }
    let mut data = example();
    let mut third = data["reports"][2].clone();
    third["decision"]["local"] = "2030-01-28T12:00:00".into();
    data["reports"].as_array_mut().unwrap().push(third);
    let plan = success(run(dir.path(), &data, "replay", false));
    assert!(plan.contains("12:00") && plan.contains("Юрист А"));
    assert!(!run(dir.path(), &data, "calendar", false).status.success());
}

#[test]
fn a_new_contradiction_is_not_a_retry_even_if_kad_had_that_time() {
    for source in ["mail", "pdf"] {
        let dir = tempfile::tempdir().unwrap();
        let mut data = example();
        success(run(dir.path(), &data, "replay", true));
        let mut report = data["reports"][2].clone();
        report["source"] = source.into();
        report["decision"]["local"] = "2030-01-28T10:00:00".into();
        data["reports"].as_array_mut().unwrap().push(report);
        let plan = success(run(dir.path(), &data, "replay", true));
        assert!(!run(dir.path(), &data, "calendar", true).status.success());
        assert!(plan.contains("Выбор юриста до сверки") && plan.contains("11:00"));
        edit(&mut data, 13, json!({"kind":"select", "source":"kad"}));
        let plan = success(run(dir.path(), &data, "replay", true));
        assert!(plan.lines().any(|line| {
            line.contains("Юрист Б") && line.contains("11:00") && line.contains("10:00")
        }));
    }
}

#[test]
fn exhausted_calendar_versions_are_reported_and_do_not_prevent_cancellation() {
    let dir = tempfile::tempdir().unwrap();
    let replay = |d: &Value| success(run(dir.path(), d, "replay", true));
    let mut data = example();
    for i in [1, 2] {
        data["reports"][i]["order"] = (i32::MAX - 1).into();
    }
    replay(&data);
    let mut last = data["reports"][1].clone();
    last["act_id"] = "a3".into();
    last["record_id"] = "k3".into();
    last["order"] = i32::MAX.into();
    data["reports"].as_array_mut().unwrap().push(last);
    replay(&data);
    assert!(replay(&data).contains("Исчерпаны номера версий календаря"));
    let file = run(dir.path(), &data, "calendar", true);
    assert!(!file.status.success());
    assert!(String::from_utf8(file.stderr).unwrap().contains("версий"));
    data["reports"][4]["decision"] = json!({"kind":"cancelled"});
    data["hearing"]["proceeding_id"] = "other".into();
    assert!(replay(&data).lines().last().unwrap().contains("отменено"));
}

#[test]
fn verified_mail_time_in_plan_and_calendar_survives_replay() {
    for save in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let replay = |d: &Value| success(run(dir.path(), d, "replay", save));
        let calendar = |d: &Value| run(dir.path(), d, "calendar", save);
        let mut data = example();
        let entries = data["reports"].as_array_mut().unwrap();
        let choice = entries.pop().unwrap();
        let mail = entries[2].clone();
        let plan = replay(&data);
        assert!(plan.contains("КАД · Определение от 10.01.2030 · 28.01.2030 10:00"));
        assert!(plan.contains("Почта · Об отложении судебного заседания · 28.01.2030 11:00"));
        assert!(!calendar(&data).status.success());

        data["reports"].as_array_mut().unwrap().push(choice);
        replay(&data);
        data["reports"].as_array_mut().unwrap().push(mail);
        let plan = replay(&data);
        assert!(plan.lines().last().unwrap().contains("28.01.2030 11:00"));
        assert!(plan.contains("Юрист А") && plan.contains("28.01.2030 10:00"));
        let file = success(calendar(&data));
        assert!(file.contains("DTSTART:20300128T080000Z"));
        assert!(file.contains("SEQUENCE:3\r\n"));
        assert!(file.contains("UID:romashka5.first.demo.session@legalflow.invalid"));
        assert!(file.replace("\r\n ", "").contains("UTC+03:00"));

        let mut cancel = data["reports"][1].clone();
        cancel["act_id"] = "a3".into();
        cancel["record_id"] = "k3".into();
        cancel["order"] = 3.into();
        cancel["decision"] = json!({"kind":"cancelled"});
        data["reports"].as_array_mut().unwrap().push(cancel);
        let plan = replay(&data);
        assert!(plan.contains("Юрист А") && plan.contains("28.01.2030 10:00"));
        assert!(plan.lines().last().unwrap().contains("отменено"));
        assert!(!calendar(&data).status.success());
    }
}

#[test]
fn independent_checks_survive_restart() {
    let dir = tempfile::tempdir().unwrap();
    let replay = |d: &Value| success(run(dir.path(), d, "replay", true));
    let mut data: Value =
        serde_json::from_str(include_str!("../../../examples/outage.json")).unwrap();
    let first = replay(&data);
    assert!(first.contains("Нет соединения"));
    assert!(first.contains("10.01.2030 06:00 UTC"));
    assert!(first.contains("11.01.2030 07:00 UTC"));
    assert!(first.lines().last().unwrap().contains("28.01.2030 11:00"));
    let calendar = || success(run(dir.path(), &data, "calendar", true));
    let moved = calendar();
    assert!(moved.contains("DTSTART:20300128T080000Z"));
    data = serde_json::from_str(include_str!("../../../examples/recovered.json")).unwrap();
    data["checks"].as_array_mut().unwrap().push(json!({
        "source":"kad","at":"2030-01-12T07:00:00Z","error":"Перерыв"
    }));
    let restored = replay(&data);
    assert!(!restored.contains("Нет соединения"));
    assert!(restored.contains("11.01.2030 07:00 UTC"));
    assert!(restored.contains("Перерыв"));
    assert_eq!(restored.matches("Почта m1").count(), 1);
    assert_eq!(restored, replay(&data));
    let after = success(run(dir.path(), &data, "calendar", true));
    for line in moved.lines() {
        let fields = ["UID:", "SEQUENCE:", "DTSTART:"];
        if fields.iter().any(|field| line.starts_with(field)) {
            assert!(after.lines().any(|value| value == line));
        }
    }
    assert!(after.replace("\r\n ", "").contains("Судебная почта"));
}

#[test]
fn missed_mail_after_cancellation_never_reopens_calendar() {
    let dir = tempfile::tempdir().unwrap();
    let mut data: Value =
        serde_json::from_str(include_str!("../../../examples/outage.json")).unwrap();
    let replay = |d: &Value| success(run(dir.path(), d, "replay", true));
    replay(&data);
    let mut kad = data["checks"][2].take();
    kad["at"] = json!("2030-01-12T03:00:00Z");
    kad["reports"].as_array_mut().unwrap().push(json!({
        "source":"kad", "record_id":"k3", "received_at":"2030-01-12T02:00:00Z",
        "act_id":"a3", "order":3, "act":"Отмена", "act_date":"2030-01-12",
        "decision":{"kind":"cancelled"}
    }));
    data["checks"] = json!([kad]);
    assert!(replay(&data).lines().last().unwrap().contains("отменено"));
    assert!(!run(dir.path(), &data, "calendar", true).status.success());
    data = serde_json::from_str(include_str!("../../../examples/recovered.json")).unwrap();
    let plan = replay(&data);
    assert!(plan.contains("Почта m1"));
    assert!(plan.lines().last().unwrap().contains("отменено"));
    assert!(!run(dir.path(), &data, "calendar", true).status.success());
}

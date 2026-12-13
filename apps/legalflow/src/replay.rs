//! Локальная проверка одной истории без сети и рабочей базы.
use chrono::{DateTime, Utc};
use legalflow_hearings::{Action, Change, Decision, Fact, Hearing, Identity, Slot, Source, Status};
use legalflow_matching::{Check, Entry, History, Link};
use legalflow_storage::{RecordedChange, Store};
use serde::Deserialize;
use std::ffi::OsStr;
use std::fmt::Write;
use std::path::Path;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Scenario {
    as_of: DateTime<Utc>,
    hearing: Identity,
    #[serde(default)]
    offset: u32,
    reports: Vec<Entry>,
    #[serde(default)]
    checks: Vec<Check>,
}

fn source_name(source: Source) -> &'static str {
    match source {
        Source::Kad => "КАД",
        Source::Mail => "Почта",
        Source::Pdf => "PDF",
        Source::ActText => "Время по тексту определения",
    }
}

fn describe(change: Change) -> String {
    match (change.before, change.after) {
        (Status::Scheduled(old), Status::Scheduled(new)) => {
            let title = if old.start == new.start {
                "Изменились сведения о заседании"
            } else {
                "Заседание перенесено"
            };
            format!(
                "{title}. Было {}. Стало {}. Проверьте календарь.",
                old.label(),
                new.label()
            )
        }
        (_, Status::Scheduled(slot)) => format!("Назначено заседание. {}", slot.label()),
        (Status::Scheduled(old), Status::Cancelled) => {
            format!("Отменено заседание {}. Проверьте календарь.", old.label())
        }
        (_, Status::Cancelled) => "Заседание отменено. Проверьте календарь.".into(),
        (_, Status::Review) => "Требуется сверка. Проверьте календарь.".into(),
        (_, Status::Empty) => unreachable!("у обработанного заседания есть основание"),
    }
}

fn show_change(output: &mut String, source: Source, event: RecordedChange) {
    if !event.resolved_by_act {
        let name = source_name(source);
        writeln!(output, "{name} · {}", describe(event.change)).unwrap();
    }
}

fn review_details(history: &mut String, hearing: &Hearing) {
    if let Some(slot) = hearing.selected() {
        writeln!(history, "   Выбор юриста до сверки · {}", slot.label()).unwrap();
    }
    for (fact, act, source) in hearing.current_facts() {
        let detail = match fact {
            Fact::Scheduled(slot) => slot.label(),
            Fact::Cancelled => "отмена".to_string(),
            Fact::Unclear => "данных недостаточно".to_string(),
        };
        writeln!(history, "   {} · {act} · {detail}", source_name(source)).unwrap();
    }
}

fn origins(output: &mut String, history: &History) {
    for (record, link) in history.records() {
        let source = source_name(record.source);
        let label = match link {
            Link::Unconfirmed(why) => format!("На сверку - {why}"),
            Link::Confirmed { warning } => {
                let id = record.act_id.as_deref().expect("подтверждённый ключ акта");
                match warning {
                    Some(why) => format!("Акт {id} · На сверку - {why}"),
                    None => format!("Акт {id}"),
                }
            }
        };
        let detail = match &record.decision {
            Some(Decision::Scheduled { local, .. }) => {
                format!(" · в источнике указано {}", local.format("%d.%m.%Y %H:%M"))
            }
            Some(Decision::Cancelled {}) => " · отмена заседания".to_string(),
            _ => String::new(),
        };
        writeln!(
            output,
            "{label} · {source} {} · {} · дата акта {} · получено {}{detail}",
            record.record_id,
            record.act,
            record.act_date.format("%d.%m.%Y"),
            record.received_at
        )
        .unwrap();
    }
}

fn revisions(output: &mut String, hearing: &Hearing) {
    for revision in hearing.revisions() {
        let edit = &revision.edit;
        let action = match edit.action {
            Action::Select { source } => source_name(source),
            Action::Manual { .. } => "Ввод вручную",
            Action::Undo {} => "Отмена правки",
            Action::Automatic {} => "Автозаполнение",
        };
        let value = |slot: &Option<Slot>| match slot {
            Some(slot) => slot.label(),
            None => "время не подтверждено".to_string(),
        };
        writeln!(
            output,
            "Акт {} · {} · {} · {action}. До правки - {}. После правки - {}.",
            edit.act_id,
            edit.author,
            edit.edited_at,
            value(&revision.before),
            value(&revision.after)
        )
        .unwrap();
        for (source, slot) in &revision.variants {
            writeln!(output, "   {} · {}", source_name(*source), slot.label()).unwrap();
        }
    }
}

const LIMIT: &str = "Исчерпаны номера версий календаря. Файл не сформирован.";

pub fn run(path: &OsStr, calendar: bool, db: Option<&Path>) -> Result<String, String> {
    let file = std::fs::File::open(path).map_err(|_| "Не удалось открыть файл сценария.")?;
    let input: Scenario = serde_json::from_reader(std::io::BufReader::new(file)).map_err(|e| {
        format!(
            "Проверьте формат сценария. Строка {}, позиция {}.",
            e.line(),
            e.column()
        )
    })?;
    let mut history = format!("{} · {}\n", input.hearing.number, input.hearing.court);
    let (mut timeline, mut store) = match db {
        Some(path) => {
            let mut store = if calendar {
                Store::read_only(path)
            } else {
                Store::open(path)
            }
            .map_err(|_| "Не удалось открыть учебную базу. Проверьте путь и версию.")?;
            let timeline = store
                .load(&input.hearing)
                .map_err(|_| "Не удалось восстановить заседание.")?;
            // Запрос по старой ссылке не должен повторно вносить сведения из JSON.
            if calendar {
                return export(timeline.hearing(), input.as_of);
            }
            (timeline, Some(store))
        }
        None if input.offset != 0 => return Err("Для продолжения истории укажите --db.".into()),
        None => (History::new(input.hearing.clone())?, None),
    };
    if !input.checks.is_empty() && store.is_none() {
        return Err("Для независимых проверок укажите --db.".into());
    }
    let mut position = input.offset;
    for (i, report) in input.reports.into_iter().enumerate() {
        let source = report.source();
        let change = if let Some(store) = &mut store {
            position = position
                .checked_add(1)
                .ok_or("Слишком большая позиция записи.")?;
            let (updated, change) =
                store
                    .record(&input.hearing, position, &report)
                    .map_err(|_| {
                        format!(
                            "Запись {position} не сохранена. Проверьте позицию, сведения и базу."
                        )
                    })?;
            timeline = updated;
            change
        } else {
            timeline
                .apply(report)
                .map_err(|e| format!("Запись {}. {e}.", i + 1))?
        };
        if let Some(change) = change
            && !calendar
            && let Some(source) = source
        {
            let event = RecordedChange {
                change,
                resolved_by_act: timeline.hearing().resolved_by_act(),
            };
            show_change(&mut history, source, event);
        }
    }
    if let Some(store) = &mut store {
        for check in input.checks {
            let name = source_name(check.source);
            let (updated, changes) = store
                .check(&input.hearing, &check)
                .map_err(|_| format!("{name}. Не удалось сохранить проверку."))?;
            timeline = updated;
            for change in changes {
                show_change(&mut history, check.source, change);
            }
        }
        let mut lines = Vec::new();
        let mut checked = false;
        for source in [Source::Kad, Source::Mail] {
            let progress = store
                .progress(&input.hearing, source)
                .map_err(|_| "Не удалось прочитать результаты проверок.")?;
            checked |= progress.is_some();
            let success = progress
                .as_ref()
                .and_then(|p| p.success)
                .map(|at| at.format("%d.%m.%Y %H:%M UTC").to_string())
                .unwrap_or_else(|| "ещё не было".into());
            let name = source_name(source);
            let mut line = format!("{name} · Последняя успешная проверка - {success}");
            if let Some(error) = progress.and_then(|p| p.error) {
                write!(line, ". Сбой - {error}").unwrap();
            }
            lines.push(line);
        }
        if checked {
            for line in lines {
                writeln!(history, "{line}").unwrap();
            }
        }
    }
    let hearing = timeline.hearing();
    if calendar {
        return export(hearing, input.as_of);
    }
    origins(&mut history, &timeline);
    revisions(&mut history, hearing);
    if hearing.resolved_by_act() {
        writeln!(
            history,
            "Расхождение. Время выбрано по тексту определения. Проверьте прежнюю запись в календаре."
        )
        .unwrap();
    } else if !hearing.revisions().is_empty() {
        writeln!(history, "Проверьте прежнюю запись в календаре.").unwrap();
    }
    if hearing.calendar_limit_reached() && hearing.upcoming(input.as_of).is_some() {
        writeln!(history, "{LIMIT}").unwrap();
    }
    let state = match hearing.status() {
        Status::Cancelled => "заседание отменено".to_string(),
        Status::Review => {
            // Новые источники могут дополнить сведения без смены статуса.
            review_details(&mut history, hearing);
            "нужна сверка, выдача файла приостановлена".to_string()
        }
        Status::Empty => "нет данных".to_string(),
        Status::Scheduled(_) => hearing
            .upcoming(input.as_of)
            .map_or_else(|| "нет предстоящего заседания".to_string(), |s| s.label()),
    };
    writeln!(
        history,
        "План на {} · {state}",
        input.as_of.format("%d.%m.%Y %H:%M UTC")
    )
    .unwrap();
    Ok(history)
}

fn export(hearing: &Hearing, now: DateTime<Utc>) -> Result<String, String> {
    if hearing.calendar_limit_reached() && hearing.upcoming(now).is_some() {
        return Err(LIMIT.into());
    }
    hearing.calendar(now).ok_or_else(|| {
        "Нет подтверждённого предстоящего заседания. Файл не сформирован.".to_string()
    })
}

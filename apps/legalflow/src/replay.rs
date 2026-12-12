//! Локальная проверка одной истории без сети и рабочей базы.
use chrono::{DateTime, Utc};
use legalflow_hearings::{Change, Fact, Hearing, Identity, Report, Source, Status};
use serde::Deserialize;
use std::ffi::OsStr;
use std::fmt::Write;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Scenario {
    as_of: DateTime<Utc>,
    hearing: Identity,
    reports: Vec<Report>,
}

fn source_name(source: Source) -> &'static str {
    match source {
        Source::Kad => "КАД",
        Source::Mail => "Почта",
        Source::Pdf => "PDF",
    }
}

fn describe(change: Change, hearing: &Hearing) -> String {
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
        (_, Status::Review) => {
            let mut message = String::from("Требуется сверка. Проверьте календарь.");
            for (fact, act, source) in hearing.current_facts() {
                let detail = match fact {
                    Fact::Scheduled(slot) => slot.label(),
                    Fact::Cancelled => "отмена".to_string(),
                    Fact::Unclear => "данных недостаточно".to_string(),
                };
                write!(message, "\n   {} · {act} · {detail}", source_name(source)).unwrap();
            }
            message
        }
        (_, Status::Empty) => unreachable!("у обработанного заседания есть основание"),
    }
}

pub fn run(path: &OsStr, calendar: bool) -> Result<String, String> {
    let file = std::fs::File::open(path).map_err(|_| "Не удалось открыть файл сценария.")?;
    let input: Scenario = serde_json::from_reader(std::io::BufReader::new(file)).map_err(|e| {
        format!(
            "Проверьте формат сценария. Строка {}, позиция {}.",
            e.line(),
            e.column()
        )
    })?;
    let mut history = format!("{} · {}\n", input.hearing.number, input.hearing.court);
    let mut hearing = Hearing::new(input.hearing)?;
    for (i, report) in input.reports.into_iter().enumerate() {
        let source = source_name(report.source);
        let change = hearing
            .apply(report)
            .map_err(|e| format!("Запись {}. {e}.", i + 1))?;
        if let Some(change) = change
            && !calendar
        {
            writeln!(history, "{source} · {}", describe(change, &hearing)).unwrap();
        }
    }
    if calendar {
        return hearing.calendar(input.as_of).ok_or_else(|| {
            "Нет подтверждённого предстоящего заседания. Файл не сформирован.".to_string()
        });
    }
    let state = match hearing.status() {
        Status::Cancelled => "заседание отменено".to_string(),
        Status::Review => "нужна сверка, выдача файла приостановлена".to_string(),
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

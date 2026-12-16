//! Один разбор реквизитов для текста и HTML. Пропуски остаются внутри
//! своего блока. Для принятия записи обе версии должны указывать одно и то же.
use super::{BOUNDS, FILE, FORMAT, GUARD, Letter, Original, Result, Subject, Warning, number};
use crate::{Change, Filing, Hearing, Notice, parse};
use chrono::{DateTime, Datelike, NaiveDate, NaiveDateTime, Utc};

const CASE: &str = "Новая информация по делу № ";
const DOCUMENT: &str = "Суд направил документ по делу № ";
const COURT: &str = "Проверьте номер дела, суд, инстанцию и стороны.";
const DATE: &str = "Проверьте дату судебного акта.";
const TIME: &str = "Проверьте дату, время и основание переноса заседания.";
const LINK: &str = "Проверьте адрес документа и его принадлежность записи.";
const DIFFERENT: &str = "Текстовая и HTML-версии письма расходятся.";

type Blocks = Vec<Vec<String>>;

pub(super) fn paragraphs(text: &str) -> Blocks {
    let mut blocks = Vec::new();
    let mut lines = Vec::new();
    for line in text.lines().map(str::trim) {
        if (line.is_empty() || line.starts_with(CASE) || line.starts_with(DOCUMENT))
            && !lines.is_empty()
        {
            blocks.push(std::mem::take(&mut lines));
        }
        if !line.is_empty() {
            lines.push(line.to_owned());
        }
    }
    if !lines.is_empty() {
        blocks.push(lines);
    }
    blocks
}

fn field(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 512
        && s == s.trim()
        && !s.contains("://")
        && !s.contains(['<', '>', '?', '#'])
        && !s.chars().any(char::is_control)
}

fn value(line: &str, label: &str) -> Option<String> {
    let s = line.strip_prefix(label)?;
    field(s).then(|| s.into())
}

fn date(text: &str) -> Option<NaiveDate> {
    let day = NaiveDate::parse_from_str(text, "%d.%m.%Y").ok()?;
    (text.len() == 10 && (1..=9999).contains(&day.year())).then_some(day)
}

fn filing(uid: u32, at: DateTime<Utc>, n: &str, lines: &[String]) -> Option<Filing> {
    let [service, title, court, code, document, applicant, received] = lines else {
        return None;
    };
    if service != "Мой арбитр" || title.strip_prefix("Документы приняты по делу № ")? != n
    {
        return None;
    }
    let submission = value(code, "Отправление № ")?;
    if !parse::id(&submission) {
        return None;
    }
    Some(Filing {
        uid,
        received_at: at,
        number: n.into(),
        court: value(court, "Суд: ")?,
        submission,
        document: value(document, "Документ: ")?,
        applicant: value(applicant, "Заявитель: ")?,
        date: date(received.strip_prefix("Дата приёма: ")?)?,
        status: "Документы приняты".into(),
    })
}

struct CaseBlock {
    number: String,
    court: String,
    stage: String,
    parties: Vec<(String, String)>,
}

fn case_block(lines: &[String], prefix: &str) -> Option<CaseBlock> {
    let [heading, court, stage, parties @ ..] = lines else {
        return None;
    };
    let n = heading.strip_prefix(prefix)?;
    if !number(n) || !(2..=32).contains(&parties.len()) {
        return None;
    }
    let mut names = Vec::new();
    for party in parties {
        let (role, name) = party.split_once(": ")?;
        if !matches!(role, "Истец" | "Ответчик" | "Третье лицо") || !field(name)
        {
            return None;
        }
        names.push((role.to_lowercase(), name.into()));
    }
    Some(CaseBlock {
        number: n.into(),
        court: value(court, "Суд: ")?,
        stage: value(stage, "Инстанция: ")?,
        parties: names,
    })
}

fn transfer(line: &str, title: &str) -> Option<Hearing> {
    let (before, after) = line.strip_prefix("Перенесено с ")?.split_once(" на ")?;
    let (after, room) = after.split_once(" (МСК), зал ")?;
    if !room.bytes().all(|b| b.is_ascii_digit()) || !(1..=5).contains(&room.len()) {
        return None;
    }
    let local = |s: &str| {
        let time = NaiveDateTime::parse_from_str(s, "%d.%m.%Y %H:%M").ok()?;
        (s.len() == 16 && (1..=9999).contains(&time.year())).then_some(time)
    };
    let previous = local(before)?;
    let next = local(after)?;
    let change = Change::Scheduled(next, "Europe/Moscow".into(), Some(format!("зал {room}")));
    if previous == next || !parse::consistent(title, &change) {
        return None;
    }
    Some(Hearing::Transfer { previous, change })
}

fn original(lines: &[String]) -> Result<(String, Original)> {
    match lines {
        [download] => {
            let url = download.strip_prefix("Скачать: ").ok_or(LINK)?;
            if url.contains(['?', '#']) || url.chars().any(char::is_whitespace) {
                return Err(LINK);
            }
            let path = url
                .strip_prefix("https://kad.arbitr.ru/PdfDocument/")
                .ok_or(LINK)?;
            let (_, tail) = path.split_once('/').ok_or(LINK)?;
            let (event, _) = tail.split_once('/').ok_or(LINK)?;
            if !parse::id(event) {
                return Err(LINK);
            }
            // Полную ссылку проверит pdf::link с выбранной карточкой и актом.
            Ok((event.into(), Original::Link(url.into())))
        }
        [document, attachment] => {
            let id = document.strip_prefix("Документ № ").ok_or(LINK)?;
            let name = attachment.strip_prefix("Вложение: ").ok_or(FILE)?;
            if !parse::id(id) || !field(name) || name.contains('%') || !parse::filename(name) {
                return Err(FILE);
            }
            Ok((id.into(), Original::Attachment(name.into())))
        }
        _ => Err(BOUNDS),
    }
}

impl CaseBlock {
    fn notice(
        &self,
        uid: u32,
        at: DateTime<Utc>,
        service: &str,
        lines: &[String],
    ) -> Result<Notice> {
        let [head, result, rest @ ..] = lines else {
            return Err(BOUNDS);
        };
        let (kind, day) = head.split_once(" от ").ok_or(DATE)?;
        let date = date(day).ok_or(DATE)?;
        if !field(kind) || !field(result) || result.contains(" от ") {
            return Err(BOUNDS);
        }
        let title = format!("{kind} {result}");
        let (hearing, rest) = if let [line, tail @ ..] = rest
            && line.starts_with("Перенесено")
        {
            (Some(transfer(line, &title).ok_or(TIME)?), tail)
        } else {
            (None, rest)
        };
        let (event, original) = original(rest)?;
        Ok(Notice {
            uid,
            received_at: at,
            sender: GUARD.into(),
            service: service.into(),
            proceeding: None,
            number: self.number.clone(),
            court: self.court.clone(),
            stage: self.stage.clone(),
            parties: self.parties.clone(),
            event,
            date,
            title,
            hearing,
            original,
        })
    }
}

pub(super) fn parse(
    uid: u32,
    at: DateTime<Utc>,
    kind: &Subject,
    mut versions: Vec<Blocks>,
) -> Result<Letter> {
    let blocks = versions.pop().ok_or(FORMAT)?;
    let alternative = versions.first();
    if !(1..=512).contains(&blocks.len()) || alternative.is_some_and(|v| v.len() != blocks.len()) {
        return Err(BOUNDS);
    }
    let mut letter = Letter::default();
    if let Subject::Accepted(n) = kind {
        if blocks.len() != 1 || alternative.is_some_and(|v| *v != blocks) {
            return Err(DIFFERENT);
        }
        letter.filing = Some(filing(uid, at, n, &blocks[0]).ok_or(FORMAT)?);
        return Ok(letter);
    }
    let mut current = None;
    let mut row = 0;
    let mut empty = false;
    for (index, lines) in blocks.iter().enumerate() {
        let other = alternative.map(|v| &v[index]).unwrap_or(lines);
        let header = |block: &[String]| {
            block
                .first()
                .is_some_and(|s| s.starts_with(CASE) || s.starts_with(DOCUMENT))
        };
        if header(lines) || header(other) {
            if empty {
                return Err(BOUNDS);
            }
            let prefix = if matches!(kind, Subject::Act(_)) {
                DOCUMENT
            } else {
                CASE
            };
            current = case_block(lines, prefix);
            if lines != other || current.is_none() {
                current = None;
                letter.warnings.push(Warning {
                    number: None,
                    row: 0,
                    reason: if lines == other { COURT } else { DIFFERENT },
                });
            }
            empty = true;
            continue;
        }
        empty = false;
        row += 1;
        let Some(case) = &current else {
            if letter.warnings.is_empty() {
                return Err(BOUNDS);
            }
            continue;
        };
        let service = match kind {
            Subject::Digest => "Электронный страж",
            Subject::Act(n) if *n == case.number => "Мой арбитр",
            _ => return Err(FORMAT),
        };
        let record = if lines == other {
            case.notice(uid, at, service, lines)
        } else {
            Err(DIFFERENT)
        };
        match record {
            Ok(notice) => letter.notices.push(notice),
            Err(reason) => letter.warnings.push(Warning {
                number: Some(case.number.clone()),
                row,
                reason,
            }),
        }
    }
    if empty || matches!(kind, Subject::Act(_)) && row != 1 {
        return Err(BOUNDS);
    }
    Ok(letter)
}

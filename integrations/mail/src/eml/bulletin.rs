//! Один разбор реквизитов для текста и HTML. Пропуски остаются внутри
//! своего блока. Для принятия записи обе версии должны указывать одно и то же.
use super::{BOUNDS, FILE, FORMAT, GUARD, Original, Result, Subject, Warning, number};
use crate::{Change, Filing, Hearing, Notice, parse};
use chrono::{DateTime, Datelike, NaiveDate, NaiveDateTime, Utc};
use std::collections::BTreeMap;

const CASE: &str = "Новая информация по делу № ";
const DOCUMENT: &str = "Суд направил документ по делу № ";
const COURT: &str = "Проверьте номер дела, суд, инстанцию и стороны.";
const DATE: &str = "Проверьте дату судебного акта.";
const TIME: &str = "Проверьте дату, время и основание переноса заседания.";
const LINK: &str = "Проверьте адрес документа и его принадлежность записи.";

pub(super) struct Block {
    pub heading: bool,
    pub ambiguous: bool,
    pub lines: Vec<String>,
    pub rejected_captions: Vec<String>,
    pub rejected_fields: BTreeMap<usize, String>,
}

#[derive(Default)]
pub(super) struct Bulletin {
    pub rows: Vec<(usize, Notice)>,
    pub disputed: Vec<(Notice, &'static str)>,
    pub filing: Option<Filing>,
    pub warnings: Vec<Warning>,
}

fn case_details(lines: &[String]) -> bool {
    lines.iter().any(|s| {
        [
            "Новая информация по делу",
            "Суд направил документ",
            "Суд:",
            "Инстанция:",
            "Истец:",
            "Ответчик:",
            "Третье лицо:",
        ]
        .iter()
        .any(|prefix| s.starts_with(prefix))
    })
}

pub(super) fn attachment_name(line: &str) -> Option<&str> {
    let name = line.strip_prefix("Вложение: ")?;
    (field(name) && !name.contains('%') && parse::filename(name)).then_some(name)
}

impl Block {
    pub fn new(heading: bool) -> Self {
        Self {
            heading,
            ambiguous: false,
            lines: Vec::new(),
            rejected_captions: Vec::new(),
            rejected_fields: BTreeMap::new(),
        }
    }

    pub fn reject_link(&mut self, text: &str) -> String {
        self.ambiguous = true;
        // Заголовки дел и сведения об отмене важны для сверки.
        if record_field(text) {
            self.rejected_fields.insert(self.lines.len(), text.into());
            String::new()
        } else {
            text.to_owned()
        }
    }

    fn paragraph(lines: Vec<String>) -> Self {
        let mut block = Self::new(false);
        block.lines = lines;
        block.heading = block.boundary();
        block
    }

    // Обрывок реквизитов или строка без признаков акта закрывает прежнюю
    // группу даже внутри таблицы. Используем видимый текст до разбора ссылок.
    fn boundary(&self) -> bool {
        self.heading
            || case_details(&self.lines)
            || !self.lines.iter().any(|s| {
                s.starts_with("Скачать: ") || s.starts_with("Вложение: ") || s.contains(" от ")
            })
    }
}

pub(super) fn paragraphs(text: &str) -> Vec<Block> {
    let mut blocks = Vec::new();
    let mut lines = Vec::new();
    for line in text.lines().map(str::trim) {
        if (line.is_empty() || line.starts_with(CASE) || line.starts_with(DOCUMENT))
            && !lines.is_empty()
        {
            blocks.push(Block::paragraph(std::mem::take(&mut lines)));
        }
        if !line.is_empty() {
            lines.push(line.to_owned());
        }
    }
    if !lines.is_empty() {
        blocks.push(Block::paragraph(lines));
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
        service: service.clone(),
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
    if previous == next || !parse::transfer_title(title) {
        return None;
    }
    Some(Hearing::Transfer { previous, change })
}

fn record_field(text: &str) -> bool {
    [
        "Документ №",
        "Вложение:",
        "Скачать:",
        "Перенесено",
        "Заседание:",
    ]
    .iter()
    .any(|prefix| text.starts_with(prefix))
}

// Выделяем адрес из отдельного поля. Принадлежность ссылки делу
// и допустимость загрузки по-прежнему устанавливает pdf::link.
pub(super) fn download(line: &str) -> Option<(&str, &str)> {
    let url = line.strip_prefix("Скачать: ")?;
    if url.contains(['?', '#']) || url.chars().any(char::is_whitespace) {
        return None;
    }
    let path = url.strip_prefix("https://kad.arbitr.ru/PdfDocument/")?;
    let (card, tail) = path.split_once('/')?;
    let (event, file) = tail.split_once('/')?;
    if !parse::id(card) || !parse::id(event) {
        return None;
    }
    // Расширение и длину имени можно проверять только после декодирования.
    if file.is_empty() || file.contains(['/', '\\', ':']) {
        return None;
    }
    Some((event, url))
}

fn original(lines: &[String]) -> Result<(String, Original)> {
    match lines {
        [line] => {
            let (event, url) = download(line).ok_or(LINK)?;
            Ok((event.into(), Original::Link(url.into())))
        }
        [document, attachment] => {
            let id = document.strip_prefix("Документ № ").ok_or(LINK)?;
            let name = attachment_name(attachment).ok_or(FILE)?;
            if !parse::id(id) {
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
        if !field(kind) || !field(result) || result.contains(" от ") || record_field(result) {
            return Err(BOUNDS);
        }
        let title = format!("{kind} {result}");
        let (hearing, rest) = if let [line, tail @ ..] = rest
            && line.starts_with("Перенесено")
        {
            (Some(transfer(line, &title).ok_or(TIME)?), tail)
        } else if parse::transfer_title(&title) {
            return Err(TIME);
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
    blocks: &[Block],
) -> Result<Bulletin> {
    if !(1..=512).contains(&blocks.len()) {
        return Err(BOUNDS);
    }
    let mut letter = Bulletin::default();
    let (prefix, service) = match kind {
        Subject::Digest => (CASE, "Электронный страж"),
        Subject::Act(_) if blocks.len() == 2 => (DOCUMENT, "Мой арбитр"),
        Subject::Accepted(n) if blocks.len() == 1 => {
            letter.filing = Some(filing(uid, at, n, &blocks[0].lines).ok_or(FORMAT)?);
            return Ok(letter);
        }
        _ => return Err(FORMAT),
    };
    let mut current = None;
    let mut row = 0;
    for (index, block) in blocks.iter().enumerate() {
        if block.boundary() {
            // Реквизиты внутри строки таблицы обрывают прежнюю группу,
            // но не становятся основанием для выбора следующего дела.
            current = if block.heading && !block.ambiguous {
                case_block(&block.lines, prefix)
            } else {
                None
            };
            if current.is_none() || blocks.get(index + 1).is_none_or(Block::boundary) {
                letter.warnings.push(Warning {
                    number: current.as_ref().map(|c| c.number.clone()),
                    row: 0,
                    reason: COURT,
                });
            }
            continue;
        }
        row += 1;
        let Some(case) = &current else {
            if letter.warnings.is_empty() {
                letter.warnings.push(Warning {
                    number: None,
                    row,
                    reason: BOUNDS,
                });
            }
            continue;
        };
        if let Subject::Act(n) = kind
            && *n != case.number
        {
            return Err(FORMAT);
        }
        match case.notice(uid, at, service, &block.lines) {
            Ok(notice) if block.ambiguous => letter.disputed.push((notice, LINK)),
            Ok(notice) => letter.rows.push((row, notice)),
            Err(reason) => letter.warnings.push(Warning {
                number: Some(case.number.clone()),
                row,
                reason,
            }),
        }
    }
    Ok(letter)
}

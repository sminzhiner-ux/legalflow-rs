//! Имя PDF связывает ровно одну запись с одной частью MIME.
//! Для повтора запоминаем контрольную сумму исходной части письма.
use super::{FILE, Letter, MIME, Opened, Original, Result, Warning, bulletin};
use mail_parser::{Message, MessagePart};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

fn pdfs<'m>(message: &'m Message<'_>) -> impl Iterator<Item = MessagePart<'m>> {
    message
        .parts()
        .filter(|part| part.is_content_type("application", "pdf"))
}

// Только для запрета неоднозначной привязки. В повреждённой записи имя
// может быть разорвано переводом строки или невидимым разделителем.
fn compact(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_alphanumeric() || c.is_ascii_graphic())
        .flat_map(char::to_lowercase)
        .collect()
}

fn visible_name(name: &str) -> String {
    name.split_whitespace()
        .map(compact)
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

// Принимаем только точные объявления. Остальной текст может запретить
// выбор файла, но не назвать дело, акт или вложение. За границу блока
// не переходим. Имя в ссылке КАД не относится к частям MIME.
fn mentions(blocks: &[bulletin::Block]) -> (BTreeMap<String, usize>, String) {
    let mut names = BTreeMap::new();
    let mut fragments = String::new();
    for block in blocks {
        for (index, line) in block.lines.iter().enumerate() {
            if let Some(rejected) = block.rejected_fields.get(&index) {
                fragments.push_str(&compact(rejected));
            } else if let Some(name) = bulletin::attachment_name(line) {
                *names.entry(visible_name(name)).or_default() += 1;
                fragments.push('\n');
            } else if bulletin::download(line).is_some() {
                fragments.push('\n');
            } else {
                fragments.push_str(&compact(line));
            }
        }
        fragments.push('\n');
        for caption in &block.rejected_captions {
            fragments.push_str(&compact(caption));
            fragments.push('\n');
        }
    }
    (names, fragments)
}

type Files<'m> = BTreeMap<String, Option<MessagePart<'m>>>;

fn index<'m>(message: &'m Message<'_>) -> Files<'m> {
    let mut files = BTreeMap::new();
    for part in pdfs(message) {
        let Some(name) = part.attachment_name() else {
            continue;
        };
        // Если filename и name расходятся, ни одно из двух имён
        // не может служить уникальной ссылкой из текста письма.
        if let Some(other) = part.content_type().and_then(|c| c.attribute("name"))
            && other != name
        {
            files.insert(visible_name(name), None);
            files.insert(visible_name(other), None);
            continue;
        }
        files
            .entry(visible_name(name))
            .and_modify(|file| *file = None)
            .or_insert(Some(part));
    }
    files
}

fn exact<'m>(files: &Files<'m>, name: &str) -> Option<MessagePart<'m>> {
    files
        .get(&visible_name(name))
        .copied()
        .flatten()
        .filter(|p| p.attachment_name() == Some(name))
}

pub(super) fn associate(
    message: &Message<'_>,
    blocks: &[bulletin::Block],
    parsed: bulletin::Bulletin,
) -> Letter {
    let mut letter = Letter {
        notices: Vec::new(),
        disputed: parsed.disputed,
        warnings: parsed.warnings,
        filing: parsed.filing,
    };
    let (names, fragments) = mentions(blocks);
    let mut events = BTreeMap::new();
    let mut conflicts = BTreeSet::new();
    for (_, notice) in &parsed.rows {
        let key = (notice.number.clone(), notice.event.clone());
        if let Some(other) = events.insert(key.clone(), notice)
            && other != notice
        {
            conflicts.insert(key);
        }
    }
    let files = index(message);
    let mut listed = BTreeSet::new();
    for (row, mut notice) in parsed.rows {
        let key = (notice.number.clone(), notice.event.clone());
        if conflicts.contains(&key) {
            letter
                .disputed
                .push((notice, "Одному номеру документа соответствуют разные акты."));
            continue;
        }
        if !listed.insert(key) {
            continue;
        }
        let Original::Attachment(name) = &notice.original else {
            letter.notices.push(notice);
            continue;
        };
        if names.get(&visible_name(name)) == Some(&1)
            && let Some(part) = exact(&files, name)
            && !fragments.contains(&compact(name))
        {
            notice.original = Original::Embedded {
                name: name.clone(),
                sha256: format!("{:x}", Sha256::digest(part.raw())),
            };
            letter.notices.push(notice);
            continue;
        }
        letter.warnings.push(Warning {
            number: Some(notice.number.clone()),
            row,
            reason: FILE,
        });
    }
    let absent = |name: &str| !names.contains_key(&visible_name(name));
    if pdfs(message).any(|p| p.attachment_name().is_none_or(absent)) {
        letter.warnings.push(Warning {
            number: None,
            row: 0,
            reason: FILE,
        });
    }
    letter
}

impl Opened {
    pub fn attachment(&self, name: &str) -> Result<Vec<u8>> {
        let part = exact(&index(&self.message), name).ok_or(FILE)?;
        let (bytes, errors) = part.decoded_checked();
        if errors.is_empty() && bytes.len() <= 32 * 1024 * 1024 {
            Ok(bytes.into_owned())
        } else {
            Err(MIME)
        }
    }
}

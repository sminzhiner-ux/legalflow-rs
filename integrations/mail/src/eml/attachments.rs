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

// Разметка письма может менять число видимых пробелов. Это только ключ
// проверки неоднозначности. С частью MIME сравниваем исходное имя целиком.
fn visible_name(name: &str) -> String {
    name.split_whitespace().collect::<Vec<_>>().join(" ")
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
    // Считаем упоминания и в строках, отправленных на сверку. Иначе
    // принадлежность файла может казаться однозначной из-за ошибки в дате.
    let mut names = BTreeMap::new();
    for name in blocks.iter().flat_map(bulletin::Block::attachment_names) {
        *names.entry(visible_name(name)).or_insert(0) += 1;
    }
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

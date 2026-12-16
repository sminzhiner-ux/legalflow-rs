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

pub(super) fn associate(
    message: &Message<'_>,
    blocks: &[bulletin::Block],
    parsed: bulletin::Bulletin,
) -> Letter {
    let mut letter = Letter {
        notices: Vec::new(),
        warnings: parsed.warnings,
        filing: parsed.filing,
    };
    // Считаем упоминания и в строках, отправленных на сверку. Иначе
    // принадлежность файла может казаться однозначной из-за ошибки в дате.
    let mut names = BTreeMap::new();
    for line in blocks.iter().flat_map(|b| &b.lines) {
        if let Some(name) = line.strip_prefix("Вложение: ") {
            *names.entry(name).or_insert(0) += 1;
        }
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
    let mut listed = BTreeSet::new();
    for (row, mut notice) in parsed.rows {
        let key = (notice.number.clone(), notice.event.clone());
        if conflicts.contains(&key) {
            letter.warnings.push(Warning {
                number: Some(notice.number.clone()),
                row,
                reason: "Одному номеру документа соответствуют разные акты.",
            });
            continue;
        }
        if !listed.insert(key) {
            continue;
        }
        let Original::Attachment(name) = &notice.original else {
            letter.notices.push(notice);
            continue;
        };
        let mut matches = pdfs(message).filter(|p| p.attachment_name() == Some(name.as_str()));
        if names.get(name.as_str()) == Some(&1)
            && let Some(part) = matches.next()
            && matches.next().is_none()
            && part
                .content_type()
                .and_then(|c| c.attribute("name"))
                .is_none_or(|n| n == name)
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
    if pdfs(message).any(|p| p.attachment_name().is_none_or(|n| !names.contains_key(n))) {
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
        let part = pdfs(&self.message)
            .find(|p| p.attachment_name() == Some(name))
            .ok_or(FILE)?;
        let (bytes, errors) = part.decoded_checked();
        if errors.is_empty() && bytes.len() <= 32 * 1024 * 1024 {
            Ok(bytes.into_owned())
        } else {
            Err(MIME)
        }
    }
}

//! Заголовки читаем отдельно. Только после проверки получаем целое письмо.
//! Вложения декодируем по запросу загрузчика, не по порядку частей MIME.
mod bulletin;
mod html;

use super::{AUTH, DIGEST, GUARD, Letter, Original, Result, UNAVAILABLE, Warning};
use chrono::{DateTime, Utc};
use mail_parser::{Message, MessageParser, MessagePart};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::fs::File;
use std::io::Read;
use std::path::Path;

const MIME: &str = "Проверьте структуру и кодировку письма.";
const FORMAT: &str = "Формат уведомления пока не поддерживается.";
const BOUNDS: &str = "Неясны границы дел или событий в сводке.";
const FILE: &str = "Проверьте, к какому акту относится вложение.";
const LIMIT: u64 = 64 * 1024 * 1024;

pub(super) struct Opened {
    pub letter: Letter,
    message: Message<'static>,
}

enum Subject {
    Digest,
    Act(String),
    Accepted(String),
}

fn number(value: &str) -> bool {
    value.len() <= 64
        && value.contains('/')
        && value
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '-' | '/'))
}

fn identify(header: &Message<'_>) -> Result<Subject> {
    let fields = header.headers();
    if header.root_part().has_problems()
        || fields.all("From").count() != 1
        || fields.all("Subject").count() != 1
        || fields.get("Sender").is_some()
        || fields.get("Resent-From").is_some()
    {
        return Err(AUTH);
    }
    let from = header.from().ok_or(AUTH)?;
    let address = from.first().ok_or(AUTH)?;
    let raw = fields.get("From").ok_or(AUTH)?.raw_value().trim_ascii();
    if from.has_groups()
        || from.mailboxes().count() != 1
        || address.address() != Some(GUARD)
        || !(raw == GUARD.as_bytes() || raw.ends_with(b"<guard@arbitr.ru>"))
    {
        return Err(AUTH);
    }
    let subject = header.subject().ok_or(AUTH)?;
    let (name, kind) = if subject == DIGEST {
        ("Электронный страж", Subject::Digest)
    } else if let Some(n) = subject.strip_prefix("Мой арбитр - документы приняты по делу № ")
    {
        ("Мой арбитр", Subject::Accepted(n.into()))
    } else if let Some(n) = subject.strip_prefix("Мой арбитр - судебный акт ") {
        ("Мой арбитр", Subject::Act(n.into()))
    } else {
        return Err(FORMAT);
    };
    if address.name().is_some_and(|s| s != name) {
        return Err(AUTH);
    }
    match &kind {
        Subject::Act(n) | Subject::Accepted(n) if !number(n) => Err(AUTH),
        _ => Ok(kind),
    }
}

// Не читаем начало текста в буфер даже для проверки заголовков.
fn headers(file: &mut File) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let mut byte = [0];
    while bytes.len() < 64 * 1024 {
        if file.read(&mut byte).map_err(|_| UNAVAILABLE)? == 0 {
            return Err(MIME);
        }
        bytes.push(byte[0]);
        if bytes.ends_with(b"\n\n") || bytes.ends_with(b"\r\n\r\n") {
            return Ok(bytes);
        }
    }
    Err(MIME)
}

pub(super) fn open(
    path: &Path,
    uid: u32,
    at: DateTime<Utc>,
    log: &mut Vec<String>,
) -> Result<Opened> {
    let meta = path.symlink_metadata().map_err(|_| UNAVAILABLE)?;
    if !meta.is_file() || meta.len() > LIMIT {
        return Err(UNAVAILABLE);
    }
    let parser = MessageParser::new()
        .max_depth(4)
        .max_parts(64)
        .max_headers(128)
        .max_header_size(64 * 1024)
        .max_encoded_nesting(0);
    log.push(format!("HEADERS {uid}"));
    let mut file = File::open(path).map_err(|_| UNAVAILABLE)?;
    let mut data = headers(&mut file)?;
    let subject = identify(&parser.parse_headers(&data).ok_or(AUTH)?)?;
    log.push(format!("BODY {uid}"));
    file.take(LIMIT + 1 - data.len() as u64)
        .read_to_end(&mut data)
        .map_err(|_| UNAVAILABLE)?;
    if data.len() as u64 != meta.len() {
        return Err(UNAVAILABLE);
    }
    let message = parser.parse_owned(data).ok_or(MIME)?;
    let mut letter = parse(&message, &subject, uid, at)?;
    associate(&message, &mut letter);
    Ok(Opened { message, letter })
}

fn check_structure(part: MessagePart<'_>) -> Result<()> {
    let fields = part.headers();
    if part.has_problems()
        || fields.all("Content-Type").count() != 1
        || fields.all("Content-Transfer-Encoding").count() > 1
        || fields.all("Content-Disposition").count() > 1
    {
        return Err(MIME);
    }
    for field in [part.content_type(), part.content_disposition()]
        .into_iter()
        .flatten()
    {
        let mut names = BTreeSet::new();
        if field.attributes().any(|(key, _)| !names.insert(key)) {
            return Err(MIME);
        }
    }
    Ok(())
}

fn parse(message: &Message<'_>, kind: &Subject, uid: u32, at: DateTime<Utc>) -> Result<Letter> {
    for part in message.parts() {
        check_structure(part)?;
    }
    let root = message.root_part();
    let body = if root.is_content_type("multipart", "mixed") {
        let mut parts = root.children();
        let body = parts.next().ok_or(MIME)?;
        for part in parts {
            if !part.is_content_type("application", "pdf")
                || !part
                    .content_disposition()
                    .is_some_and(|d| d.is_attachment())
            {
                return Err(FORMAT);
            }
        }
        body
    } else {
        root
    };
    let variants = if body.is_content_type("multipart", "alternative") {
        body.children().collect::<Vec<_>>()
    } else {
        vec![body]
    };
    if !(1..=2).contains(&variants.len()) {
        return Err(MIME);
    }
    let mut types = BTreeSet::new();
    let mut versions = Vec::new();
    for part in variants {
        let markup = part.is_content_type("text", "html");
        if !markup && !part.is_content_type("text", "plain")
            || !types.insert(markup)
            || part.attachment_name().is_some()
            || part.content_disposition().is_some_and(|d| !d.is_inline())
            || part.raw_body().len() > 1024 * 1024
        {
            return Err(FORMAT);
        }
        let (text, errors) = part.text_checked().ok_or(MIME)?;
        if !errors.is_empty() || text.contains('\u{fffd}') {
            return Err(MIME);
        }
        let blocks = if markup {
            html::blocks(&text).ok_or(BOUNDS)?
        } else {
            bulletin::paragraphs(&text)
        };
        versions.push(blocks);
    }
    bulletin::parse(uid, at, kind, versions)
}

fn pdfs<'m>(message: &'m Message<'_>) -> impl Iterator<Item = MessagePart<'m>> {
    message
        .parts()
        .filter(|part| part.is_content_type("application", "pdf"))
}

fn associate(message: &Message<'_>, letter: &mut Letter) {
    let mut repeated = BTreeSet::new();
    let mut names = BTreeSet::new();
    for notice in &letter.notices {
        if let Original::Attachment(name) = &notice.original
            && !names.insert(name.clone())
        {
            repeated.insert(name.clone());
        }
    }
    let mut row = 0;
    letter.notices.retain_mut(|notice| {
        row += 1;
        let Original::Attachment(name) = &notice.original else {
            return true;
        };
        let mut matches = pdfs(message).filter(|p| p.attachment_name() == Some(name.as_str()));
        if !repeated.contains(name)
            && let Some(part) = matches.next()
            && matches.next().is_none()
            && part
                .content_type()
                .and_then(|c| c.attribute("name"))
                .is_none_or(|n| n == name)
        {
            notice.original = Original::Embedded {
                name: name.clone(),
                sha256: format!("{:x}", Sha256::digest(part.raw_body())),
            };
            return true;
        }
        letter.warnings.push(Warning {
            number: Some(notice.number.clone()),
            row,
            reason: FILE,
        });
        false
    });
    if pdfs(message).any(|p| p.attachment_name().is_none_or(|n| !names.contains(n))) {
        letter.warnings.push(Warning {
            number: None,
            row: 0,
            reason: FILE,
        });
    }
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

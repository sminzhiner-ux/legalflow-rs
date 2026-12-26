//! Заголовки читаем отдельно. Только после проверки получаем целое письмо.
//! Вложения декодируем по запросу загрузчика, не по порядку частей MIME.
mod attachments;
mod bulletin;
mod html;

use super::{AUTH, DIGEST, GUARD, Letter, Original, Result, UNAVAILABLE, Warning};
use chrono::{DateTime, Utc};
use mail_parser::{Message, MessageParser, MessagePart};
use std::collections::BTreeSet;
use std::fs::File;
use std::io::Read;
use std::path::Path;

const MIME: &str = "Проверьте структуру и кодировку письма.";
const FORMAT: &str = "Формат уведомления пока не поддерживается.";
const BOUNDS: &str = "Неясны границы дел или событий в сводке.";
const DIFFERENT: &str = "Текстовая и HTML-версии письма расходятся.";
const FILE: &str = "Проверьте, к какому акту относится вложение.";
const LIMIT: u64 = 64 * 1024 * 1024;

pub(super) struct Opened {
    pub letter: Letter,
    message: Message<'static>,
}

pub(super) enum Subject {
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
    let root = header.root_part();
    check_structure(root)?;
    if !root.is_content_type("text", "plain")
        && !root.is_content_type("text", "html")
        && !root.is_content_type("multipart", "alternative")
        && !root.is_content_type("multipart", "mixed")
    {
        return Err(FORMAT);
    }
    let fields = header.headers();
    if fields.all("From").count() != 1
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
fn headers(file: &mut impl Read) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let mut byte = [0];
    let mut blank = true;
    while bytes.len() < 64 * 1024 {
        if file.read(&mut byte).map_err(|_| UNAVAILABLE)? == 0 {
            return Err(MIME);
        }
        if bytes.last() == Some(&b'\r') && byte[0] != b'\n' {
            return Err(MIME);
        }
        bytes.push(byte[0]);
        match byte[0] {
            b'\n' if blank => return Ok(bytes),
            b'\n' => blank = true,
            b'\r' => {}
            _ => blank = false,
        }
    }
    Err(MIME)
}

#[test]
fn header_filter_never_reads_past_the_blank_line() {
    for end in ["\n\n", "\r\n\r\n", "\n\r\n", "\r\n\n"] {
        let raw = format!("Subject: Other{end}private text\n\n");
        let mut unread = raw.as_bytes();
        let _ = headers(&mut unread);
        assert_eq!(unread, b"private text\n\n");
    }
}

fn parser() -> MessageParser {
    MessageParser::new()
        .max_depth(4)
        .max_parts(64)
        .max_headers(128)
        .max_header_size(64 * 1024)
        .max_encoded_nesting(0)
}

pub(super) fn verified(mut data: &[u8], authserv: &str) -> Result<Subject> {
    let head = headers(&mut data)?;
    let message = parser().parse_headers(&head).ok_or(AUTH)?;
    let fields = message.headers();
    let key = "Authentication-Results";
    if !data.is_empty()
        || fields.all(key).count() != 1
        || !super::imap::signed(fields.get(key).ok_or(AUTH)?.raw_value(), authserv)
    {
        return Err(AUTH);
    }
    identify(&message)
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
    log.push(format!("HEADERS {uid}"));
    let mut file = File::open(path).map_err(|_| UNAVAILABLE)?;
    let mut data = headers(&mut file)?;
    let subject = identify(&parser().parse_headers(&data).ok_or(AUTH)?)?;
    log.push(format!("BODY {uid}"));
    file.take(LIMIT + 1 - data.len() as u64)
        .read_to_end(&mut data)
        .map_err(|_| UNAVAILABLE)?;
    if data.len() as u64 != meta.len() {
        return Err(UNAVAILABLE);
    }
    decode(data, uid, at, &subject)
}

pub(super) fn decode(
    data: Vec<u8>,
    uid: u32,
    at: DateTime<Utc>,
    subject: &Subject,
) -> Result<Opened> {
    let message = parser().parse_owned(data).ok_or(MIME)?;
    let letter = parse(&message, subject, uid, at)?;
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
    // Вложенный контейнер не заменяет основное сообщение. Для корня
    // это проверяется ещё до запроса тела письма.
    if !part.is_content_type("application", "pdf")
        && (part.attachment_name().is_some()
            || fields.get("Content-Disposition").is_some()
                && !part.content_disposition().is_some_and(|d| d.is_inline()))
    {
        return Err(FORMAT);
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
    let mut result = None;
    for part in variants {
        let markup = part.is_content_type("text", "html");
        if !markup && !part.is_content_type("text", "plain")
            || !types.insert(markup)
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
        let parsed = bulletin::parse(uid, at, kind, &blocks)?;
        let letter = attachments::associate(message, &blocks, parsed);
        result = Some(match result {
            None => letter,
            Some(first) => reconcile(first, letter)?,
        });
    }
    result.ok_or(FORMAT)
}

// Сравниваем записи со всеми реквизитами, независимо от места в сводке.
// Нельзя дополнить одну версию фрагментом другой.
fn reconcile(mut a: Letter, b: Letter) -> Result<Letter> {
    if a.filing != b.filing {
        return Err(DIFFERENT);
    }
    for item in b.disputed {
        if !a.disputed.contains(&item) {
            a.disputed.push(item);
        }
    }
    let mut disputed = BTreeSet::new();
    for (version, other) in [(&a.notices, &b.notices), (&b.notices, &a.notices)] {
        for n in version.iter().filter(|n| !other.contains(n)) {
            if n.hearing.is_some() || n.cancellation() {
                // Несогласованная запись не становится событием. Сведения
                // о переносе или возможной отмене нужны для сверки календаря.
                a.disputed.push((n.clone(), DIFFERENT));
            } else {
                disputed.insert(n.number.clone());
            }
        }
    }
    a.notices.retain(|notice| b.notices.contains(notice));
    for warning in b.warnings {
        if !a.warnings.contains(&warning) {
            a.warnings.push(warning);
        }
    }
    for number in disputed {
        a.warnings.push(Warning {
            number: Some(number),
            row: 0,
            reason: DIFFERENT,
        });
    }
    Ok(a)
}

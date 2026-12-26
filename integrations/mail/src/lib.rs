//! Судебный ящик. Проверку подписи подтверждает доверенный приёмник.
mod digest;
mod eml;
mod imap;
mod parse;

use chrono::{DateTime, NaiveDate, NaiveDateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

const GUARD: &str = "guard@arbitr.ru";
const DIGEST: &str = "Обновления в картотеке арбитражных дел";
pub const UNAVAILABLE: &str = "Не удалось прочитать учебную почту.";
const AUTH: &str = "Проверьте отправителя, подпись и заголовки судебного письма.";
const FORMAT: &str = "Проверьте вид акта, сведения о заседании и адрес документа.";
type Result<T> = std::result::Result<T, &'static str>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    uid: u32,
    from: String,
    dkim: Option<String>,
    received_at: DateTime<Utc>,
}

#[derive(Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct Notice {
    pub uid: u32,
    pub sender: String,
    pub service: String,
    pub received_at: DateTime<Utc>,
    pub number: String,
    pub court: String,
    pub stage: String,
    pub parties: Vec<(String, String)>,
    pub proceeding: Option<String>,
    pub event: String,
    pub date: NaiveDate,
    pub title: String,
    pub hearing: Option<Hearing>,
    pub original: Original,
}

#[derive(Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(untagged)]
pub enum Hearing {
    // Прежний учебный ящик с заранее подготовленной привязкой.
    Known {
        session: String,
        order: u32,
        change: Change,
    },
    // Из целого письма известны только реквизиты переноса.
    Transfer {
        previous: NaiveDateTime,
        change: Change,
    },
}

#[derive(Clone, Deserialize, Serialize, PartialEq, Eq)]
pub enum Change {
    Scheduled(NaiveDateTime, String, Option<String>),
    Cancelled,
    Unclear,
}

#[derive(Clone, Deserialize, Serialize, PartialEq, Eq)]
pub enum Original {
    Attachment(String),
    Embedded { name: String, sha256: String },
    Link(String),
}

#[derive(Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct Filing {
    pub uid: u32,
    pub service: String,
    pub received_at: DateTime<Utc>,
    pub number: String,
    pub court: String,
    pub submission: String,
    pub document: String,
    pub applicant: String,
    pub date: NaiveDate,
    pub status: String,
}

#[derive(PartialEq, Eq)]
pub struct Warning {
    pub number: Option<String>,
    pub row: usize,
    pub reason: &'static str,
}

#[derive(Default, PartialEq, Eq)]
pub struct Letter {
    pub notices: Vec<Notice>,
    // Эти строки нужны только для проверки прежнего приглашения.
    // Оригиналы из них получать нельзя.
    pub disputed: Vec<(Notice, &'static str)>,
    pub filing: Option<Filing>,
    pub warnings: Vec<Warning>,
}

pub struct Mailbox {
    root: PathBuf,
    client: Option<imap::Client>,
    candidates: Vec<Envelope>,
    pending_search: Option<DateTime<Utc>>,
    pub log: Vec<String>,
}

fn read(path: &Path, limit: u64) -> Result<Vec<u8>> {
    let metadata = path.symlink_metadata().map_err(|_| UNAVAILABLE)?;
    if !metadata.is_file() || metadata.len() > limit {
        return Err(UNAVAILABLE);
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .and_then(|f| f.take(limit + 1).read_to_end(&mut bytes))
        .map_err(|_| UNAVAILABLE)?;
    if bytes.len() as u64 > limit {
        return Err(UNAVAILABLE);
    }
    Ok(bytes)
}

// Ответ учебного сервера содержит только конверты. Операций записи нет.
fn search(root: &Path, at: DateTime<Utc>) -> Result<Vec<Envelope>> {
    let bytes = read(&root.join("inbox.json"), 4 * 1024 * 1024)?;
    let mut rows: Vec<Envelope> = serde_json::from_slice(&bytes).map_err(|_| UNAVAILABLE)?;
    let mut seen = BTreeSet::new();
    if rows.iter().any(|r| r.uid == 0 || !seen.insert(r.uid)) {
        return Err(UNAVAILABLE);
    }
    rows.retain(|r| r.received_at <= at && r.from == GUARD);
    rows.sort_by_key(|r| (r.received_at, r.uid));
    Ok(rows)
}

impl Mailbox {
    pub fn directory(&self) -> &Path {
        &self.root
    }

    pub fn examine(dir: &Path, at: DateTime<Utc>) -> Result<Self> {
        let mut mailbox = Self::retry(dir, at)?;
        mailbox.search()?;
        Ok(mailbox)
    }

    pub fn retry(dir: &Path, at: DateTime<Utc>) -> Result<Self> {
        Ok(Self {
            client: None,
            candidates: Vec::new(),
            pending_search: Some(at),
            root: dir.canonicalize().map_err(|_| UNAVAILABLE)?,
            log: Vec::new(),
        })
    }

    pub fn imap(dir: &Path, settings: &Path, at: DateTime<Utc>) -> Result<Self> {
        let mut mailbox = Self::retry(dir, at)?;
        mailbox.client = Some(imap::Client::connect(settings, at)?);
        mailbox.pending_search = None;
        mailbox.log.extend(["EXAMINE".into(), "UID SEARCH".into()]);
        Ok(mailbox)
    }

    pub fn stamp(&self) -> &str {
        self.client.as_ref().map_or("demo", |c| &c.stamp)
    }

    fn search(&mut self) -> Result<()> {
        if let Some(at) = self.pending_search {
            self.log.push("EXAMINE".into());
            self.log.push(format!("SEARCH FROM {GUARD}"));
            self.candidates = search(&self.root, at)?;
            self.pending_search = None;
        }
        Ok(())
    }

    pub fn candidates(&self) -> Vec<u32> {
        if let Some(client) = &self.client {
            return client.ids.clone();
        }
        self.candidates.iter().map(|row| row.uid).collect()
    }

    fn text(&mut self, uid: u32, kind: &str, extension: &str) -> Result<String> {
        self.log.push(format!("{kind} {uid}"));
        let path = self.root.join(format!("{uid}.{extension}"));
        String::from_utf8(read(&path, 64 * 1024)?).map_err(|_| FORMAT)
    }

    fn authenticated(&mut self, uid: u32) -> Result<DateTime<Utc>> {
        self.search()?;
        let row = self
            .candidates
            .iter()
            .find(|r| r.uid == uid)
            .ok_or(UNAVAILABLE)?;
        if row.dkim.as_deref() != Some("arbitr.ru") {
            return Err(AUTH);
        }
        Ok(row.received_at)
    }

    pub fn letter(&mut self, uid: u32) -> Result<Letter> {
        if let Some(client) = &mut self.client {
            return Ok(client.open(uid, &mut self.log)?.letter);
        }
        let at = self.authenticated(uid)?;
        let path = self.root.join(format!("{uid}.eml"));
        match path.symlink_metadata() {
            Ok(_) => Ok(eml::open(&path, uid, at, &mut self.log)?.letter),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Letter {
                notices: self.separate(uid, at)?,
                ..Letter::default()
            }),
            Err(_) => Err(UNAVAILABLE),
        }
    }

    fn separate(&mut self, uid: u32, received_at: DateTime<Utc>) -> Result<Vec<Notice>> {
        let headers = self.text(uid, "HEADERS", "headers")?;
        let mut lines = headers.lines();
        let from = lines.next().and_then(|s| s.strip_prefix("From: "));
        let subject = lines
            .next()
            .and_then(|s| s.strip_prefix("Subject: "))
            .ok_or(AUTH)?;
        let (name, number) = if subject == DIGEST {
            ("Электронный страж", None)
        } else if let Some(n) = subject.strip_prefix("Электронный страж - ") {
            ("Электронный страж", Some(n))
        } else if let Some(n) = subject.strip_prefix("Мой арбитр - судебный акт ")
        {
            ("Мой арбитр", Some(n))
        } else {
            return Err("Проверьте вид уведомления. Судебный акт не установлен.");
        };
        let full = format!("{name} <{GUARD}>");
        if from != Some(GUARD) && from != Some(full.as_str()) {
            return Err(AUTH);
        }
        let Some(number) = number else {
            if lines.next() != Some("Content-Type: text/html; charset=utf-8")
                || lines.next() != Some("Content-Transfer-Encoding: 8bit")
                || lines.next().is_some()
            {
                return Err(AUTH);
            }
            let body = self.text(uid, "BODY", "txt")?;
            return digest::parse(uid, received_at, &body).ok_or(FORMAT);
        };
        if !number.contains('/')
            || !number
                .chars()
                .all(|c| c.is_alphanumeric() || c == '-' || c == '/')
            || lines.next() != Some("Content-Type: text/plain; charset=utf-8")
            || lines.next().is_some()
        {
            return Err(AUTH);
        }
        let body = self.text(uid, "BODY", "txt")?;
        let notice = parse::notice(uid, name, received_at, number, &body).ok_or(FORMAT)?;
        Ok(vec![notice])
    }

    /// При занятой очереди отличаем ожидающее вложение от отсутствующего
    /// в учебном ящике. Перед чтением всё равно проверяем само письмо.
    pub fn attachment_present(&self, notice: &Notice) -> bool {
        if let Some(client) = &self.client {
            return matches!(notice.original, Original::Embedded { .. })
                && client.ids.binary_search(&notice.uid).is_ok();
        }
        let ext = match notice.original {
            Original::Attachment(_) => "pdf",
            Original::Embedded { .. } => "eml",
            Original::Link(_) => return false,
        };
        self.root
            .join(format!("{}.{ext}", notice.uid))
            .symlink_metadata()
            .is_ok_and(|m| m.is_file())
    }

    pub fn attachment(&mut self, expected: &Notice) -> Result<Vec<u8>> {
        let uid = expected.uid;
        if let Original::Embedded { name, .. } = &expected.original {
            let mail = if let Some(client) = &mut self.client {
                client.open(uid, &mut self.log)?
            } else {
                let at = self.authenticated(uid)?;
                let path = self.root.join(format!("{uid}.eml"));
                eml::open(&path, uid, at, &mut self.log)?
            };
            if !mail.letter.notices.contains(expected) {
                return Err(AUTH);
            }
            self.log.push(format!("ATTACHMENT {uid}"));
            return mail.attachment(name);
        }
        if self.client.is_some()
            || !matches!(expected.original, Original::Attachment(_))
            || self.letter(uid)?.notices.as_slice() != std::slice::from_ref(expected)
        {
            return Err(AUTH);
        }
        self.log.push(format!("ATTACHMENT {uid}"));
        read(&self.root.join(format!("{uid}.pdf")), 32 * 1024 * 1024)
    }
}

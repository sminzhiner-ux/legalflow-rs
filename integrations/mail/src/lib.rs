//! Учебный ящик. Данные о проверенной подписи даёт сервер отдельно от письма.
mod parse;

use chrono::{DateTime, NaiveDate, NaiveDateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

const GUARD: &str = "guard@arbitr.ru";
const MY: &str = "notice@my.arbitr.ru";
pub const UNAVAILABLE: &str = "Не удалось прочитать учебную почту.";
const AUTH: &str = "Проверьте отправителя, подпись и заголовки судебного письма.";
const FORMAT: &str = "Проверьте формат уведомления и адрес документа.";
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
    pub received_at: DateTime<Utc>,
    pub number: String,
    pub court: String,
    pub stage: String,
    pub parties: Vec<(String, String)>,
    pub proceeding: String,
    pub event: String,
    pub date: NaiveDate,
    pub title: String,
    pub hearing: Option<Hearing>,
    pub original: Original,
}

#[derive(Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct Hearing {
    pub session: String,
    pub order: u32,
    pub change: Change,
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
    Link(String),
}

pub struct Mailbox {
    root: PathBuf,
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
    rows.retain(|r| r.received_at <= at && matches!(r.from.as_str(), GUARD | MY));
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
            candidates: Vec::new(),
            pending_search: Some(at),
            root: dir.canonicalize().map_err(|_| UNAVAILABLE)?,
            log: Vec::new(),
        })
    }

    fn search(&mut self) -> Result<()> {
        if let Some(at) = self.pending_search {
            self.log.push("EXAMINE".into());
            self.log.push(format!("SEARCH FROM {GUARD} OR FROM {MY}"));
            self.candidates = search(&self.root, at)?;
            self.pending_search = None;
        }
        Ok(())
    }

    pub fn candidates(&self) -> Vec<u32> {
        self.candidates.iter().map(|row| row.uid).collect()
    }

    fn text(&mut self, uid: u32, kind: &str, extension: &str) -> Result<String> {
        self.log.push(format!("{kind} {uid}"));
        let path = self.root.join(format!("{uid}.{extension}"));
        String::from_utf8(read(&path, 64 * 1024)?).map_err(|_| FORMAT)
    }

    pub fn notice(&mut self, uid: u32) -> Result<Notice> {
        self.search()?;
        let row = self
            .candidates
            .iter()
            .find(|r| r.uid == uid)
            .ok_or(UNAVAILABLE)?;
        let (domain, prefix) = match row.from.as_str() {
            GUARD => ("arbitr.ru", "Subject: Электронный страж - "),
            MY => ("my.arbitr.ru", "Subject: Мой арбитр - судебный акт "),
            _ => return Err(AUTH),
        };
        if row.dkim.as_deref() != Some(domain) {
            return Err(AUTH);
        }
        let sender = row.from.clone();
        let received_at = row.received_at;
        let headers = self.text(uid, "HEADERS", "headers")?;
        let mut lines = headers.lines();
        if lines.next().and_then(|s| s.strip_prefix("From: ")) != Some(&sender) {
            return Err(AUTH);
        }
        let number = lines
            .next()
            .and_then(|s| s.strip_prefix(prefix))
            .ok_or(AUTH)?;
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
        parse::notice(uid, sender, received_at, number, &body).ok_or(FORMAT)
    }

    pub fn attachment(&mut self, expected: &Notice) -> Result<Vec<u8>> {
        let uid = expected.uid;
        if !matches!(expected.original, Original::Attachment(_)) || self.notice(uid)? != *expected {
            return Err(AUTH);
        }
        self.log.push(format!("ATTACHMENT {uid}"));
        read(&self.root.join(format!("{uid}.pdf")), 32 * 1024 * 1024)
    }
}

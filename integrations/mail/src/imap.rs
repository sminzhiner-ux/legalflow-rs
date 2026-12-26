//! Сеанс IMAP живёт один опрос. Сначала запрашиваем только заголовки.
//! До проверки доверенного результата DKIM и типа уведомления тело недоступно.
use super::{Result, UNAVAILABLE, eml, read};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Stdio};

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    host: String,
    port: u16,
    user: String,
    password: String,
    authserv_id: String,
    strips_inbound_results: bool,
    ca_pem: Option<String>,
}

pub(super) struct Client {
    child: Child,
    output: BufReader<ChildStdout>,
    authserv: String,
    pub stamp: String,
    pub ids: Vec<u32>,
    at: DateTime<Utc>,
    broken: bool,
}

impl Drop for Client {
    fn drop(&mut self) {
        // Закрытие соединения с EXAMINE не меняет папку и флаги.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Client {
    pub fn connect(path: &Path, at: DateTime<Utc>) -> Result<Client> {
        let config: Settings =
            serde_json::from_slice(&read(path, 65536)?).map_err(|_| UNAVAILABLE)?;
        if !config.strips_inbound_results
            || !hostname(&config.authserv_id)
            || !hostname(&config.host)
            || config.port == 0
        {
            return Err(UNAVAILABLE);
        }
        let python = std::env::var_os("LEGALFLOW_PYTHON")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/usr/bin/python3"));
        if !python.is_absolute() {
            return Err(UNAVAILABLE);
        }
        let mut command = Command::new(python);
        command.env_clear();
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x08000000);
        }
        if let Some(root) = std::env::var_os("SystemRoot") {
            command.env("SystemRoot", root);
        }
        let mut child = command
            .args(["-I", "-B", "-S", "-c", include_str!("imap.py")])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| UNAVAILABLE)?;
        let mut client = Self {
            output: BufReader::new(child.stdout.take().ok_or(UNAVAILABLE)?),
            child,
            authserv: config.authserv_id.clone(),
            stamp: String::new(),
            ids: Vec::new(),
            at,
            broken: false,
        };
        client.send(&serde_json::to_string(&config).map_err(|_| UNAVAILABLE)?)?;
        (client.stamp, client.ids) = client.receive()?;
        if client.stamp.len() != 64 || client.ids.contains(&0) {
            return Err(UNAVAILABLE);
        }
        Ok(client)
    }

    fn send(&mut self, line: &str) -> Result<()> {
        let pipe = self.child.stdin.as_mut().ok_or(UNAVAILABLE)?;
        writeln!(pipe, "{line}").map_err(|_| UNAVAILABLE)
    }

    fn receive<T: DeserializeOwned>(&mut self) -> Result<T> {
        let mut data = Vec::new();
        self.output
            .by_ref()
            .take(256 * 1024)
            .read_until(b'\n', &mut data)
            .map_err(|_| UNAVAILABLE)?;
        if data.last() != Some(&b'\n') {
            return Err(UNAVAILABLE);
        }
        serde_json::from_slice(&data).map_err(|_| UNAVAILABLE)
    }

    fn fetch(&mut self, uid: u32, header: bool) -> Result<(Vec<u8>, DateTime<Utc>, u64)> {
        if self.broken {
            return Err(UNAVAILABLE);
        }
        self.broken = true;
        let kind = if header { "HEADER" } else { "ALL" };
        self.send(&format!("{kind} {uid}"))?;
        let (id, part, size, date, total): (u32, bool, usize, String, u64) = self.receive()?;
        let limit = if header { 65537 } else { 64 * 1024 * 1024 };
        if id != uid || part != header || size > limit {
            return Err(UNAVAILABLE);
        }
        let mut data = vec![0; size];
        self.output.read_exact(&mut data).map_err(|_| UNAVAILABLE)?;
        // Ошибка даты одного письма не должна сдвинуть ответ следующего UID.
        self.broken = false;
        let at = DateTime::parse_from_str(date.trim(), "%d-%b-%Y %H:%M:%S %z")
            .map_err(|_| UNAVAILABLE)?
            .with_timezone(&Utc);
        if at > self.at || total < size as u64 {
            return Err(UNAVAILABLE);
        }
        Ok((data, at, total))
    }

    pub fn open(&mut self, uid: u32, log: &mut Vec<String>) -> Result<eml::Opened> {
        if self.ids.binary_search(&uid).is_err() {
            return Err(UNAVAILABLE);
        }
        log.push(format!("HEADERS {uid}"));
        let (head, at, total) = self.fetch(uid, true)?;
        if head.len() > 65536 || total > 64 * 1024 * 1024 {
            return Err("Превышен размер заголовка или письма. Сверьте его в ящике.");
        }
        let subject = eml::verified(&head, &self.authserv)?;
        log.push(format!("BODY {uid}"));
        let (raw, received, size) = self.fetch(uid, false)?;
        if at != received || total != size || size != raw.len() as u64 || !raw.starts_with(&head) {
            return Err(UNAVAILABLE);
        }
        eml::decode(raw, uid, at, &subject)
    }
}

fn hostname(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 253
        && text
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'.'))
}

// Поддерживаем строгий формат выделенного приёмника, удаляющего внешние результаты.
pub(super) fn signed(value: &[u8], authserv: &str) -> bool {
    let Ok(raw) = std::str::from_utf8(value) else {
        return false;
    };
    let Some((server, result)) = raw.split_once(';') else {
        return false;
    };
    server.trim().eq_ignore_ascii_case(authserv)
        && result
            .split_ascii_whitespace()
            .map(str::to_ascii_lowercase)
            .eq(["dkim=pass", "header.d=arbitr.ru"])
}

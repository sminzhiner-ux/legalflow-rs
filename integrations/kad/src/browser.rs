//! Chromium открывает одноразовую страницу. Разметка источника остаётся в инертном шаблоне.
use super::Failure::{self, Unavailable};
use serde_json::Value;
use std::fs::{self, File};
use std::io::{Read, Seek};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const LIMIT: u64 = 1024 * 1024;

fn read_limited(file: File, limit: u64) -> std::io::Result<String> {
    let mut text = String::new();
    file.take(limit + 1).read_to_string(&mut text)?;
    if text.len() as u64 > limit {
        return Err(std::io::ErrorKind::InvalidData.into());
    }
    Ok(text)
}

pub(super) fn extract(dir: &Path, name: &str) -> Result<Value, Failure> {
    let missing = Unavailable("учебная страница недоступна");
    let path = dir.join(name);
    if !path.symlink_metadata().is_ok_and(|m| m.is_file()) {
        return Err(missing);
    }
    let html = File::open(path)
        .and_then(|file| read_limited(file, LIMIT))
        .map_err(|_| missing)?;
    inspect(&html, false)
}

pub(super) fn challenge(data: &[u8]) -> Result<bool, Failure> {
    let text = String::from_utf8_lossy(data);
    Ok(inspect(&text, true)?["challenge"] == true)
}

fn inspect(html: &str, challenge_only: bool) -> Result<Value, Failure> {
    let result = match std::env::var_os("LEGALFLOW_KAD_SOCKET") {
        #[cfg(unix)]
        Some(path) => super::isolated::render(Path::new(&path), html, challenge_only),
        #[cfg(not(unix))]
        Some(_) => Err(std::io::ErrorKind::Unsupported.into()),
        None if std::env::var_os("LEGALFLOW_KAD_PAGES").is_some() => {
            Err(std::io::ErrorKind::NotFound.into())
        }
        None => render(html, challenge_only),
    };
    let dump = result.map_err(|error| match error.kind() {
        std::io::ErrorKind::TimedOut => Unavailable("Chromium не ответил вовремя"),
        _ => Unavailable("не удалось прочитать страницу в Chromium"),
    })?;
    let (_, result) = dump.split_once("<pre>").ok_or(super::UNKNOWN)?;
    let (json, _) = result.split_once("</pre>").ok_or(super::UNKNOWN)?;
    serde_json::from_str(json).map_err(|_| super::UNKNOWN)
}

pub(super) fn render(html: &str, challenge_only: bool) -> std::io::Result<String> {
    let executable = std::env::var_os("LEGALFLOW_CHROMIUM")
        .filter(|path| Path::new(path).is_absolute())
        .ok_or(std::io::ErrorKind::NotFound)?;
    let temp = tempfile::tempdir()?;
    let dir = temp.path();
    // Строка не может завершить script или добавить элемент на исполняемую страницу.
    let input = serde_json::to_string(html)?.replace('<', "\\u003c");
    let script = if challenge_only {
        concat!(
            "const module = {};\n",
            include_str!("prompt.cjs"),
            "const copyPrompt = module.exports;\n",
            include_str!("page.cjs"),
            include_str!("challenge.js")
        )
    } else {
        concat!(
            include_str!("cancellation.cjs"),
            include_str!("chronology.js"),
            include_str!("extract.js")
        )
    };
    let page = format!(
        r#"<!doctype html><meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; script-src 'nonce-bGVnYWxmbG93'; base-uri 'none'; form-action 'none'">
<pre></pre><script nonce="bGVnYWxmbG93">const html = {input};
{script}</script>"#
    );
    fs::write(dir.join("index.html"), page)?;
    let mut command = Command::new(executable);
    command.env_clear().env("HOME", dir).env("TMPDIR", dir);
    for key in ["PATH", "SystemRoot", "WINDIR"] {
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
    }
    command.current_dir(dir).args([
        "--headless",
        "--dump-dom",
        "--disable-background-networking",
        "--disable-component-update",
        "--disable-extensions",
        "--disable-sync",
        "--no-first-run",
        "--host-resolver-rules=MAP * ~NOTFOUND",
        "--user-data-dir=profile",
        "index.html",
    ]);
    run(&mut command, Stdio::null(), 45)
}

pub(super) fn run(command: &mut Command, input: Stdio, seconds: u64) -> std::io::Result<String> {
    let mut output = tempfile::tempfile()?;
    let mut child = command
        .stdin(input)
        .stderr(Stdio::null())
        .stdout(output.try_clone()?)
        .spawn()?;
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            if !status.success() {
                return Err(std::io::ErrorKind::InvalidData.into());
            }
            break;
        }
        if start.elapsed() > Duration::from_secs(seconds) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(std::io::ErrorKind::TimedOut.into());
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    output.rewind()?;
    read_limited(output, 8 * LIMIT)
}

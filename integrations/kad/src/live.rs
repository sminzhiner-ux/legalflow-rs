//! Отдельное подключение к открытой части КАД. Адрес сайта нельзя задать файлом запроса.
use super::Restriction;
use super::{BY_NUMBER, CARD, Failure, UNKNOWN, browser, identify, key, public_id, uuid};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::io::{Seek, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

fn number(input: &str) -> Option<String> {
    let rest = input.strip_prefix(['А', 'а', 'A', 'a'])?;
    let (court, rest) = rest.split_once('-')?;
    let (serial, year) = rest.split_once('/')?;
    if !(1..=3).contains(&court.len())
        || !(1..=10).contains(&serial.len())
        || year.len() != 4
        || ![court, serial, year]
            .iter()
            .all(|s| s.bytes().all(|b| b.is_ascii_digit()))
    {
        return None;
    }
    Some(format!("A{court}-{serial}/{year}"))
}

fn selected(link: &str) -> Option<(&str, &str)> {
    let (card, rest) = key(link)?.split_once(".kad-")?;
    let (section, _) = rest.split_once('.')?;
    (uuid(card) && uuid(section)).then_some((card, section))
}

fn selection(link: &str) -> bool {
    selected(link).is_some()
}

pub fn valid_query(query: &str) -> bool {
    number(query).is_some() || public_id(query).is_some() || selection(query)
}

fn program(name: &str) -> std::io::Result<PathBuf> {
    std::env::var_os(name)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute() && p.exists())
        .ok_or(std::io::ErrorKind::NotFound.into())
}

fn browse(request: &Value, path: &Path, home: &Path) -> std::io::Result<String> {
    if std::env::var_os("LEGALFLOW_KAD_SOCKET").is_some() {
        return Err(std::io::ErrorKind::Unsupported.into());
    }
    std::fs::write(path.join("session.cjs"), include_str!("session.cjs"))?;
    std::fs::write(path.join("network.cjs"), include_str!("network.cjs"))?;
    std::fs::write(path.join("window.cjs"), include_str!("window.cjs"))?;
    std::fs::write(path.join("read.cjs"), include_str!("read.cjs"))?;
    std::fs::write(path.join("prompt.cjs"), include_str!("prompt.cjs"))?;
    std::fs::write(path.join("page.cjs"), include_str!("page.cjs"))?;
    std::fs::write(path.join("events.cjs"), include_str!("events.cjs"))?;
    std::fs::write(
        path.join("cancellation.cjs"),
        include_str!("cancellation.cjs"),
    )?;
    let mut input = tempfile::tempfile()?;
    input.write_all(request.to_string().as_bytes())?;
    input.rewind()?;
    let mut node = Command::new(program("LEGALFLOW_NODE")?);
    node.env_clear()
        .current_dir(path)
        .arg("session.cjs")
        .env("HOME", home)
        .env("TMPDIR", home)
        .env("TEMP", home)
        .env("TMP", home)
        .env("LEGALFLOW_CHROMIUM", program("LEGALFLOW_CHROMIUM")?)
        .env("LEGALFLOW_PLAYWRIGHT", program("LEGALFLOW_PLAYWRIGHT")?);
    if let Some(mode) = std::env::var_os("LEGALFLOW_KAD_WINDOW")
        && mode != "0"
    {
        node.env("LEGALFLOW_KAD_WINDOW", mode);
        for key in ["DISPLAY", "XAUTHORITY"] {
            if let Some(value) = std::env::var_os(key) {
                node.env(key, value);
            }
        }
    }
    for key in ["PATH", "SystemRoot", "WINDIR", "LEGALFLOW_KAD_ZONES"] {
        if let Some(value) = std::env::var_os(key) {
            node.env(key, value);
        }
    }
    browser::run(&mut node, input.into(), 120)
}

fn restriction(block: &Value) -> Restriction {
    let stage = match block["stage"].as_str() {
        Some("history") => "история",
        Some("pdf") => "PDF",
        _ => "карточка",
    };
    let reason = match block["reason"].as_str() {
        Some("challenge") => "КАД запросил подтверждение",
        Some("interrupted") => "проверьте срок ожидания после ручного перехода в КАД",
        Some("denied") => "КАД ограничил доступ",
        Some("temporary") => "КАД временно недоступен",
        Some("rate") => "КАД ограничил частоту запросов",
        _ => "причина неизвестна",
    };
    Restriction {
        profile: None,
        stage,
        reason,
        temporary: block["reason"] == "temporary",
        retry_seconds: block["retry"].as_i64().filter(|n| *n > 0),
    }
}

pub fn new_profile(root: &Path) -> std::io::Result<String> {
    let temp = tempfile::Builder::new()
        .prefix("kad-")
        .rand_bytes(24)
        .tempdir_in(root)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(temp.path(), std::fs::Permissions::from_mode(0o700))?;
    }
    let dir = temp.keep();
    Ok(dir.file_name().unwrap().to_string_lossy().into_owned())
}

fn job(home: &Path) -> Result<tempfile::TempDir, Failure> {
    tempfile::Builder::new()
        .prefix("job-")
        .tempdir_in(home)
        .map_err(|_| Failure::Unavailable("проверьте папку сеанса КАД"))
}

pub fn read(query: &str, home: &Path) -> Result<Vec<Value>, Failure> {
    let choice = selected(query);
    let address = if let Some(id) = public_id(query).or(choice.map(|v| v.0)) {
        format!("{CARD}{}", id.to_ascii_lowercase())
    } else {
        format!("{BY_NUMBER}{}", number(query).ok_or(UNKNOWN)?)
    };
    let request = json!({"address": address, "selected": choice.map(|v| v.1)});
    let dir = job(home)?;
    let output = browse(&request, dir.path(), home).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => {
            Failure::Unavailable("проверьте пути к Node.js, Playwright и Chromium")
        }
        std::io::ErrorKind::TimedOut => Failure::Unavailable("истекло время чтения КАД"),
        _ => Failure::Unavailable("не удалось запустить браузер КАД"),
    })?;
    let mut response: Value = serde_json::from_str(&output).map_err(|_| UNKNOWN)?;
    match response["status"].as_str() {
        Some("blocked") => {
            let mut block = restriction(&response["block"]);
            // Даже если сверка реквизитов не удалась, источник на паузе.
            let card = verified(&mut response, query, &address)
                .ok()
                .filter(|cards| cards.len() == 1)
                .and_then(|mut cards| cards.pop());
            block.profile = card.map(Box::new);
            return Err(Failure::Confirmation(block));
        }
        Some("network") => return Err(Failure::Unavailable("сайт КАД недоступен")),
        Some("script") => return Err(Failure::Unavailable("ошибка сценария страницы КАД")),
        Some("absent") => return Err(Failure::Unavailable("не появилась карточка дела в КАД")),
        Some("incomplete") => {
            return Err(Failure::Unavailable("не удалось проверить всю историю КАД"));
        }
        Some("ok") => (),
        _ => return Err(UNKNOWN),
    }
    verified(&mut response, query, &address)
}

pub(super) fn download(address: &str, home: &Path) -> Result<Vec<u8>, Failure> {
    let error = Failure::Unavailable("не удалось получить PDF из КАД");
    let dir = job(home)?;
    let output = browse(&json!({"pdf": address}), dir.path(), home).map_err(|_| error.clone())?;
    let reply: Value = serde_json::from_str(&output).map_err(|_| error.clone())?;
    match reply["status"].as_str() {
        Some("blocked") => Err(Failure::Confirmation(restriction(&reply["block"]))),
        Some("large") => Err(Failure::Unavailable("размер PDF превышает 32 МиБ")),
        Some("ok") => super::pdf::read_file(&dir.path().join("original")),
        _ => Err(error),
    }
}

fn verified(response: &mut Value, query: &str, address: &str) -> Result<Vec<Value>, Failure> {
    let choice = selected(query);
    let rows = response["cards"].as_array_mut().ok_or(UNKNOWN)?;
    let mut links = BTreeSet::new();
    if rows.is_empty() || (choice.is_some() && rows.len() != 1) {
        return Err(UNKNOWN);
    }
    for card in rows.iter_mut() {
        let link = identify(card)?;
        let matched = match number(query) {
            Some(target) => number(card["number"].as_str().ok_or(UNKNOWN)?) == Some(target),
            None => card["source_url"] == address,
        };
        if !matched
            || !selection(&link)
            || (choice.is_some() && link != query)
            || !links.insert(link)
        {
            return Err(UNKNOWN);
        }
    }
    Ok(std::mem::take(rows))
}

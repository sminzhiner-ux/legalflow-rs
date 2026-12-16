//! Ссылка из конкретной строки КАД. Исходное имя никогда не задаёт путь архива.
use super::{Failure, key, live, uuid};
use std::fs;
use std::io::Read;
use std::path::Path;

const ORIGIN: &str = "https://kad.arbitr.ru";
const INVALID: Failure = Failure::Unavailable("нужно проверить ссылку на акт КАД");
const MISSING: Failure = Failure::Unavailable("оригинал КАД недоступен");
const LIMIT: u64 = 32 * 1024 * 1024;

pub fn act_title(kind: &str, title: &str) -> Option<String> {
    let kinds = ["Определение", "Решение", "Постановление", "Судебный приказ"];
    let label = kinds.into_iter().find(|&label| {
        kind.strip_prefix(label)
            .is_some_and(|tail| tail.is_empty() || tail.starts_with(' '))
    })?;
    Some(if title.starts_with(label) {
        title.into()
    } else {
        format!("{label} - {title}")
    })
}

pub struct Link {
    pub url: String,
    pub name: String,
    card: String,
    document: String,
}

fn decode(encoded: &str) -> Option<String> {
    let mut bytes = encoded.bytes();
    let mut data = Vec::new();
    while let Some(byte) = bytes.next() {
        if byte == b'%' {
            let pair = [bytes.next()?, bytes.next()?];
            data.push(u8::from_str_radix(std::str::from_utf8(&pair).ok()?, 16).ok()?);
        } else {
            data.push(byte);
        }
    }
    String::from_utf8(data).ok()
}

pub fn link(case: &str, event: &str, href: &str, online: bool) -> Result<Link, Failure> {
    let card = key(case).and_then(|s| s.split('.').next()).ok_or(INVALID)?;
    let path = href.strip_prefix(ORIGIN).unwrap_or(href);
    let rest = path.strip_prefix("/PdfDocument/").ok_or(INVALID)?;
    let (id, tail) = rest.split_once('/').ok_or(INVALID)?;
    let (document, encoded) = tail.split_once('/').ok_or(INVALID)?;
    let source = event.rsplit(':').next().ok_or(INVALID)?;
    let name = decode(encoded).ok_or(INVALID)?;
    if card != id
        || (online && (!uuid(id) || !uuid(document)))
        || source.starts_with("text-")
        || !document.eq_ignore_ascii_case(source)
        || document.is_empty()
        || !document
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        || encoded.contains(['/', '\\', '?', '#'])
        || !name.to_ascii_lowercase().ends_with(".pdf")
        || name.len() > 255
        || name.starts_with('.')
        || name.chars().any(|c| {
            c.is_control()
                || matches!(
                    c,
                    '/' | '\\' | ':' | '?' | '#' | '%' | '"' | '<' | '>' | '|' | '*'
                )
        })
    {
        return Err(INVALID);
    }
    Ok(Link {
        url: format!("{ORIGIN}{path}"),
        name,
        card: card.to_owned(),
        document: document.to_owned(),
    })
}

pub(super) fn read_file(path: &Path) -> Result<Vec<u8>, Failure> {
    if !path.symlink_metadata().is_ok_and(|m| m.is_file()) {
        return Err(MISSING);
    }
    let mut data = Vec::new();
    fs::File::open(path)
        .and_then(|file| file.take(LIMIT + 1).read_to_end(&mut data))
        .map_err(|_| MISSING)?;
    if data.len() as u64 > LIMIT {
        return Err(Failure::Unavailable("размер PDF превышает 32 МиБ"));
    }
    Ok(data)
}

pub fn fetch(link: &Link, pages: Option<&Path>) -> Result<Vec<u8>, Failure> {
    let data = match pages {
        Some(dir) => {
            let mut path = dir.canonicalize().map_err(|_| MISSING)?;
            for part in [&link.card, &link.document] {
                path.push(part);
                if !path.symlink_metadata().is_ok_and(|m| m.is_dir())
                    || path.canonicalize().map_err(|_| MISSING)? != path
                {
                    return Err(MISSING);
                }
            }
            read_file(&path.join(&link.name))?
        }
        None => live::download(&link.url)?,
    };
    if !data.starts_with(b"%PDF-") {
        let text = String::from_utf8_lossy(&data).to_lowercase();
        if [
            "captcha",
            "не робот",
            "введите текст с картинки",
            "confirm",
            "капча",
            "подтвердите",
            "проверка безопасности",
            "доступ ограничен",
            "проверка браузера",
            "challenge",
        ]
        .iter()
        .any(|prompt| text.contains(prompt))
        {
            return Err(Failure::Confirmation(None));
        }
    }
    if !complete(&data) {
        return Err(Failure::Unavailable(
            "вместо целого PDF получен другой ответ",
        ));
    }
    Ok(data)
}

fn complete(bytes: &[u8]) -> bool {
    let Some(body) = bytes.trim_ascii_end().strip_suffix(b"%%EOF") else {
        return false;
    };
    let mut end = body
        .rsplit(|c| c.is_ascii_whitespace())
        .filter(|s| !s.is_empty());
    let offset = end
        .next()
        .and_then(|s| std::str::from_utf8(s).ok())
        .and_then(|s| s.parse::<usize>().ok());
    let Some(index) = offset.and_then(|n| body.get(n..)) else {
        return false;
    };
    let contains = |token: &[u8]| bytes.windows(token.len()).any(|part| part == token);
    bytes.starts_with(b"%PDF-")
        && contains(b" obj")
        && contains(b"endobj")
        && contains(b"/Root")
        && end.next() == Some(b"startxref")
        && ((index.starts_with(b"xref") && contains(b"trailer") && contains(b"/Page"))
            || (index.first().is_some_and(u8::is_ascii_digit)
                && index.windows(5).any(|part| part == b"/XRef")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_wrong_card_row_host_and_encoded_separators() {
        let case = "https://kad.arbitr.ru/Card/abc.first.demo";
        for bad in [
            "https://example.org/PdfDocument/abc/a1/order.pdf",
            "/PdfDocument/xyz/a1/order.pdf",
            "/PdfDocument/abc/a2/order.pdf",
            "/PdfDocument/abc/a1/a%2fb.pdf",
            "/PdfDocument/abc/a1/..%5cfile.pdf",
            "/PdfDocument/abc/a1/file.pdf?next=a.pdf",
        ] {
            assert!(link(case, "first:a1", bad, false).is_err());
        }
        assert!(!complete(b"%PDF-1.4\nstartxref\n5000\n%%EOF"));
        assert!(!complete(b"%PDF-1.4\nxref\nstartxref\n9\n"));
        assert!(!complete(b"%PDF-1.4\nxref\nstartxref\n9\n%%EOF\n"));
        let mismatch = link(case, "first:text-1", "/PdfDocument/abc/a2/o.pdf", false);
        assert!(mismatch.is_err());
    }
}

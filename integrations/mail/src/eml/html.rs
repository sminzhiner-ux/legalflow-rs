//! В учебной таблице одна строка описывает один акт. Содержимое соседних
//! ячеек не склеиваем. Браузера, выполнения сценариев и запросов ресурсов нет.
use super::bulletin::{Block, record_field};
use html5gum::{Token, Tokenizer};

#[derive(Default)]
struct Table {
    blocks: Vec<Block>,
    cell: String,
    caption: String,
    href: Option<String>,
}

impl Table {
    fn start(&mut self, name: &str, parent: &str) -> Option<()> {
        match (name, parent) {
            ("html", "") | ("body", "" | "html") | ("tbody", "table") => {}
            ("h2", "body" | "") => self.blocks.push(Block::new(true)),
            ("p" | "table", "body" | "") => {
                if self.blocks.last().is_none_or(|b| !b.heading) {
                    self.blocks.push(Block::new(true));
                }
            }
            ("tr", "table" | "tbody") => self.blocks.push(Block::new(false)),
            ("td", "tr") | ("a", "td") => {}
            ("span" | "b" | "strong", "p" | "td" | "h2") => {}
            _ => return None,
        }
        Some(())
    }

    fn finish(&mut self, name: &str) -> Option<()> {
        if matches!(name, "p" | "td" | "h2") {
            let text = self.cell.trim();
            let caption = self.caption.trim();
            let block = self.blocks.last_mut()?;
            let value = match self.href.take() {
                Some(link) if text == "Скачать" && caption == text && !link.is_empty() => {
                    format!("Скачать: {link}")
                }
                Some(_) => {
                    block.ambiguous = true;
                    // Видимые заголовки дел и сведения об отмене важны для
                    // сверки. Реквизиты документа из подписи не извлекаем.
                    if record_field(text) {
                        String::new()
                    } else {
                        text.to_owned()
                    }
                }
                None if text.starts_with("Скачать:") => String::new(),
                None => text.to_owned(),
            };
            block.lines.push(value);
            self.cell.clear();
            self.caption.clear();
        }
        Some(())
    }
}

pub(super) fn blocks(html: &str) -> Option<Vec<Block>> {
    let mut table = Table::default();
    let mut stack = Vec::<String>::new();
    for token in Tokenizer::new(html) {
        match token.ok()? {
            Token::StartTag(tag) => {
                let name = std::str::from_utf8(&tag.name).ok()?;
                let parent = stack.last().map(String::as_str).unwrap_or_default();
                table.start(name, parent)?;
                if name == "a" {
                    let (key, value) = tag.attributes.iter().next()?;
                    if key.as_slice() != b"href" || tag.attributes.len() != 1 {
                        return None;
                    }
                    let url = std::str::from_utf8(&value.value).ok()?;
                    if table.href.replace(url.into()).is_some() {
                        table.href = Some(String::new());
                    }
                } else if !tag.attributes.is_empty() {
                    return None;
                }
                stack.push(name.into());
            }
            Token::EndTag(tag) => {
                let name = stack.pop()?;
                if name.as_bytes() != tag.name.as_slice() {
                    return None;
                }
                table.finish(&name)?;
            }
            Token::String(s) => {
                let text = std::str::from_utf8(&s.value).ok()?;
                if stack.last().is_some_and(|name| name == "a") {
                    table.caption.push_str(text);
                }
                if matches!(
                    stack.last().map(String::as_str),
                    Some("p" | "td" | "h2" | "a" | "span" | "b" | "strong")
                ) {
                    table.cell.push_str(text);
                } else if !text.trim().is_empty() {
                    return None;
                }
            }
            Token::Comment(_) | Token::Doctype(_) => {}
            _ => return None,
        }
    }
    stack.is_empty().then_some(table.blocks)
}

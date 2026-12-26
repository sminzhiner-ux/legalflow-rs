//! Очередь принадлежит карточке. Повторное чтение ссылки не меняет заседания.
pub(super) mod bindings;
pub(super) mod deadlines;
pub(super) mod retrieval;
mod text;
mod worker;

use super::{Action, Case, Mode, Page, Pages, Profile, Request, Result, history::Event};
use chrono::{DateTime, NaiveDate, Utc};
use legalflow_archive::{Original, instance};
use legalflow_kad::pdf;
use legalflow_mail::{Notice, Original as MailOriginal};
use legalflow_storage::Store;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const UNBOUND: &str = "Укажите папку дела для сохранения актов.";
const WAIT: &str = "Ожидается загрузка из КАД.";
const REVIEW: &str = "Требуется сверка рассмотрения и папки инстанции.";

#[derive(Default, Deserialize, Serialize)]
pub(super) struct Archive {
    directory: Option<PathBuf>,
    entries: Vec<Document>,
    gaps: BTreeMap<String, String>,
    sections: Vec<String>,
    #[serde(default)]
    layout: Vec<super::history::Instance>,
    #[serde(default)]
    current: Option<String>,
    #[serde(default)]
    pub(super) generation: u64,
}

#[derive(Clone, Deserialize, Serialize)]
struct Document {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pdf: Option<text::Reading>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    mail: Option<Notice>,
    event: String,
    source: String,
    original_name: String,
    title: String,
    folder: Option<String>,
    published: Option<NaiveDate>,
    received_at: Option<DateTime<Utc>>,
    file: Option<Original>,
    error: Option<String>,
}

/// Проверяем сохранённую папку выбранной установки. Путь из базы нельзя
/// использовать для открытия файлов на компьютере, где проверяется копия.
pub(crate) fn trial_originals(db: &Path, root: &Path) -> Result<Option<usize>> {
    Store::case_snapshot(db, |tx| {
        let keys = tx.keys()?;
        if keys.is_empty() {
            return Ok(None);
        }
        let [link] = &keys[..] else {
            return Err("Требуется одно учебное дело.".into());
        };
        let case = Case::read(tx, link)?.ok_or("Нет карточки дела.")?;
        if case.mode.is_none() && !case.archive.bound() && case.archive.entries.is_empty() {
            return Ok(None);
        }
        if case.archive.directory.as_deref() != Some(Path::new("/archive"))
            || !super::bot::saved_policy(tx)?
        {
            return Err("Сверьте папку учебного дела и права.".into());
        }
        let mut originals = std::collections::BTreeSet::new();
        for document in case.archive.entries {
            let original = document.file.ok_or("Нет оригинала.")?;
            if document.error.is_some() || original.path.extension().is_none_or(|ext| ext != "pdf")
            {
                return Err("Проверьте загрузку документа.".into());
            }
            original.read_verified(root)?;
            originals.insert(original.path);
        }
        Ok(Some(originals.len()))
    })
}

impl Archive {
    pub(super) fn bound(&self) -> bool {
        self.directory.is_some()
    }

    pub(super) fn documents(&self) -> Vec<Value> {
        self.entries
            .iter()
            .map(|doc| {
                let mut view = json!({
                    "event": doc.event, "source": doc.source, "original_name": doc.original_name,
                    "published": doc.published, "received_at": doc.received_at,
                    "title": doc.title, "folder": doc.folder, "error": doc.error,
                });
                if let Some(reading) = &doc.pdf {
                    view["pdf"] = json!(reading);
                }
                if let Some(mail) = &doc.mail {
                    view["sender"] = json!(mail.sender);
                    view["service"] = json!(mail.service);
                    view["uid"] = json!(mail.uid);
                    view["mail_received_at"] = json!(mail.received_at);
                }
                if let Some(file) = &doc.file {
                    let key = if doc.error.is_some() {
                        "last_path"
                    } else {
                        "path"
                    };
                    view[key] = json!(file.path);
                    view["size"] = json!(file.size);
                    view["sha256"] = json!(file.sha256);
                } else if doc.error.is_none() {
                    if self.directory.is_none() {
                        view["error"] = json!(UNBOUND);
                    } else if doc.mail.is_some() {
                        view["error"] = json!("Ожидается получение оригинала из письма.");
                    } else {
                        view["error"] = json!(WAIT);
                    }
                }
                view
            })
            .collect()
    }

    pub(super) fn gaps(&self) -> &BTreeMap<String, String> {
        &self.gaps
    }

    pub(super) fn manual_review(&self) -> bool {
        self.entries
            .iter()
            .any(|doc| doc.pdf.as_ref().is_some_and(text::Reading::manual_review))
    }

    pub(super) fn unverified(&self) -> usize {
        self.gaps.len()
            + self
                .entries
                .iter()
                .filter(|doc| doc.error.is_some() || doc.file.is_none() || doc.needs_reading())
                .count()
    }

    pub(super) fn stop(&mut self) {
        self.generation += 1;
    }

    fn folder(&self, profile: &Profile, page: &Page, event: &Event) -> Option<String> {
        let Some(group) = &event.instance else {
            return instance(&profile.stage, 1, 1);
        };
        let index = if page.inbox {
            page.sections.iter().position(|s| s == group)?
        } else {
            self.sections.iter().position(|id| id == &group.id)?
        };
        let repeat = page
            .sections
            .iter()
            .take(index)
            .any(|s| s.stage == group.stage);
        instance(&group.stage, index + 1, if repeat { 2 } else { 1 })
    }

    pub(super) fn fill_sections(&mut self, page: &Page) {
        let prior = page
            .sections
            .iter()
            .map(|s| &s.id)
            .take(self.sections.len());
        if self.layout.is_empty() && prior.eq(&self.sections) {
            self.remember_sections(page);
        }
    }

    fn remember_sections(&mut self, page: &Page) {
        self.layout.clone_from(&page.sections);
        self.current.clone_from(&page.current);
    }

    pub(super) fn record(
        &mut self,
        profile: &Profile,
        page: &Page,
        live: bool,
        kad: &super::Stream,
    ) {
        let mut order = Vec::new();
        self.gaps.clear();
        for section in &page.sections {
            let selected = profile.proceeding_id.strip_prefix("kad-");
            if live && selected != Some(section.id.as_str()) {
                self.gaps.insert(
                    section.id.clone(),
                    format!(
                        "{} - для загрузки выберите это рассмотрение.",
                        section.stage
                    ),
                );
            } else {
                order.push(section.id.clone());
            }
        }
        let stable = order.starts_with(&self.sections);
        if stable {
            self.sections = order;
            self.remember_sections(page);
        } else {
            self.current = None;
        }
        for row in &page.events {
            let Some(title) = pdf::act_kind(&row.document_kind) else {
                continue;
            };
            if kad
                .history()
                .iter()
                .any(|s| s.event.id == row.id && s.review.is_some())
            {
                self.gaps
                    .insert(row.id.clone(), "Сверьте реквизиты акта.".into());
                continue;
            }
            if live && !row.belongs_to(&profile.proceeding_id) {
                continue;
            }
            let folder = stable.then(|| self.folder(profile, page, row)).flatten();
            if row.pdfs.is_empty() && !self.entries.iter().any(|doc| doc.event == row.id) {
                self.gaps
                    .insert(row.id.clone(), "Нет ссылки на PDF.".into());
            }
            for href in &row.pdfs {
                let Ok(link) = pdf::link(&profile.link(), &row.id, href, live) else {
                    self.gaps
                        .insert(row.id.clone(), "Проверьте ссылку КАД.".into());
                    continue;
                };
                if let Some(doc) = self
                    .entries
                    .iter_mut()
                    .find(|d| d.mail.is_none() && d.event == row.id && d.source == link.url)
                {
                    doc.published = doc.published.or(row.published);
                    if doc.folder.is_none() {
                        doc.folder.clone_from(&folder);
                    }
                    continue;
                }
                self.entries.push(Document {
                    pdf: None,
                    mail: None,
                    event: row.id.clone(),
                    source: link.url,
                    original_name: link.name,
                    title: format!("{} {title}", row.date),
                    folder: folder.clone(),
                    published: row.published,
                    received_at: None,
                    file: None,
                    error: folder.is_none().then(|| REVIEW.into()),
                });
            }
        }
    }

    pub(super) fn record_mail(
        &mut self,
        profile: &Profile,
        page: &Page,
        event: &Event,
        notice: &Notice,
    ) -> Option<()> {
        let kind = pdf::act_kind(&notice.title)?;
        let (source, original_name) = match &notice.original {
            MailOriginal::Attachment(name) | MailOriginal::Embedded { name, .. } => {
                (format!("Письмо № {}", notice.uid), name.clone())
            }
            MailOriginal::Link(href) => {
                let link = pdf::link(&profile.link(), &event.id, href, false).ok()?;
                (link.url, link.name)
            }
        };
        let folder = self.folder(profile, page, event);
        self.entries.push(Document {
            pdf: None,
            mail: Some(notice.clone()),
            event: event.id.clone(),
            source,
            original_name,
            title: format!("{} {kind}", event.date),
            error: folder.is_none().then(|| REVIEW.into()),
            folder,
            published: None,
            received_at: None,
            file: None,
        });
        Some(())
    }

    pub(super) fn mail_layout(&self) -> (Option<String>, Vec<super::history::Instance>) {
        (self.current.clone(), self.layout.clone())
    }

    pub(super) fn notices(&self) -> impl Iterator<Item = &Notice> {
        let current = self.current.as_deref();
        self.entries
            .iter()
            .filter(move |doc| doc.event.split_once(':').map(|(id, _)| id) == current)
            .filter_map(|doc| doc.mail.as_ref())
    }

    pub(super) fn has_sections(&self) -> bool {
        !self.sections.is_empty() || !self.layout.is_empty()
    }

    pub(super) fn overlaps(&self, path: &Path) -> bool {
        overlaps(self.directory.as_deref(), path)
    }
}

fn overlaps(directory: Option<&Path>, path: &Path) -> bool {
    directory.is_some_and(|root| root.starts_with(path) || path.starts_with(root))
}

pub(super) fn stored_overlap(data: &str, path: &Path) -> Result<bool> {
    #[derive(Default, Deserialize)]
    struct Directory {
        directory: Option<PathBuf>,
    }
    #[derive(Deserialize)]
    struct Card {
        #[serde(default)]
        archive: Directory,
    }
    let card: Card = serde_json::from_str(data)?;
    Ok(overlaps(card.archive.directory.as_deref(), path))
}

impl Request {
    fn bind(&self, db: &mut Store, link: &str, generation: &Value) -> Result<bool> {
        let Some(path) = &self.folder else {
            return Ok(false);
        };
        let root = path.canonicalize()?;
        if !path.symlink_metadata()?.is_dir() || self.chat.runtime.is_some() && root != *path {
            return Ok(false);
        }
        let tx = db.case_session()?;
        let Some(mut case) = Case::read(&tx, link)? else {
            return Ok(false);
        };
        if case.mode.is_none() || generation.as_u64() != Some(case.archive.generation) {
            return Ok(false);
        }
        if let Some(bound) = &case.archive.directory {
            return Ok(bound == &root);
        }
        for key in tx.keys()? {
            if Case::read(&tx, &key)?.is_some_and(|c| c.archive.overlaps(&root)) {
                return Ok(false);
            }
        }
        case.archive.directory = Some(root);
        case.save(tx)?;
        Ok(true)
    }

    pub(super) fn start_downloads(&self, db: &Path, store: &mut Store, view: &mut Value) {
        if view["paused_since"].is_string() && self.action == Action::Schedule {
            return;
        }
        if matches!(self.action, Action::Stop | Action::Mail) {
            return;
        }
        if self.action == Action::Open
            && self.folder.is_some()
            && self.mode.is_some()
            && self.client.is_some()
            && self.client.as_deref() == view["client"].as_str()
            && view["mode"] == json!(self.mode)
            && (self.pages.is_none() || self.mode == Some(Mode::MailOnly))
        {
            self.bind_view(store, view);
            return;
        }
        if self.pages.is_none() {
            return;
        }
        if self.action == Action::Schedule {
            for case in view["cases"].as_array_mut().into_iter().flatten() {
                self.launch(db, case);
            }
            return;
        }
        if view["preview"] == true
            || view["superseded"] == true
            || view["mode"] != "monitor"
            || (self.action == Action::Open
                && (self.mode != Some(Mode::Monitor)
                    || self.client.as_deref() != view["client"].as_str()))
        {
            return;
        }
        if self.folder.is_some()
            && matches!(self.action, Action::Monitor | Action::Open)
            && !self.bind_view(store, view)
        {
            return;
        }
        self.launch(db, view);
    }

    fn bind_view(&self, store: &mut Store, view: &mut Value) -> bool {
        let link = view["link"].as_str().unwrap_or_default();
        let bound = self.bind(store, link, &view["generation"]);
        if !matches!(bound, Ok(true)) {
            view["archive_error"] = json!("Не удалось связать папку с делом.");
            return false;
        }
        view["archive_bound"] = json!(true);
        for doc in view["documents"].as_array_mut().into_iter().flatten() {
            if doc["error"] == UNBOUND {
                doc["error"] = json!(WAIT);
            }
        }
        true
    }

    fn launch(&self, db: &Path, view: &mut Value) {
        if view["archive_bound"] != true || view["documents"].as_array().is_none_or(Vec::is_empty) {
            return;
        }
        let job = json!({
            "action": "documents", "query": view["link"], "chat": self.chat, "as_of": self.as_of,
            "batch": [view["generation"], view["documents"].as_array().map(Vec::len)],
        });
        if self.spawn(db, &job).is_err() {
            view["archive_error"] = json!("Фоновая загрузка не запущена. Повторите проверку.");
        }
    }

    // Входной файл команды может быть изменён сразу после её возврата.
    // Передаём только выбранный ключ и время, без исходного файла или страниц.
    fn spawn(&self, db: &Path, job: &Value) -> Result<()> {
        let mut command = Command::new(std::env::current_exe()?);
        command.args(["case", "-", "--db"]).arg(db);
        match &self.pages {
            Some(Pages::Live) => command.arg("--kad-live"),
            Some(Pages::Local(dir)) => command.arg("--kad-pages").arg(dir),
            None => return Ok(()),
        };
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x08000000);
        }
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        child
            .stdin
            .take()
            .ok_or("Нет входа")?
            .write_all(job.to_string().as_bytes())?;
        Ok(())
    }
}

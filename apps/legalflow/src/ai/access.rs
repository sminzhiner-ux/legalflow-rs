//! Одно решение для предварительного просмотра и службы.
//! Файлы выдаёт владелец. Сведения из письма не могут изменить разрешение.
use super::{Settings, show, stamp};
use legalflow_ai::Route;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::env;
use std::path::{Component, Path, PathBuf};

#[derive(Clone, Copy)]
pub(crate) enum Task {
    Calendar,
    Document,
}

impl Task {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Calendar => "calendar",
            Self::Document => "document",
        }
    }

    pub(super) fn describe(self, route: Option<&Route>) -> Option<Value> {
        let fields = match self {
            Self::Calendar => "Реквизиты события, действие, время или день и основание",
            Self::Document => "Выбранные страницы судебного акта с номером и текстом",
        };
        show(route, self.name(), fields)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Grant {
    proceeding: String,
    no_cloud: bool,
    notices: bool,
    calendar: Option<String>,
    document: Option<String>,
    originals: Originals,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Originals {
    Only(Vec<String>),
    Except(Vec<String>),
}

impl Originals {
    fn valid(&self) -> bool {
        let (Self::Only(list) | Self::Except(list)) = self;
        list.iter().all(|s| digest(s))
    }

    fn allows(&self, sha: &str) -> bool {
        match self {
            Self::Only(list) => list.iter().any(|s| s == sha),
            Self::Except(list) => !list.iter().any(|s| s == sha),
        }
    }
}

fn digest(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}

fn proceeding(s: &str) -> bool {
    legalflow_kad::key(&format!("https://kad.arbitr.ru/Card/{s}")).is_some()
}

fn plain(path: &Path) -> Option<PathBuf> {
    if !path.is_absolute() || path.components().any(|p| p == Component::ParentDir) {
        return None;
    }
    for parent in path.ancestors() {
        if parent.symlink_metadata().ok()?.is_symlink() {
            return None;
        }
    }
    let meta = path.symlink_metadata().ok()?;
    if !meta.is_file() || meta.len() > 65536 {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.nlink() != 1 {
            return None;
        }
    }
    path.canonicalize().ok()
}

pub(crate) struct Files {
    pub(crate) root: PathBuf,
    config: PathBuf,
    grants: PathBuf,
}

impl Files {
    pub(crate) fn selected() -> Option<Self> {
        let config = plain(Path::new(&env::var_os("LEGALFLOW_AI_CONFIG")?))?;
        let grants = plain(Path::new(&env::var_os("LEGALFLOW_AI_POLICY")?))?;
        let root = config.parent()?.to_path_buf();
        if config == grants || root != grants.parent()? || root.parent().is_none() {
            return None;
        }
        Some(Self {
            root,
            config,
            grants,
        })
    }

    pub(crate) fn read(self) -> Option<Access> {
        let settings = Settings::read(&self.config)?;
        let data = std::fs::read(&self.grants).ok()?;
        let rows = serde_json::from_slice::<Vec<Value>>(&data).ok()?;
        if !rows.iter().all(Value::is_object) {
            return None;
        }
        let grants: Vec<Grant> = serde_json::from_slice(&data).ok()?;
        let mut keys = BTreeSet::new();
        if grants.iter().any(|g| {
            !proceeding(&g.proceeding)
                || !keys.insert(&g.proceeding)
                || !g.originals.valid()
                || g.calendar.iter().chain(&g.document).any(|s| !digest(s))
        }) {
            return None;
        }
        Some(Access {
            files: self,
            settings,
            grants,
        })
    }
}

pub(crate) struct Access {
    files: Files,
    settings: Settings,
    grants: Vec<Grant>,
}

pub(crate) struct Permit<'a> {
    pub(crate) route: &'a Route,
    pub(crate) code: String,
}

type Denial = &'static str;

impl Access {
    pub(crate) fn permit(
        &self,
        task: Task,
        key: &str,
        originals: &[String],
    ) -> Result<Permit<'_>, Denial> {
        let grant = self
            .grants
            .iter()
            .find(|g| g.proceeding == key)
            .ok_or("Нет разрешения на производство.")?;
        if originals.is_empty() && (matches!(task, Task::Document) || !grant.notices) {
            return Err("Для этой задачи нужен разрешённый оригинал.");
        }
        if originals
            .iter()
            .any(|s| !digest(s) || !grant.originals.allows(s))
        {
            return Err("Действует ограничение на документ.");
        }
        let (route, accepted) = match task {
            Task::Calendar => (&self.settings.calendar, &grant.calendar),
            Task::Document => (&self.settings.document, &grant.document),
        };
        let route = route.as_ref().ok_or("Подключение выключено.")?;
        let code = stamp(route, task.name()).ok_or("Проверьте подключение.")?;
        if grant.no_cloud && !route.offline {
            return Err("Для этого производства облачный ИИ запрещён.");
        }
        if accepted.as_ref() != Some(&code) {
            return Err("Выбранное подключение не разрешено для этой задачи.");
        }
        if let Some(path) = &route.key_file {
            let msg = "Проверьте отдельный файл ключа.";
            let path = plain(path).ok_or(msg)?;
            if path.parent() != Some(self.files.root.as_path())
                || path == self.files.config
                || path == self.files.grants
                || !path.metadata().is_ok_and(|m| (1..=8192).contains(&m.len()))
            {
                return Err(msg);
            }
        }
        Ok(Permit { route, code })
    }
}

pub(crate) fn preview(key: &str, originals: &[String]) -> Option<String> {
    if !proceeding(key) || originals.iter().any(|s| !digest(s)) {
        return None;
    }
    let access = Files::selected()?.read()?;
    let check = |task: Task| match access.permit(task, key, originals) {
        Err(why) => json!({"выбор":"Программа", "причина":why}),
        Ok(permit) => json!({
            "выбор":"ИИ", "код":permit.code, "подключение":task.describe(Some(permit.route))
        }),
    };
    serde_json::to_string_pretty(&json!({
        "обращений":0, "оригиналов":originals.len(),
        "календарь":check(Task::Calendar), "разбор":check(Task::Document),
    }))
    .ok()
}

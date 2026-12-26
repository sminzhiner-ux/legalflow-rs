//! Один результат на задание. Журнал не содержит полей события или ответов ИИ.
use chrono::{DateTime, Utc};
use legalflow_storage::{CaseSession, Store};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::Path;
use std::time::SystemTime;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

pub(crate) fn hash(id: impl Serialize) -> Result<String> {
    Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(&id)?)))
}

#[derive(Serialize, Deserialize, PartialEq)]
pub(crate) enum Output {
    Queued,
    Waiting,
    LocalPending,
    Calendar(Vec<usize>),
    Document,
    Program,
    Obsolete,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Job {
    pub task: String,
    pub code: Option<String>,
    pub input: String,
    pub at: DateTime<Utc>,
    pub result: Output,
    pub called: bool,
    #[serde(default)]
    pub warned: bool,
    pub sent: Option<u64>,
    pub received: Option<u64>,
    pub elapsed_ms: Option<u64>,
    until: DateTime<Utc>,
    session: String,
}

impl Job {
    pub fn new(
        task: &str,
        input: String,
        at: DateTime<Utc>,
        session: String,
        timeout: u64,
    ) -> Self {
        let now = DateTime::<Utc>::from(SystemTime::now());
        Self {
            task: task.into(),
            input,
            at,
            code: None,
            result: Output::Program,
            called: false,
            warned: false,
            sent: None,
            received: None,
            elapsed_ms: None,
            until: now + chrono::Duration::milliseconds(timeout as i64),
            session,
        }
    }

    pub fn current(&self, session: &str) -> bool {
        self.session == session && DateTime::<Utc>::from(SystemTime::now()) < self.until
    }

    pub fn load(tx: &CaseSession<'_>, key: &str) -> Result<Option<Self>> {
        tx.ai_job(key)?
            .map(|s| serde_json::from_str(&s).map_err(Into::into))
            .transpose()
    }

    pub fn save(&self, tx: &CaseSession<'_>, key: &str) -> Result<()> {
        tx.save_ai_job(key, &serde_json::to_string(self)?)
    }
}

pub(crate) fn report(path: &Path) -> Option<String> {
    let store = Store::read_only(path).ok()?;
    let mut entries = Vec::new();
    let mut groups = BTreeMap::<_, u64>::new();
    let mut total = 0;
    for data in store.ai_jobs().ok()? {
        let job: Job = serde_json::from_str(&data).ok()?;
        let outcome = match job.result {
            Output::Queued | Output::Waiting | Output::LocalPending => {
                "Нет подтверждённого результата"
            }
            Output::Program => "Программа",
            Output::Calendar(_) | Output::Document => "ИИ",
            Output::Obsolete => "Ответ не применён",
        };
        total += u64::from(job.called);
        *groups
            .entry((job.task.clone(), job.code.clone()))
            .or_default() += u64::from(job.called);
        entries.push(json!({
            "задача":job.task, "код":job.code, "время":job.at, "результат":outcome,
            "обращений":u64::from(job.called), "вход":job.sent, "выход":job.received,
            "время_мс":job.elapsed_ms,
        }));
    }
    let by_task: Vec<_> = groups
        .into_iter()
        .map(|((task, code), count)| json!({"задача":task, "код":code, "обращений":count}))
        .collect();
    serde_json::to_string_pretty(&json!({
        "обращений":total, "по_подключениям":by_task, "задания":entries
    }))
    .ok()
}

//! Общий сценарий добавления дела, разового запроса и проверки выбранного источника.
mod card;
mod delivery;
#[cfg(test)]
mod delivery_tests;
mod documents;
mod history;
mod inbox;
pub(crate) mod output;
mod recovery;
mod schedule;
pub(crate) mod service;
mod session;
mod source;
mod summary;
mod telegram;

use crate::notifications::{Chat, source_name};
use card::{Profile, valid_link, valid_number};
use chrono::{DateTime, Utc};
use history::{Page, Stream};
use legalflow_hearings::Source;
use legalflow_kad::Failure;
use legalflow_storage::{CaseSession, Store};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::ffi::OsStr;
use std::io::Read;
use std::path::{Path, PathBuf};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Action {
    Open,
    Monitor,
    Stop,
    Documents,
    Poll,
    Schedule,
    Mail,
    Inbox,
    MailFiles,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Mode {
    MailOnly,
    Monitor,
}

#[derive(Clone)]
pub enum Pages {
    Local(PathBuf),
    Live,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    action: Action,
    #[serde(default)]
    query: String,
    restore: Option<DateTime<Utc>>,
    restore_pdf: Option<usize>,
    client: Option<String>,
    mode: Option<Mode>,
    as_of: DateTime<Utc>,
    chat: Chat,
    #[serde(default)]
    reply: crate::telegram::Reply,
    #[serde(default)]
    known_clients: Vec<String>,
    cards: Option<Vec<Value>>,
    #[serde(skip)]
    pages: Option<Pages>,
    #[serde(skip)]
    folder: Option<PathBuf>,
    #[serde(skip)]
    home: PathBuf,
    #[serde(skip)]
    background: bool,
    #[serde(skip)]
    intake_only: bool,
    #[serde(skip)]
    mail_root: Option<PathBuf>,
    #[serde(skip)]
    delayed: Option<std::cell::RefCell<Vec<i64>>>,
    batch: Option<(u64, usize)>,
    #[serde(skip)]
    bot: Option<crate::telegram_bot::BotApi>,
    #[serde(skip)]
    binding: Option<(i64, i64, bool)>,
}

#[derive(Deserialize)]
struct Card {
    #[serde(flatten)]
    profile: Profile,
    #[serde(default)]
    kad: Value,
    #[serde(default)]
    mail: Value,
}

#[derive(Serialize)]
struct Receipt {
    recipient: String,
    text: String,
    files: Vec<String>,
}

#[derive(Deserialize, Serialize)]
struct Confirmation {
    at: DateTime<Utc>,
    text: String,
    attachments: usize,
}

#[derive(Deserialize, Serialize)]
struct Case {
    #[serde(default)]
    archive: documents::Archive,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    filings: Vec<legalflow_mail::Filing>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    mail_questions: Vec<inbox::questions::Question>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    mail_updates: Vec<(String, String)>,
    confirmed: Vec<Confirmation>,
    profile: Profile,
    client: String,
    mode: Option<Mode>,
    kad: Stream,
    mail: Stream,
}

impl Case {
    fn superseded(&self, tx: &CaseSession<'_>, at: DateTime<Utc>) -> Result<Value> {
        let mut view = self.view(tx, at, false)?;
        view["superseded"] = json!(true);
        Ok(view)
    }

    fn initial(profile: &Profile, client: String, mode: Option<Mode>) -> Self {
        Self {
            archive: documents::Archive::default(),
            filings: Vec::new(),
            mail_questions: Vec::new(),
            mail_updates: Vec::new(),
            confirmed: Vec::new(),
            profile: profile.clone(),
            client,
            mode,
            kad: Stream::default(),
            mail: Stream::default(),
        }
    }

    fn read(tx: &CaseSession<'_>, link: &str) -> Result<Option<Self>> {
        Ok(tx
            .load(link)?
            .map(|s| serde_json::from_str(&s))
            .transpose()?)
    }

    fn gap(&self, at: DateTime<Utc>) -> Value {
        let end = self.kad.attempted().unwrap_or(at).max(at);
        json!({"from": self.kad.gap_start(), "to": end})
    }

    fn view(&self, tx: &CaseSession<'_>, at: DateTime<Utc>, behind: bool) -> Result<Value> {
        let warnings: Vec<_> = [self.kad.warning(), self.mail.warning()]
            .into_iter()
            .flatten()
            .collect();
        let mail_events = self.mail_events();
        let mut view = json!({
            "link": self.profile.link(), "card": self.heading(),
            "client": self.client, "mode": self.mode,
            "kad_history": self.kad.history(),
            "mail_events": mail_events,
            "filings": self.filings,
            "kad_count": self.kad.len(), "mail_count": mail_events.len(),
            "kad_success": self.kad.success(), "mail_success": self.mail.success(),
            "warning": (!warnings.is_empty()).then(|| warnings.join("\n")),
            "deadlines": self.deadlines(),
            "documents": self.archive.documents(),
            "document_gaps": self.archive.gaps(),
            "archive_bound": self.archive.bound(),
            "generation": self.archive.generation,
        });
        if behind || self.kad.warning().is_some() {
            view["gap"] = self.gap(at);
        }
        if self.mode.is_none() {
            view["modes"] = json!(["Только почта", "Взять на контроль"]);
        }
        self.add_plan(tx, at, &mut view)?;
        self.delivery_log(tx, &mut view)?;
        Ok(view)
    }
}

impl Request {
    fn stale(&self, store: &mut Store) -> Result<bool> {
        if !matches!(self.pages, Some(Pages::Live)) {
            return Ok(false);
        }
        let tx = store.case_session()?;
        let last = tx.pauses()?.pop().and_then(|p| p.resumed);
        tx.finish()?;
        Ok(match last {
            Some(end) => self.as_of < end.parse::<DateTime<Utc>>()?,
            None => false,
        })
    }

    fn receipt(&self, text: String, files: Vec<String>) -> Receipt {
        Receipt {
            recipient: self.chat.recipient.clone(),
            text,
            files,
        }
    }

    fn choose(&self, p: &Profile) -> Value {
        let suggested = p.suggest(&self.known_clients);
        let prompt = match suggested {
            Some(party) => format!("Представляем {}?", party.name),
            None => "Чьи интересы мы представляем?".into(),
        };
        json!({
            "link": p.link(), "number": p.number, "court": p.court, "title": p.title,
            "stage": p.stage, "parties": p.parties, "prompt": prompt,
            "suggested": suggested.map(|party| &party.id),
        })
    }

    fn choices(matches: &[Card]) -> Value {
        let choices: Vec<_> = matches
            .iter()
            .map(|c| {
                let p = &c.profile;
                json!({"link": p.link(), "court": p.court, "title": p.title,
                    "stage": p.stage, "parties": p.parties})
            })
            .collect();
        let prompt = if choices.is_empty() {
            "Карточка не найдена."
        } else {
            "Выберите производство."
        };
        json!({"prompt": prompt, "choices": choices})
    }

    #[cfg(test)]
    fn process(
        &self,
        store: &mut Store,
        calls: &mut Vec<&str>,
        received: &mut Vec<Receipt>,
        read: impl FnMut(&mut Store) -> Result<source::Reply>,
    ) -> Result<Value> {
        let mut view = self.accept_source(store, calls, read)?;
        self.dispatch(store, &mut view, received)?;
        received.extend(self.alerts(store)?);
        Ok(view)
    }

    fn accept_source(
        &self,
        store: &mut Store,
        calls: &mut Vec<&str>,
        mut read: impl FnMut(&mut Store) -> Result<source::Reply>,
    ) -> Result<Value> {
        let mut reply = None;
        let mut generation = None;
        let (tx, source, saved, raw) = loop {
            let tx = store.case_session()?;
            if let Some(start) = generation
                && let Some(case) = Case::read(&tx, &self.query)?
                && start != case.archive.generation
            {
                if let Some(Err(Failure::Confirmation(block))) = &reply
                    && tx.paused_since()?.is_none()
                {
                    self.pause(&tx, &self.query, None, block)?;
                }
                let view = case.superseded(&tx, self.as_of)?;
                tx.finish()?;
                return Ok(view);
            }
            // Подтверждение относится ко всему источнику. Параллельное
            // успешное включение контроля не отменяет уже полученную форму.
            if let Some(Err(Failure::Confirmation(profile))) = &reply {
                let saved = Case::read(&tx, &self.query)?;
                return self.confirmation(tx, saved, profile);
            }
            let (source, saved) = match self.action {
                Action::Open => (Source::Kad, None),
                action => {
                    let Some(case) = Case::read(&tx, &self.query)? else {
                        return Ok(json!({"warning": "Сначала выберите дело и клиента."}));
                    };
                    let controlled = case.mode == Some(Mode::Monitor);
                    if action == Action::Stop {
                        let mut case = case;
                        case.mode = Some(Mode::MailOnly);
                        case.archive.stop();
                        let view = case.view(&tx, self.as_of, false)?;
                        case.save(tx)?;
                        return Ok(view);
                    }
                    if (action == Action::Poll && !controlled)
                        || (action == Action::Monitor && controlled && case.kad.success().is_some())
                        || (action == Action::Mail && case.mode.is_none())
                    {
                        return case.view(&tx, self.as_of, false);
                    }
                    let source = if action == Action::Mail {
                        Source::Mail
                    } else {
                        Source::Kad
                    };
                    (source, Some(case))
                }
            };
            if source == Source::Kad && tx.paused_since()?.is_some() {
                return self.paused_view(tx, saved);
            }
            if let Some(raw) = reply {
                break (tx, source, saved, raw);
            }
            calls.push(source_name(source));
            if self.pages.is_none() {
                break (tx, source, saved, self.supplied(&self.query, source));
            }
            if self.action == Action::Monitor {
                generation = saved.as_ref().map(|case| case.archive.generation);
            }
            tx.finish()?;
            reply = Some(read(store)?);
        };
        let matches = match raw {
            Err(Failure::Confirmation(profile)) => {
                return self.confirmation(tx, saved, &profile);
            }
            Err(Failure::Unavailable(reason)) => return self.failed(tx, saved, reason),
            Ok(rows) => rows
                .into_iter()
                .map(Card::deserialize)
                .collect::<std::result::Result<Vec<_>, _>>()?,
        };
        if matches.iter().any(|c| c.profile.validate().is_err()) {
            if self.pages.is_some() {
                return self.failed(tx, saved, "требуется сверка реквизитов");
            }
            return Ok(json!({"warning": "Проверьте реквизиты найденных производств."}));
        }
        let [card] = matches.as_slice() else {
            return Ok(Self::choices(&matches));
        };
        let profile = &card.profile;
        let key = profile.link();
        let existing = match saved {
            Some(case) => Some(case),
            None => Case::read(&tx, &key)?,
        };
        if let Some(case) = &existing
            && source == Source::Kad
            && case.early_first_page(self.as_of)
        {
            let mut view = case.view(&tx, self.as_of, false)?;
            view["warning"] = json!(output::STALE);
            return Ok(view);
        }
        let first_open = existing.is_none();
        let mut case = match existing {
            Some(mut case) => {
                if !case.profile.same_case(profile) {
                    if self.pages.is_some() {
                        return self.failed(tx, Some(case), "реквизиты дела различаются");
                    }
                    return Ok(json!({"warning": "Реквизиты дела различаются. Требуется сверка."}));
                }
                if self.action == Action::Open {
                    if case.mode.is_none() {
                        case.mode = self.mode;
                    } else if case.mode == Some(Mode::Monitor) && case.kad.success().is_some() {
                        let view = case.view(&tx, self.as_of, false)?;
                        return Ok(self.preview(card, Some(case), view));
                    }
                } else if self.action == Action::Monitor {
                    case.mode = Some(Mode::Monitor);
                }
                case
            }
            None => {
                let Some(client) = self.client.as_ref() else {
                    return Ok(self.preview(card, None, self.choose(profile)));
                };
                if !profile.parties.iter().any(|p| p.id == *client) {
                    return Ok(self.preview(card, None, self.choose(profile)));
                }
                Case::initial(profile, client.clone(), self.mode)
            }
        };
        if self.action == Action::Open
            && matches!(self.pages, Some(Pages::Local(_)))
            && case.mode == Some(Mode::MailOnly)
            && let Ok(page) = Page::deserialize(&card.kad)
            && page.complete
            && page.error.is_none()
        {
            case.archive.fill_sections(&page);
        }
        if (source == Source::Mail || case.mode == Some(Mode::Monitor))
            && let Err(error) = case.process_page(&tx, self, card, source)
        {
            if self.pages.is_none() || legalflow_storage::is_database_error(&*error) {
                return Err(error);
            }
            // Не выдаём сообщения из незавершённой операции. Сбой фиксируем
            // на свежем состоянии, как и при запланированном чтении.
            drop(tx);
            let tx = store.case_session()?;
            let saved = Case::read(&tx, &key)?;
            if let Some(current) = &saved
                && case.archive.generation != current.archive.generation
            {
                return current.superseded(&tx, self.as_of);
            }
            let reason = "карточка не принята, требуется сверка";
            if first_open && saved.is_none() {
                let clean = Case::initial(profile, case.client, self.mode);
                return self.record_failure(tx, clean, reason);
            }
            // Ссылка с одним идентификатором или поиск уже привели к
            // проверенному производству. После отката сверяем тот же выбор.
            if self.action == Action::Open
                && self.mode == Some(Mode::Monitor)
                && let Some(mut current) = saved
            {
                if current.mode.is_none()
                    && current.client == case.client
                    && current.profile.same_case(profile)
                {
                    current.mode = Some(Mode::Monitor);
                    return self.record_failure(tx, current, reason);
                }
                let view = current.view(&tx, self.as_of, false)?;
                return Ok(self.preview_error(view, Some(&current), reason));
            }
            return self.failed(tx, saved, reason);
        }
        case.put(&tx)?;
        let view = case.view(&tx, self.as_of, false)?;
        tx.finish()?;
        if self.action == Action::Open && case.mode != Some(Mode::Monitor) {
            return Ok(self.preview(card, Some(case), view));
        }
        Ok(view)
    }
}

impl Case {
    fn save(&self, tx: CaseSession<'_>) -> Result<()> {
        self.put(&tx)?;
        tx.finish()
    }

    fn put(&self, tx: &CaseSession<'_>) -> Result<()> {
        tx.put(&self.profile.link(), &serde_json::to_string(self)?)
    }

    fn process_page(
        &mut self,
        tx: &CaseSession<'_>,
        req: &Request,
        card: &Card,
        source: Source,
    ) -> Result<()> {
        let raw = if source == Source::Kad {
            &card.kad
        } else {
            &card.mail
        };
        let page = match Page::deserialize(raw) {
            Ok(page) => page,
            Err(_) if req.pages.is_some() => Page::failure("история не распознана"),
            Err(error) => return Err(error.into()),
        };
        self.apply_page(tx, req, &card.profile, source, &page)
    }

    fn apply_page(
        &mut self,
        tx: &CaseSession<'_>,
        req: &Request,
        profile: &Profile,
        source: Source,
        page: &Page,
    ) -> Result<()> {
        let first = source == Source::Kad && self.kad.success().is_none();
        let stream = if source == Source::Kad {
            &mut self.kad
        } else {
            &mut self.mail
        };
        let name = source_name(source);
        if !stream.advance(page, source, req.as_of)? {
            return Ok(());
        }
        let live = matches!(req.pages, Some(Pages::Live));
        let notices = self.accept(tx, source, page, req.as_of, live)?;
        if source == Source::Kad {
            if req.pages.is_some() {
                self.archive.record(profile, page, live, &self.kad);
            }
            let mut profile = profile.clone();
            if req.pages.is_some() {
                profile.deadlines = std::mem::take(&mut self.profile.deadlines);
            }
            self.profile = profile;
        }
        self.reconcile_pdfs(tx, req)?;
        if !crate::notifications::queue_updates(tx, &req.chat)? {
            self.mail_updates.clear();
            for id in self.hearings(tx)? {
                tx.retire(&id)?;
            }
            return Ok(());
        }
        if first {
            return tx.queue_notice(&self.profile.link(), None);
        }
        for event in notices {
            if live && !event.belongs_to(&self.profile.proceeding_id) {
                continue;
            }
            let date = event.date.format("%d.%m.%Y");
            let text = format!("{}\n{name} · {date} · {}", event.heading(self), event.title);
            if req.action == Action::Inbox {
                self.mail_updates.push((event.id, text));
            } else {
                tx.queue_notice(&self.profile.link(), Some(&text))?;
            }
        }
        Ok(())
    }
}

fn denied() -> Value {
    json!({"warning":"Нет разрешения на отправку.", "calls":[], "received":[]})
}

pub fn run(
    path: &OsStr,
    db: &Path,
    pages: Option<Pages>,
    folder: Option<&Path>,
    mail: Option<&Path>,
) -> std::result::Result<String, String> {
    let worker = path == "-";
    let raw = if worker {
        let mut buf = Vec::new();
        std::io::stdin().lock().read_to_end(&mut buf).map_err(|_| "Проверьте формат примера дела.")?;
        buf
    } else {
        std::fs::read(path).map_err(|_| "Не удалось открыть пример дела.")?
    };
    let mut value: serde_json::Value = serde_json::from_slice(&raw).map_err(|_| "Проверьте формат примера дела.")?;
    let telegram = value.as_object_mut().and_then(|o| o.remove("telegram"));
    let binding = value.as_object_mut().and_then(|o| o.remove("binding"));
    let mut req: Request = serde_json::from_value(value).map_err(|_| "Проверьте формат примера дела.")?;
    req.bot = telegram.as_ref().and_then(|v| crate::telegram_bot::BotApi::from_value(v).ok().flatten());
    if req.bot.is_none() && telegram.is_some() {
        return Err("Проверьте настройки Telegram.".into());
    }
    if let Some(b) = binding.as_ref().and_then(|v| v.as_object()) {
        req.binding = match (b.get("chat_id").and_then(|v| v.as_i64()), b.get("user_id").and_then(|v| v.as_i64())) {
            (Some(c), Some(u)) => Some((
                c,
                u,
                b.get("rebind").and_then(|v| v.as_bool()).unwrap_or(false),
            )),
            _ => return Err("Проверьте привязку чата.".into()),
        };
    }
    if worker != req.batch.is_some() || (worker && req.action != Action::Documents) {
        return Err("Неизвестное задание загрузки.".into());
    }
    req.background = worker;
    req.folder = folder.map(Path::to_owned);
    if let Some(dir) = mail {
        if !matches!(req.action, Action::Inbox | Action::MailFiles)
            || req.cards.is_some()
            || pages.is_some()
            || folder.is_some()
        {
            return Err("Для учебного ящика укажите inbox или mail_files.".into());
        }
        return req.inbox(db, dir);
    }
    if matches!(req.action, Action::Inbox | Action::MailFiles) {
        return Err("Укажите каталог учебного ящика.".into());
    }
    let saved = req.action == Action::Documents && pages.is_none() && req.cards.is_none();
    if !saved
        && (pages.is_some() == req.cards.is_some()
            || (pages.is_some() && req.action == Action::Mail))
    {
        return Err("Укажите один источник. Для почты нужен учебный JSON.".into());
    }
    req.pages = pages;
    let allowed = match req.action {
        Action::Documents if worker => req.chat.owner_channel(),
        Action::Schedule | Action::Mail | Action::Stop => req.chat.owner_channel(),
        _ => req.chat.permitted(),
    };
    let mut calls = Vec::new();
    let mut received = Vec::new();
    let mut alerts = Vec::new();
    let open_page = req.action == Action::Open && req.pages.is_some();
    if open_page
        && let Some(number) = req.query.strip_prefix(legalflow_kad::BY_NUMBER)
        && valid_number(number)
    {
        req.query = number.to_owned();
    }
    let number = req.action == Action::Open && valid_number(&req.query);
    let public = open_page && legalflow_kad::public_id(&req.query).is_some();
    let live = matches!(req.pages, Some(Pages::Live));
    let schedule = req.action == Action::Schedule;
    let mut result = if !allowed {
        json!({"warning": "Нет разрешения на отправку."})
    } else if !schedule && live && !legalflow_kad::live::valid_query(&req.query) {
        json!({"warning": "Укажите точный номер дела или ссылку КАД."})
    } else if !schedule && !number && !public && !valid_link(&req.query) {
        json!({"warning": "Проверьте номер или ссылку на карточку КАД."})
    } else {
        let (mut store, guard) = req
            .open_source(db)
            .map_err(|_| "Не удалось открыть базу. Для сайта КАД нужна отдельная база.")?;
        if !req.can_view(&mut store) {
            return Ok(denied().to_string());
        }
        let mut view = if req.stale(&mut store).map_err(|_| "Проверьте время КАД.")?
        {
            json!({"warning": "Время запроса раньше восстановления доступа к КАД."})
        } else if req.action == Action::Documents {
            drop(guard);
            req.download(db, &mut store, &mut calls, &mut received, None)
                .map_err(|_| "Не удалось завершить загрузку актов.")?
        } else {
            let mut view = if schedule {
                req.schedule(db, &mut store, guard)
                    .map_err(|_| "Не удалось завершить обход. Проверьте историю и очередь.")?
            } else {
                let mut view = req
                    .accept_source(&mut store, &mut calls, |db| req.lookup(db, &req.query))
                    .map_err(|_| "Не удалось обработать дело. Проверьте историю и очередь.")?;
                drop(guard);
                req.dispatch(&mut store, &mut view, &mut received)
                    .map_err(|_| "Не удалось завершить доставку. Проверьте историю попыток.")?;
                view
            };
            req.start_downloads(db, &mut store, &mut view);
            view
        };
        if !worker && !schedule {
            alerts = req
                .alerts(&mut store)
                .map_err(|_| "Проверьте журнал КАД.")?;
        }
        view["service_delivery"] = delivery::service_history(&mut store)
            .map_err(|_| "Не удалось открыть историю предупреждений.")?;
        if !req.can_view(&mut store) {
            return Ok(denied().to_string());
        }
        view
    };
    if !result["calls"].is_array() {
        result["calls"] = json!(calls);
        result["received"] = json!(received);
    }
    if let Some(messages) = result["received"].as_array_mut() {
        messages.extend(alerts.into_iter().map(|message| json!(message)));
    }
    serde_json::to_string_pretty(&result).map_err(|_| "Не удалось вывести отчёт.".into())
}

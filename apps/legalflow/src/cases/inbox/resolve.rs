//! Привязка почтовой записи к уже выбранному производству и акту.
//! Внутренний ключ заседания в письме не требуется. Результат, как и у
//! учебной страницы, поступает в общую историю заседаний.
use super::{Case, Notice, Page};
use crate::cases::history::{Event, Instance, Session};
use legalflow_hearings::{Decision, Status};
use legalflow_kad::pdf;
use legalflow_mail::{Change, Hearing, Original};
use legalflow_matching::History;

use Problem::{Act, Address, Card, Timing};

pub(super) enum Problem {
    Card,
    Timing,
    Act,
    Address,
}

impl Problem {
    pub fn message(&self) -> &'static str {
        match self {
            Card => "Сверьте производство, реквизиты акта и ссылку на оригинал.",
            Timing => "Сверьте прежнюю дату заседания и последовательность определений.",
            Act => "Проверьте вид, дату и принадлежность акта выбранному рассмотрению.",
            Address => "Проверьте принадлежность ссылки на документ этому делу и акту.",
        }
    }
}

type Check<T> = Result<T, Problem>;

fn session(id: &str, order: u32, change: &Change) -> Session {
    Session {
        id: id.into(),
        order,
        decision: match change {
            Change::Cancelled => Decision::Cancelled {},
            Change::Unclear => Decision::Unclear {},
            Change::Scheduled(local, zone, room) => Decision::Scheduled {
                local: *local,
                zone: zone.clone(),
                room: room.clone(),
            },
        },
        note: None,
        fingerprint: None,
    }
}

impl Case {
    pub(super) fn matches_notice(&self, notice: &Notice) -> bool {
        let p = &self.profile;
        let parties = |mut list: Vec<(String, String)>| {
            for (role, _) in &mut list {
                *role = role.to_lowercase();
            }
            list.sort();
            list
        };
        p.number == notice.number
            && p.court == notice.court
            && p.stage == notice.stage
            && parties(
                p.parties
                    .iter()
                    .map(|p| (p.role.clone(), p.name.clone()))
                    .collect(),
            ) == parties(notice.parties.clone())
    }

    pub(super) fn belongs(&self, notice: &Notice) -> Check<()> {
        if let Some(key) = &notice.proceeding
            && *key != self.profile.key()
        {
            return Err(Card);
        }
        if let Original::Link(url) = &notice.original {
            pdf::link(&self.profile.link(), &notice.event, url, false).map_err(|_| Address)?;
        }
        Ok(())
    }

    pub(super) fn section(&self, page: &Page, notice: &Notice) -> Check<Option<Instance>> {
        let explicit = notice.event.split_once(':').map(|(key, _)| key);
        if !self.archive.has_sections() {
            return explicit.is_none().then_some(None).ok_or(Act);
        }
        let id = page.current.as_deref().ok_or(Act)?;
        if notice.proceeding.is_some() && explicit != Some(id) {
            return Err(Act);
        }
        let section = page.sections.iter().find(|s| s.id == id).ok_or(Act)?;
        if section.stage != notice.stage || section.court != notice.court {
            return Err(Act);
        }
        Ok(Some(section.clone()))
    }

    pub(super) fn evidence<'a>(&'a self, page: &'a Page) -> impl Iterator<Item = &'a Event> {
        self.kad
            .history()
            .iter()
            .filter(|s| s.review.is_none())
            .map(|s| &s.event)
            .chain(&page.events)
    }

    pub(super) fn anchor<'a>(
        &'a self,
        page: &'a Page,
        instance: Option<&Instance>,
        notice: &Notice,
        histories: &[History],
    ) -> Check<&'a Session> {
        let Some(Hearing::Transfer { previous, change }) = &notice.hearing else {
            return Err(Timing);
        };
        let Change::Scheduled(next, zone, _) = change else {
            return Err(Timing);
        };
        if notice.date > next.date() {
            return Err(Timing);
        }
        let mut anchors = self.evidence(page).filter_map(|e| {
            let h = e.hearing.as_ref()?;
            let original = matches!(
                &h.decision, Decision::Scheduled { local, zone: z, .. }
                if local == previous && z == zone
            );
            let confirmed = histories.iter().any(|history| {
                history.hearing().identity().hearing_id == h.id
                    && history.confirms_time(&e.id, h.order, *previous, zone)
            });
            if (original || confirmed) && e.date < notice.date {
                return Some((e, h));
            }
            None
        });
        let (basis, anchor) = anchors.next().ok_or(Timing)?;
        if basis.instance.as_ref() != instance
            || anchors
                .any(|(e, h)| e.id != basis.id || h.id != anchor.id || h.order != anchor.order)
        {
            return Err(Timing);
        }
        Ok(anchor)
    }

    fn transfer(
        &self,
        page: &Page,
        id: &str,
        instance: Option<&Instance>,
        notice: &Notice,
        histories: &[History],
    ) -> Check<Session> {
        let anchor = self.anchor(page, instance, notice, histories)?;
        let Some(Hearing::Transfer { previous, change }) = &notice.hearing else {
            return Err(Timing);
        };
        let Change::Scheduled(_, zone, _) = change else {
            return Err(Timing);
        };
        // Прямой перенос с названной даты. Если такой акт уже есть,
        // берём его порядок. Не вставляем неизвестный акт между другими.
        let known = self
            .evidence(page)
            .filter(|e| e.id == id)
            .find_map(|e| e.hearing.as_ref());
        let order = if let Some(h) = known {
            if h.id != anchor.id || h.order <= anchor.order {
                return Err(Timing);
            }
            h.order
        } else {
            // Текущее время мог исправить юрист либо уточнить текст акта.
            // Ранее опознанный акт выше сохраняет свою привязку при повторе.
            for history in histories {
                let h = history.hearing();
                let same = h.identity().hearing_id == anchor.id;
                if same && h.current_order() == Some(anchor.order) {
                    if h.order_warning().is_some()
                        || !matches!(h.status(), Status::Scheduled(s) if s.matches_local(*previous, zone))
                    {
                        return Err(Timing);
                    }
                } else if !same
                    && matches!(h.status(), Status::Scheduled(s) if s.matches_local(*previous, zone))
                {
                    return Err(Timing);
                }
            }
            if self.evidence(page).any(|e| {
                e.hearing.as_ref().is_some_and(|h| {
                    h.id == anchor.id
                        && (h.order > anchor.order
                            || h.order == anchor.order
                                && h.decision != anchor.decision
                                && !histories.iter().any(|history| {
                                    history.hearing().identity().hearing_id == h.id
                                        && history.confirms_time(&e.id, h.order, *previous, zone)
                                }))
                })
            }) {
                return Err(Timing);
            }
            anchor
                .order
                .checked_add(1)
                .filter(|&n| n <= i32::MAX as u32)
                .ok_or(Timing)?
        };
        Ok(session(&anchor.id, order, change))
    }

    pub(super) fn resolve(
        &self,
        page: &Page,
        notice: &Notice,
        histories: &[History],
    ) -> Check<Event> {
        let instance = self.section(page, notice)?;
        let id = match &instance {
            Some(s) if notice.proceeding.is_none() => format!("{}:{}", s.id, notice.event),
            _ => notice.event.clone(),
        };
        let hearing = match &notice.hearing {
            Some(Hearing::Known {
                session: key,
                order,
                change,
            }) => Some(session(key, *order, change)),
            Some(Hearing::Transfer { .. }) => {
                Some(self.transfer(page, &id, instance.as_ref(), notice, histories)?)
            }
            None => None,
        };
        if let Some(section) = &instance {
            if let Some(h) = &hearing {
                let prefix = format!("{}_", section.id);
                if !h.id.starts_with(&prefix) || h.id == prefix {
                    return Err(Timing);
                }
            } else if notice.proceeding.is_none()
                && !self.evidence(page).any(|e| e.id == id)
                && page.sections.iter().any(|s| {
                    s.id != section.id && s.court == section.court && s.stage == section.stage
                })
            {
                return Err(Act);
            }
            if notice.proceeding.is_none()
                && self
                    .evidence(page)
                    .any(|e| e.id != id && e.id.rsplit(':').next() == Some(notice.event.as_str()))
            {
                return Err(Act);
            }
        }
        let new = Event {
            id,
            date: notice.date,
            title: notice.title.clone(),
            published: None,
            document_kind: String::new(),
            pdfs: Vec::new(),
            instance,
            hearing,
        };
        for old in self.evidence(page).filter(|e| e.id == new.id) {
            if !old.compatible(&new) {
                return Err(Act);
            }
        }
        Ok(new)
    }

    pub(super) fn add_notice(
        &mut self,
        page: &mut Page,
        notice: &Notice,
        new: Event,
    ) -> Check<&'static str> {
        let known = page
            .events
            .iter()
            .any(|old| old.id == new.id && (old.hearing == new.hearing || new.hearing.is_none()));
        let kad = self
            .kad
            .history()
            .iter()
            .any(|s| s.event.id == new.id && s.review.is_none());
        self.archive
            .record_mail(&self.profile, page, &new, notice)
            .ok_or(Card)?;
        if !known {
            page.events.push(new);
        }
        Ok(if kad {
            "Уже известно из КАД"
        } else if known {
            "Повтор письма"
        } else {
            "Добавлено"
        })
    }
}

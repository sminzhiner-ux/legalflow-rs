"""Только текст страниц. Не знает ни дела, ни эталона, ни действующей даты."""

from dataclasses import dataclass
from datetime import date, time
import re

from language import HOUR, ISSUED_SET, SERVED_APPOINTMENT, SERVICE, different_subjects, normalize
from orders import instructions
from timing import (
    DAY, after_break, clocks, connected, dates, paired_move, repeat_end, reschedule, rooms, source_date,
)


@dataclass(frozen=True)
class Finding:
    kind: str
    page: int
    quote: str
    day: date | None = None
    at: time | None = None
    previous: date | None = None
    zone: str | None = None
    room: str | None = None
    reason: str | None = None
    continuation: str | None = None
    prefix: str | None = None
    note: tuple[int, str] | None = None


CONDITIONAL = "Распоряжение зависит от условия"
MOSCOW = re.compile(r"\b(?:мск|по москве|московск\w* врем\w*|время московское)\b")
PLACES = {
    "Самара": r"\b(?:самарск\w* врем\w*|время самарское|время в (?:г\. )?самаре)\b",
    "Тюмень": r"\b(?:тюменск\w* врем\w*|время тюменское|время в (?:г\. )?тюмени)\b",
    "Иркутск": r"\b(?:иркутск\w* врем\w*|время иркутское|время в (?:г\. )?иркутске)\b",
}


def timezone(text):
    """Сохраняем явное указание суда. По адресу или смещению время не пересчитываем."""
    if text.endswith("(время"):
        return None, "Оборвано указание часового пояса"
    if re.search(r"\([^()]*\bмск\s*$", text):
        return None, "Неясно смещение относительно Москвы"
    zones = {place for place, pattern in PLACES.items() if re.search(pattern, text)}
    for m in MOSCOW.finditer(text):
        tail = text[m.end():].lstrip().replace("−", "-").replace("–", "-")
        tail = re.sub(r"^плюс\b", "+", tail)
        tail = re.sub(r"^минус\b", "-", tail)
        if not tail.startswith(("+", "-")):
            zones.add("Москва")
            continue
        offset = re.match(r"([+-])\s*(\d{1,2})(?![\d:.,]\d|\d)(?=\b|ч)", tail)
        if not offset or int(offset[2]) > 9:
            return None, "Неясно смещение относительно Москвы"
        zones.add("МСК" + offset[1] + str(int(offset[2])))
    if len(zones) > 1:
        return None, "Несколько указаний часового пояса"
    if zones:
        return zones.pop(), None
    if re.search(r"\b(?:местн\w* врем\w*|время местное)\b", text):
        return "Местное без уточнения пояса", None
    return None, None


def events(order, previous):
    kind, number, quote = order.kind, order.page, order.quote
    text = normalize(" ".join((order.prefix or "", quote, order.continuation or "")))

    def check(reason):
        return [Finding(kind, number, quote, reason=reason, continuation=order.continuation,
                        prefix=order.prefix, note=order.note)]

    if order.disputed_note:
        return check("Неясно, относится ли сноска к этому заседанию")
    if order.conditional:
        return check(CONDITIONAL)
    if not order.ordered:
        return check("Не найдена резолютивная часть")
    if kind == "conflict":
        return check("Несколько распоряжений в одном предложении")
    try:
        if kind == "set" and (notice := ISSUED_SET.search(text)):
            text = text[notice.end():]
        if kind == "break":
            text, previous = after_break(text, previous)
            if not text:
                return check("Не установлено окончание перерыва")
        if kind == "move":
            text, previous, reason = reschedule(text, previous)
            if reason:
                return check(reason)
        days = dates(text)
        times = clocks(text, days)
        # Дата обжалуемого акта не задаёт ни старое, ни новое заседание.
        days = [(m, d) for m, d in days if not re.search(
            r"\b(?:решени[ея]|определени[ея]|постановлени[ея]|приказ[а]?)\b[^,;]{0,110}\bот $",
            text[:m.start()]
        )]
    except ValueError:
        return check("Невозможная дата или время")
    if not days:
        return check("Не установлена полная дата")
    if kind == "break" and repeat_end(text, days, times):
        days, times = days[:1], times[:1]
    if len(days) != 1:
        return check("Несколько возможных дат")
    if len(times) > 1 and not (kind == "move" and paired_move(text, days[0][0], times)):
        return check("Несколько указаний времени")
    if not times and kind != "cancel":
        return check("Не установлено время до минуты")
    if times and not connected(text, kind, days[0][0], times[0][0]):
        return check("Неясна связь даты и времени")
    places = rooms(text)
    if len(places) > 1:
        return check("Указано несколько залов")
    zone, reason = timezone(text)
    if reason:
        return check(reason)
    return [Finding(kind, number, quote, days[0][1], moment,
                    previous, zone, next(iter(places), None), continuation=order.continuation,
                    prefix=order.prefix)
            for _, moment in times or [(None, None)]]


def without_repeated_service(found, pages):
    """Поручение известить лиц может сокращённо повторять одно назначение суда."""
    direct, notices = {}, {}
    for i, f in enumerate(found):
        if f.kind != "set" or f.reason or f.day is None or f.at is None:
            continue
        text = normalize(" ".join((f.quote, f.continuation or "")))
        service = SERVICE.match(text)
        mention = service or SERVED_APPOINTMENT.match(text)
        # Для повтора нужны явные формулировки с обеих сторон. Неизвестный
        # вид или уточнение после даты нельзя считать обычным заседанием.
        if not mention or re.search(r"\bпредварительн\w*\b", text[mention.end():]):
            continue
        key = f.day, f.at, bool(mention["preliminary"])
        if service:
            notices[i] = key
        else:
            direct.setdefault(key, []).append(f)
    if not notices or not direct or different_subjects(normalize(" ".join(pages))):
        return found
    repeats = set()
    for i, key in notices.items():
        matches = direct.get(key, [])
        if len(matches) != 1:
            continue
        # Не теряем дополнительные или противоречивые сведения из извещения.
        notice, order = found[i], matches[0]
        if notice.zone in (None, order.zone) and notice.room in (None, order.room):
            repeats.add(i)
    return [f for i, f in enumerate(found) if i not in repeats]


def recognize(pages: tuple[str, ...], *, dictionary=True) -> list[Finding]:
    orders = list(instructions(pages, dictionary))
    previous = None
    if len(orders) == 1 and orders[0].kind in ("break", "move"):
        previous = source_date(pages, orders[0])
    found = [event for order in orders for event in events(order, previous)]
    if not found:
        found = list(video_notice(pages))
    return without_repeated_service(found, pages) if len(found) > 1 else found


VIDEO = re.compile(r"\b(?:вкс|видео[\s-]*(?:конференц|связ)\w*)")


def video_notice(pages):
    """Просьба обеспечить участие не подтверждает место и время суда."""
    for number, page in enumerate(pages, 1):
        text = normalize(page)
        if not VIDEO.search(text) or "заседани" not in text:
            continue
        try:
            moments = [m for m, _ in clocks(text, dates(text))]
        except ValueError:
            # При повреждённых реквизитах также можно только попросить сверку.
            moments = HOUR.finditer(text)
        for clock in moments:
            vicinity = text[max(0, clock.start() - 360):clock.end() + 360]
            if not DAY.search(vicinity) or "заседани" not in vicinity:
                continue
            # Цитата сохраняет исходный регистр, пробелы и переводы строк.
            for stamp in HOUR.finditer(page.lower()):
                if normalize(stamp[0]) == clock[0]:
                    quote = page[max(0, stamp.start() - 600):stamp.end() + 450].strip()
                    yield Finding("set", number, quote,
                                  reason="Сверьте время суда и место участия по видеосвязи")
                    break
            break

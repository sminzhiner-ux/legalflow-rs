"""Только текст страниц. Не знает ни дела, ни эталона, ни действующей даты."""

from dataclasses import dataclass
from datetime import date, time
import re

from orders import AFTER, CORRECTION, ISSUED, additional_forms, instructions, normalize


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


MONTHS = "января февраля марта апреля мая июня июля августа сентября октября ноября декабря".split()
DAY = re.compile(
    r"(?<!\d)[«\"]?(\d{1,2})[»\"]?(?:\s*[./-]\s*(\d{1,2})\s*[./-]|\s*("
    + "|".join(MONTHS) + r")\s*)\s*((?:19|20)\d\d)(?!\d)"
)
HOUR = re.compile(
    r"(?<!\d)(\d{1,2})\s*(?:ч(?:ас(?:а|ов)?)?\.?|[:.-])\s*(\d{2})(?!\d)"
)
ROOM = re.compile(
    r"\b(?:зал[ае]?\.?(?:\s+(?:(?:судебн\w+ )?заседани[яй]|с/з|\(каб\.\)))?|"
    r"каб(?:инет[ае]?)?\.?)"
    r"\s*№?\s*(\d+(?:[./-]\d+)*[а-яa-z]?)\b(?![./-]\d)"
)
MOSCOW = re.compile(r"\b(?:мск|по москве|московск\w* врем\w*|время московское)\b")
PLACES = {
    "Самара": r"\b(?:самарск\w* врем\w*|время самарское|время в (?:г\. )?самаре)\b",
    "Тюмень": r"\b(?:тюменск\w* врем\w*|время тюменское|время в (?:г\. )?тюмени)\b",
    "Иркутск": r"\b(?:иркутск\w* врем\w*|время иркутское|время в (?:г\. )?иркутске)\b",
}
SOURCE_DAY = re.compile(
    r"\b(?:в (?:судебном )?заседании(?: суда)?(?: от)?|судебное заседание состоялось|"
    r"(?:из протокола|к протоколу) судебного заседания(?: от)?)\s*$"
)


def timezone(text):
    """Сохраняем явное указание суда. По адресу или смещению время не пересчитываем."""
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


def dates(text):
    result = []
    for m in DAY.finditer(text):
        d, mth, word, year = m.groups()
        month = int(mth) if mth else MONTHS.index(word) + 1
        result.append((m, date(int(year), month, int(d))))
    return result


def clocks(text, days):
    result = []
    for m in HOUR.finditer(text):
        if any(day.start() < m.end() and day.end() > m.start() for day, _ in days):
            continue
        if any(room.start() < m.start() < room.end() for room in ROOM.finditer(text)):
            continue
        left = text[:m.start()]
        if re.search(r"(?:№|\bзал[ае]?|\bкаб\.?|\bдел[уао])\s*$", left):
            continue
        if re.search("[.-]", m[0]) and "ч" not in m[0]:
            if not re.search(r"\b(?:в|на|до)\s*$", left) and not re.match(
                r"\s*(?:ч|мин)", text[m.end():]
            ):
                continue
        result.append((m, time(int(m[1]), int(m[2]))))
    return result


def source_date(text):
    """Только прямое указание на прежнее заседание, а не дата составления акта."""
    candidates = []
    for m in DAY.finditer(text):
        if SOURCE_DAY.search(text[max(0, m.start() - 65):m.start()]):
            try:
                candidates.append(dates(m[0])[0][1])
            except ValueError:
                return None
    return candidates[0] if len(candidates) == 1 else None


def reschedule(text, previous):
    if CORRECTION.search(text):
        pair = re.search(r"\bвместо\b(.+?)\b(?:читать|считать)\b", text)
        if not pair:
            return text, None, "Неясно, какая дата заменяет прежнюю"
        old = dates(pair[1])
        if len(old) != 1:
            return text, None, "Не установлена полная дата"
        return text[pair.end():], old[0][1], None

    issued = ISSUED.search(text)
    if issued:
        text = text[issued.end():]
    past = re.search(r"\bотложено на\b", text)
    if past:
        text = text[past.end():]
    days = dates(text)
    if not days:
        return text, previous, None
    first, day = days[0]
    before = text[:first.start()]
    if re.search(r"(?:\bс|назначенн\w*\s+на)\s*$", before):
        if len(days) == 1:
            return text, None, "Не установлена новая дата"
        if len(days) == 2:
            between = text[first.end():days[1][0].start()]
            separators = list(re.finditer(r"\bна\s+", between))
            if len(separators) == 1 and not re.search(r"\b(?:или|либо)\b", between):
                return text[first.end()+separators[0].end():], day, None
        return text, None, "Неясно, какая дата заменяет прежнюю"
    return text, previous, None


def after_break(text):
    # Ищем окончание перерыва, а не время начала заседания или дату протокола.
    marker = re.search(r"\bперерыв(?:е)?\b", text)
    if marker:
        text = text[marker.end():]
    if re.search(r"\bне (?:будет|возобновится|продолжится)\b", text):
        return None
    end = re.search(r"\bдо\s+", text)
    continued = AFTER.search(text)
    if continued and (not end or continued.start() < end.start()):
        return text[continued.end():]
    if end and not re.search(
        r"\b(?:представить|предоставить|направить|подать|срок|поступления)\b", text[:end.start()]
    ):
        return text[end.end():]
    return None


def event(order, previous):
    kind, number, quote = order.kind, order.page, order.quote
    text = normalize(quote)

    def check(reason):
        return Finding(kind, number, quote, reason=reason)

    if order.conditional:
        return check("Распоряжение зависит от условия")
    if not order.ordered:
        return check("Не найдена резолютивная часть")
    if kind == "conflict":
        return check("Несколько распоряжений в одном предложении")
    if kind == "break":
        text = after_break(text)
        if not text:
            return check("Не установлено окончание перерыва")
    try:
        if kind == "move":
            text, previous, reason = reschedule(text, previous)
            if reason:
                return check(reason)
        days = dates(text)
        times = clocks(text, days)
        if len(days) > 1 and kind in ("set", "move"):
            # Дата обжалуемого решения не является датой предыдущего заседания.
            days = [(m, d) for m, d in days if not re.search(
                r"\b(?:решение|решения|определение|постановление) [^,;]{0,90}\bот $",
                text[:m.start()]
            )]
    except ValueError:
        return check("Невозможная дата или время")
    if not days:
        return check("Не установлена полная дата")
    if len(days) != 1:
        return check("Несколько возможных дат")
    if len(times) > 1:
        return check("Несколько указаний времени")
    if not times and kind != "cancel":
        return check("Не установлено время до минуты")
    if times:
        a, b = sorted((days[0][0], times[0][0]), key=lambda m: m.start())
        link = text[a.end():b.start()]
        if (len(link) > 60 or re.search(r"\b(?:представить|направить|срок|или)\b", link)
                or (kind != "break" and re.search(r"\bдо\b", link))):
            return check("Неясна связь даты и времени")
    rooms = set(ROOM.findall(text))
    if len(rooms) > 1:
        return check("Указано несколько залов")
    zone, reason = timezone(text)
    if reason:
        return check(reason)
    return Finding(kind, number, quote, days[0][1], times[0][1] if times else None,
                   previous, zone, next(iter(rooms), None))


def recognize(pages: tuple[str, ...], *, dictionary: bool) -> list[Finding]:
    orders = list(instructions(pages, dictionary))
    previous = None
    if len(orders) == 1 and orders[0].kind in ("break", "move"):
        previous = source_date(normalize(" ".join(pages)))
    return [event(order, previous) for order in orders]

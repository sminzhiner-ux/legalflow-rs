"""Проверка эталона, без доступа к ответам сравниваемых вариантов.

Идём от всех пар дата-время на страницах к распоряжению, в том числе при
отсутствии предварительной метки. Учитываем только согласие двух чтений.
"""

from collections import Counter
from dataclasses import dataclass
from datetime import date, datetime, time
from io import BytesIO
import re

from pypdf import PdfReader


@dataclass(frozen=True)
class Target:
    kind: str
    page: int
    day: date
    at: time | None

    def stamp(self):
        return self.page, self.day, self.at


@dataclass(frozen=True)
class Audit:
    events: tuple[Target, ...]
    checked: int
    supported: int
    exclusion: str | None


MONTHS = "января февраля марта апреля мая июня июля августа сентября октября ноября декабря".split()
DATE = re.compile(
    r"(?<!\d)[«\"]?(\d{1,2})[»\"]?(?:[./-](\d{1,2})[./-]|("
    + "|".join(MONTHS) + r"))((?:19|20)\d\d)(?!\d)"
)
CLOCK = re.compile(
    r"(?<![\d.])(\d{1,2})(?:ч(?:ас(?:а|ов)?)?\.?|[:.-])(\d\d)(?!\d|[./-]\d)"
)
RULING = re.compile(r"(?:определил|постановил|решил)[аио]?:?")
ACTIONS = re.compile(
    r"(?P<move>отложить|перенести|изменить(?:дату|время))"
    r"|(?P<cancel>отменить|снятьсрассмотрения)"
    r"|(?P<break_>объявить(?:в.{0,70}?)?перерыв|перерывобъявить)"
    r"|(?P<set>назначить)"
)
OBJECT = re.compile(r"заседани|слушани|разбирательств|рассмотрени")
BLOCKED = re.compile(r"просит|отказать|безудовлетворения|неподлежит|возразил|просьб")
# В том числе неразобранные и неразмеченные акты с возможным распоряжением.
SUSPECT = re.compile(r"назнач|отлож|перен[ое]|отмен|объяв\w{0,15}перерыв|возобнов|снять|перерывдо")


def compact(page):
    text = page.lower().replace("ё", "е").replace("\u00ad", "")
    return re.sub(r"\s+", "", re.sub(r"(?<=\d)\s+(?=\d)", "_", text))


def moments(page):
    days, times = [], []
    for match in DATE.finditer(page):
        d, m, name, y = match.groups()
        try:
            days.append((match, date(int(y), int(m) if m else MONTHS.index(name) + 1, int(d))))
        except ValueError:
            continue
    for match in CLOCK.finditer(page):
        if any(m.start() <= match.start() < m.end() for m, _ in days):
            continue
        try:
            times.append((match, time(*map(int, match.groups()))))
        except ValueError:
            continue
    return days, times


def near(day, clock, text):
    a, b = sorted((day, clock), key=lambda m: m.start())
    return bool(re.fullmatch(
        r"(?:года|год|г|минуты?|мин|мск|в|к|на|по|местному|времени|часов|[().,;_-])*",
        text[a.end():b.start()],
    ))


def by_page(pages):
    return [moments(compact(p)) for p in pages]


def uncertainty(pages):
    text = "\f".join(compact(p) for p in pages)
    marks = list(RULING.finditer(text))
    if not marks:
        return "no_heading"
    tail = text[marks[-1].end():]
    if not ACTIONS.search(tail):
        return "indirect"
    if not CLOCK.search(tail):
        return "no_clock"
    return "link"


def scan(pages):
    """Отметить и сомнительные случаи, даже если в CSV и в выдаче их нет."""
    texts = [compact(p) for p in pages]
    whole = "\f".join(texts)
    marks = list(RULING.finditer(whole))
    start = marks[-1].end() if marks else 0
    orders = list(ACTIONS.finditer(whole, start))
    possible = False
    targets = []
    offset = 0
    for number, text in enumerate(texts, 1):
        days, times = moments(text)
        for day, value in days:
            pos = offset + day.start()
            if pos < start:
                continue
            before = whole[max(start, pos - 450):pos]
            clocks = [at for m, at in times if near(day, m, text)]
            if OBJECT.search(before) and clocks:
                possible = True
            action = next((a for a in reversed(orders) if a.end() <= pos), None)
            if not action or pos - action.end() > 400:
                continue
            context = whole[max(start, action.start() - 90):pos]
            kind = action.lastgroup.removesuffix("_")
            if kind != "break" and not OBJECT.search(context):
                continue
            possible = True
            if not marks or BLOCKED.search(context) or whole[:action.start()].endswith("не"):
                continue
            if kind == "cancel" and not clocks:
                clocks = [None]
            if len(clocks) == 1:
                targets.append(Target(kind, number, value, clocks[0]))
        offset += len(text) + 1
    tail = whole[start:]
    possible |= bool(SUSPECT.search(tail) and (OBJECT.search(tail) or "перерыв" in tail))
    return tuple(targets), possible


def read_again(data):
    try:
        reader = PdfReader(BytesIO(data))
        return tuple(page.extract_text() for page in reader.pages)
    except Exception:
        # Ошибка контрольного чтения отделена от неудачи основного извлечения.
        return ()


def verify(pages, other, labels):
    if not pages:
        return Audit((), 0, 0, "read")
    if len(other) != len(pages) or not all(p.strip() for p in other):
        return Audit((), 0, 0, "second_reader")
    primary, maybe = scan(pages)
    secondary, maybe_other = scan(other)
    original = Counter()
    for row in labels:
        stamp = datetime.fromisoformat(row["Местная дата и время"])
        original[int(row["Страница"]), stamp.date(), stamp.time()] += 1

    def on_page(data, page, day, at):
        if page < 1 or page > len(data):
            return False
        days, times = data[page - 1]
        return any(d == day for _, d in days) and any(t == at for _, t in times)

    a, b = by_page(pages), by_page(other)
    checked = sum(n for key, n in original.items() if on_page(a, *key) and on_page(b, *key))
    confirmed = Counter(t.stamp() for t in (Counter(primary) & Counter(secondary)).elements())
    supported = (confirmed & original).total()
    if checked != len(labels):
        reason = "label_evidence"
    elif supported != len(labels):
        reason = "label_context"
    elif Counter(primary) != Counter(secondary):
        reason = "disagreement"
    elif not primary and (maybe or maybe_other):
        reason = "uncertain"
    else:
        reason = None
    return Audit(primary, checked, supported, reason)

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
CLOCK = re.compile(r"(?<!\d)(\d{1,2})(?:ч(?:ас(?:а|ов)?)?\.?|[:.-])(\d\d)(?!\d)")
RULING = re.compile(r"(?:определил|постановил|решил)[аио]?:?")
ACTIONS = re.compile(
    r"(?P<move>отложить|перенести|изменить(?:дату|время)|(?:отложен|перенесен)[оаы])"
    r"|(?P<cancel>отменить|отменен[оаы]|снятьсрассмотрения)"
    r"|(?P<break_>объяв(?:ить|лен)(?:в.{0,70}?)?перерыв|перерывобъяв(?:ить|лен))"
    r"|(?P<set>назначить|назначен[аоы])"
)
OBJECT = re.compile(r"заседани|слушани|разбирательств|рассмотрени")
BLOCKED = re.compile(
    r"просит|просил|просят|прошу|отказат|отклонить|безудовлетворения|неподлежит|возразил|"
    r"просьб|был[оаи]назначен|не(?:назначить|перенести|отложить|отменить|объявить)|"
    r"отменить(?:ранее)?(?:вынесенное)?(?:судебное)?(?:определение|решение|постановление)"
)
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
        if any(m.start() < match.end() and match.start() < m.end() for m, _ in days):
            continue
        try:
            times.append((match, time(*map(int, match.groups()))))
        except ValueError:
            continue
    return days, times


def near(day, clock, text, kind):
    a, b = sorted((day, clock), key=lambda m: m.start())
    between = text[a.end():b.start()]
    if kind == "break":
        between = between.removesuffix("до")
    return bool(re.fullmatch(
        r"(?:года|год|г|минуты?|мин|мск|в|к|на|по|местному|времени|часов|[().,_-])*",
        between,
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


def classify(unit, number, ordered):
    """В одном пункте допускаем только одну надёжно связанную цель."""
    if BLOCKED.search(unit):
        return None, False
    actions = list(ACTIONS.finditer(unit))
    days, times = moments(unit)
    obj = OBJECT.search(unit) or "перерыв" in unit
    if not obj:
        return None, False
    if not actions:
        return None, bool(SUSPECT.search(unit) or (days and times))
    if not ordered or len(actions) != 1 or not days:
        return None, True
    kind = actions[0].lastgroup.removesuffix("_")
    if kind != "break" and not OBJECT.search(unit):
        return None, True

    # В формуле «с ... на ...» исходная дата не является вторым ответом.
    lead = unit[:days[0][0].start()]
    if kind == "move" and (lead.endswith("с") or re.search(r"назначенн.{1,3}на$", lead)):
        if len(days) != 2:
            return None, True
        left, right = days[0][0], days[1][0]
        if not unit[left.end():right.start()].endswith("на"):
            return None, True
        days = days[1:]
        times = [(m, t) for m, t in times if m.start() > right.end()]
    if len(days) != 1 or len(times) > 1:
        return None, True
    day, value = days[0]
    if not times and kind == "cancel":
        return Target(kind, number, value, None), False
    if not times or not near(day, times[0][0], unit, kind):
        return None, True
    return Target(kind, number, value, times[0][1]), False


def scan(pages):
    """В том числе пункты без меток рядом с уже подтверждёнными."""
    texts = []
    for page in pages:
        separated = re.sub(
            r"(?<=[.!?])\s+(?=[А-ЯЁ][а-яё]{3,}|\d{1,2}[.)]\s)|\n\s*(?=\d{1,2}[.)]\s)",
            ";", page,
        )
        texts.append(compact(separated))
    marks = [(i, m.end()) for i, text in enumerate(texts) for m in RULING.finditer(text)]
    start, position = marks[-1] if marks else (0, 0)
    uncertain = False
    targets = []
    for i in range(start, len(texts)):
        body = texts[i][position if i == start else 0:]
        for unit in body.split(";"):
            target, pending = classify(unit, i + 1, bool(marks))
            uncertain |= pending
            if target:
                targets.append(target)
    return tuple(targets), uncertain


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
    elif maybe or maybe_other:
        reason = "partial" if primary else "uncertain"
    else:
        reason = None
    return Audit(primary, checked, supported, reason)

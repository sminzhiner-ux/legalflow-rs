"""Только текст страниц. Не знает ни дела, ни эталона, ни действующей даты."""

from dataclasses import dataclass
from datetime import date, time
from functools import cache
import re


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


def spaced(word):
    return r"\s*".join(word)


HEADING = re.compile(
    r"\b(?:" + "|".join(map(spaced, ("определил", "постановил", "решил")))
    + r")(?:\s*[аио])?\b[ \t]*(?::|$)", re.I | re.M
)
NOTICE = re.compile(
    r"^[ \t]*(?:объявление|извещение)\s+о\s+перерыве"
    r"(?:\s+в\s+судебном\s+заседании)?[ \t]*[.:]?[ \t]*$", re.M | re.I
)
BOUNDARY = re.compile(
    r"(?<=[;!?])\s+|(?<=\.)\s+(?=[А-ЯЁ][а-яё]{3,}\b|\d{1,2}[.)]\s+)|"
    r"\n[ \t]*(?=\d{1,2}[.)]\s+)"
)
ACTION = {
    "назначить": "set", "отложить": "move", "перенести": "move",
    "изменить": "move", "отменить": "cancel", "объявить": "break", "объявлен": "break",
}
OBJECTS = {"заседание", "слушание", "разбирательство", "рассмотрение"}
IGNORE = re.compile(
    r"\b(?:просит|просят|прошу|просил[аи]?|просим|просьб\w*|ходатайству\w*|"
    r"отказ\w*|отклон\w*|вправе|может|предлаг\w*)\b|"
    r"без\s+(?:удовлетворения|рассмотрения)|"
    r"\bне\s+(?:назнач|перен|отлож|отмен|объяв|измен)"
)
MONTHS = "января февраля марта апреля мая июня июля августа сентября октября ноября декабря".split()
DAY = re.compile(
    r"(?<!\d)[«\"]?(\d{1,2})[»\"]?(?:\s*[./-]\s*(\d{1,2})\s*[./-]|\s*("
    + "|".join(MONTHS) + r")\s*)\s*((?:19|20)\d\d)(?!\d)"
)
HOUR = re.compile(
    r"(?<!\d)(\d{1,2})\s*(?:ч(?:ас(?:а|ов)?)?\.?|[:.-])\s*(\d{2})(?!\d)"
)
ROOM = re.compile(r"\bзал(?:е|а)?(?:\s+судебных\s+заседаний)?\s*№?\s*(\d+[а-я]?)\b")
MOSCOW = re.compile(r"\b(?:мск|по\s+москве|московск\w*\s+врем\w*|время\s+московское)\b")


@cache
def vocabulary(dictionary):
    """Добавляем только словарные формы заданных лемм, без разбора имён и догадок."""
    actions = ACTION.copy()
    nouns = OBJECTS | {"заседания", "заседании"}
    if dictionary:
        from pymorphy3 import MorphAnalyzer
        from pymorphy3.units import DictionaryAnalyzer

        morph = MorphAnalyzer(units=[DictionaryAnalyzer()], probability_estimator_cls=None)
        for lemma in OBJECTS | ACTION.keys():
            for parse in morph.parse(lemma):
                if parse.normal_form != lemma:
                    continue
                for form in parse.lexeme:
                    if form.tag.POS == "NOUN" and lemma in OBJECTS:
                        nouns.add(form.word)
                    elif form.tag.POS == "PRTS" and lemma in ACTION:
                        actions[form.word.replace("ё", "е")] = ACTION[lemma]
    return actions, nouns


def paragraphs(pages):
    marks = [(i, m.end()) for i, page in enumerate(pages, 1) for m in HEADING.finditer(page)]
    notice = NOTICE.search(pages[0]) if pages and not marks else None
    first, pos = marks[-1] if marks else (1, notice.end() if notice else 0)
    for number in range(first, len(pages) + 1):
        page = pages[number - 1][pos if number == first else 0:]
        for clause in BOUNDARY.split(page):
            if clause.strip():
                yield number, clause.strip(), bool(marks), bool(notice)


def additional_forms(quote):
    """По каким группам слов отличается покрытие цитаты, без выдачи самих слов."""
    words = set(re.findall("[а-я]+", quote.lower().replace("ё", "е")))
    verbs, nouns = vocabulary(False)
    expanded_verbs, expanded_nouns = vocabulary(True)
    verb = bool(words & (expanded_verbs.keys() - verbs.keys()))
    noun = bool(words & (expanded_nouns - nouns))
    if verb:
        return "both" if noun else "participle"
    return "noun" if noun else "neither"


def action(text, dictionary):
    actions, nouns = vocabulary(dictionary)
    words = re.findall("[а-я]+", text)
    if IGNORE.search(text) or re.search(
        r"\b(?:отменить|назначить|отложить)\s+(?:(?:ранее|вынесенное|судебное)\s+)*"
        r"(?:определение|постановление|решение|экспертизу|исполнение)\b",
        text,
    ):
        return None
    if ("отменено" in words and
            {"определение", "решение", "постановление"}.intersection(words)):
        return None
    kinds = []
    for w in words:
        if w not in actions:
            continue
        if w not in ACTION and {"было", "были", "ранее", "прежде"}.intersection(words):
            continue
        if w == "изменить" and not re.search(r"\b(?:дату|время)\b", text):
            continue
        kind = actions[w]
        if kind == "break":
            if "перерыв" not in words:
                continue
        elif not nouns.intersection(words):
            continue
        kinds.append(kind)
    if not kinds:
        return None
    if len(kinds) == 1:
        return kinds[0]
    if kinds == ["move", "set"] and " и назначить" in text:
        return "move"
    return "conflict"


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


def event(kind, number, quote, text, ordered):
    def check(reason):
        return Finding(kind, number, quote, reason=reason)

    if not ordered:
        return check("Не найдена резолютивная часть")
    if re.search(r"\b(?:если|в случае|при условии)\b", text):
        return check("Распоряжение зависит от условия")
    if kind == "conflict":
        return check("Несколько распоряжений в одном предложении")
    if kind == "break":
        end = re.search(r"\bперерыв\s+(?:(?:объявлен|объявить)\s+)?до\s+", text)
        if not end:
            return check("Не установлено окончание перерыва")
        text = text[end.end():]
    try:
        days = dates(text)
        times = clocks(text, days)
    except ValueError:
        return check("Невозможная дата или время")
    if not days:
        return check("Не установлена полная дата")
    previous = None
    if kind == "move":
        left = text[:days[0][0].start()]
        old = re.search(r"(?:\bс|назначенн\w*\s+на)\s*$", left)
        if old and len(days) == 2:
            first, second = (d[0] for d in days)
            if not re.search(r"\bна\s*$", text[first.end():second.start()]):
                return check("Неясно, какая дата заменяет прежнюю")
            previous = days.pop(0)[1]
            times = [(m, t) for m, t in times if m.start() > second.end()]
        elif old:
            return check("Не установлена новая дата")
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
    return Finding(
        kind, number, quote, days[0][1], times[0][1] if times else None, previous,
        "Москва" if MOSCOW.search(text) else None, next(iter(rooms), None),
    )


def recognize(pages: tuple[str, ...], *, dictionary: bool) -> list[Finding]:
    results = []
    for number, quote, ordered, notice in paragraphs(pages):
        text = " ".join(quote.lower().replace("ё", "е").split())
        kind = action(text, dictionary)
        if kind:
            results.append(event(kind, number, quote, text, ordered or (notice and kind == "break")))
    return results

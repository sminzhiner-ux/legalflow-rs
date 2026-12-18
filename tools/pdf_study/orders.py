"""Границы распоряжения и связь соседних фраз. Здесь нет расчёта действующей даты."""

from dataclasses import dataclass
from functools import cache
import re


def spaced(word):
    return r"\s*".join(word)


HEADING = re.compile(
    r"\b(?:" + "|".join(map(spaced, ("определил", "постановил", "решил")))
    + r")(?:\s*[аио])?\b[ \t]*(?::|$)", re.I | re.M
)
# Сохраняем разделители между связанными фразами, чтобы цитата была дословной.
BOUNDARY = re.compile(
    r"(?<=[;!?])\s+|(?<=\.)\s+"
    r"(?=[А-ЯЁ][а-яё]{2,}\b|В\s|На\s|По\s|(?:ООО|АО|ПАО|ИП)\b|\d{1,2}[.)]\s+)|"
    r"\n[ \t]*(?=\d{1,2}[.)]\s+)"
)
ADDRESS = re.compile(r"(?:\b(?:г|ул|д|пр|пер|пл|наб|ш|стр|им)\.|№)\s*$", re.I)
ALSO = re.compile(
    r",\s+(?:а\s+|и\s+)?(?=если\b|в\s+(?:таком\s+)?случае\b|при\s+(?:наличии|отсутствии|условии)\b)",
    re.I,
)
HOUR = re.compile(
    r"(?<![\d./])(\d{1,2})\s*(?:ч(?:ас(?:а|ов)?)?\.?|[:.-])\s*(\d{2})(?!\d|[./-]\d)"
)
ACTION = {
    "назначить": "set", "отложить": "move", "перенести": "move",
    "изменить": "move", "отменить": "cancel", "объявить": "break", "объявлен": "break",
    "объявляется": "break", "провести": "set",
}
OBJECTS = {"заседание", "слушание", "разбирательство", "рассмотрение"}
IGNORE = re.compile(
    r"\b(?:просит|просят|прошу|просил[аи]?|просим|просьб\w*|ходатайству\w*|"
    r"отказ\w*|отклон\w*|вправе|предлаг\w*|не\s+удовлетвор\w*)\b|"
    r"без\s+(?:удовлетворения|рассмотрения)|"
    r"\bне\s+(?:назнач|перен|отлож|отмен|объяв|измен|провести|продолж)"
)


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


PROTOCOL = re.compile(
    r"\b(?:протокольное определение|определение \(протокольное\)|выписка из протокола|"
    r"(?:объявление|извещение|информация|сообщение) о перерыве|перерыв в заседании)\b"
)
ISSUED = re.compile(
    r"\b(?:судом (?:вынесено|объявлено)|суд (?:вынес|объявил)) "
    r"(?:протокольное )?определение (?:об (отложении)|о (перерыве))\b"
)
RECESS = re.compile(r"\b(?:объявлен|объявляется|объявить) перерыв\b|\bперерыв объявлен\b")
AFTER = re.compile(
    r"\b(?:будет (?:продолжено|возобновлено)|продолжится|возобновится|"
    r"после перерыва (?:продолжить|возобновить))\b"
)
PAST = re.compile(
    r"\b(?:ранее|прежде|был[оаи]?|уже)\b[^;]*?\b(?:объявлен\w*|отложен\w*|перенесен\w*)\b|"
    r"\b(?:объявлялся перерыв|перерыв был объявлен|после перерыва (?:суд|заседание продолжено))\b"
)
CONDITION = re.compile(
    r"\b(?:если|в (?:таком )?случае|при (?:условии|наличии|отсутствии|неявке|непоступлении))\b"
)
CORRECTION = re.compile(
    r"\bисправить\b.{0,65}\b(?:опечатк\w*|ошибк\w*)\b.{0,100}"
    r"\b(?:дат\w*|врем\w*)\b.{0,48}\b(?:заседани\w*|разбирательств\w*)\b"
)
OTHER_OBJECT = re.compile(
    r"\b(?:отменить|назначить|отложить|провести) (?:(?:ранее|вынесенное|судебн\w*) )*"
    r"(?:определение|постановление|решение|экспертизу|исполнение|приказ|проверку)\b|"
    r"\b(?:упрощенн\w* производств\w* без вызова|без (?:проведения )?(?:судебного )?заседания)\b|"
    r"\bпровести (?:сверку|экспертизу|осмотр|переговоры)\b"
)
CANCELLED_ACT = re.compile(
    r"\b(?:определение|постановление|решение|приказ)\b.{0,140}\b(?:отменен[оа]?|отменить)\b"
)
HEARING_ABOUT = re.compile(
    r"\b(?:заседание|разбирательство|слушание)\b.{0,80}\bпо (?:\w+ )?жалобе на (?:судебный )?$"
)
NEXT_HEARING = re.compile(r"\b(?:состоится|открыто|провести|назначить)\b")
PLACEMENT = re.compile(
    r"^(?:после (?:перерыва|отложения) )?(?:судебное )?"
    r"(?:заседание|разбирательство|дело) (?:состоится|будет (?:продолжено|рассматриваться)) "
    r"(?:в |по адресу)"
)


def normalize(quote):
    return " ".join(quote.lower().replace("ё", "е").split())


def action(text, dictionary, protocol):
    actions, nouns = vocabulary(dictionary)
    words = re.findall("[а-я]+", text)
    if IGNORE.search(text) or OTHER_OBJECT.search(text) or PAST.search(text):
        return None
    cancelled = CANCELLED_ACT.search(text)
    if cancelled and not HEARING_ABOUT.search(text[:cancelled.start()]):
        return None
    if "упрощенного производства" in text and not re.search(r"\b(?:заседани|слушани)", text):
        return None
    if CONDITION.search(text) and re.search(r"\b(?:заседани|разбирательств)", text):
        if NEXT_HEARING.search(text) and (HOUR.search(text) or re.search(r"\d{4}", text)):
            return "set"
    if "может" in words:
        return None
    issued = ISSUED.search(text)
    if issued:
        return "move" if issued[1] else "break"
    if CORRECTION.search(text):
        return "move"
    if protocol and re.search(r"\bотложено на\b", text):
        return "move"
    if AFTER.search(text) and "после перерыва" in text:
        return "break"
    kinds = []
    for word in words:
        if word not in actions:
            continue
        if word not in ACTION and {"было", "были", "ранее", "прежде"}.intersection(words):
            continue
        if word == "изменить" and not re.search(r"\b(?:дату|время)\b", text):
            continue
        kind = actions[word]
        if kind == "break":
            if "перерыв" not in words:
                continue
        elif not nouns.intersection(words) and not (
            word == "назначить" and re.search(r'\bназначить дело (?:на )?[«"]?\d', text)
        ):
            continue
        kinds.append(kind)
    if not kinds:
        return None
    if len(kinds) == 1:
        return kinds[0]
    if kinds == ["move", "set"] and " и назначить" in text:
        return "move"
    return "conflict"


SUBJECT = re.compile(r"\b(делу|заявлению|жалобе|спору) (?:№|номер) *([\w./-]*\w)")


def linked(kind, clause, following):
    """Следующий самостоятельный пункт и следующая страница всегда отдельны."""
    if re.match(r"^\d+[.)]", following) or IGNORE.search(following):
        return False
    subjects = dict(SUBJECT.findall(clause))
    if any(key in subjects and subjects[key] != value for key, value in SUBJECT.findall(following)):
        return False
    if kind == "break" and AFTER.search(following):
        return bool(re.match(r"^(?:судебное )?(?:заседание|разбирательство)|^после перерыва",
                             following))
    if kind == "move" and CORRECTION.search(clause):
        return following.startswith(("вместо ", "дату ", "следует читать"))
    return bool(PLACEMENT.match(following) and re.search(r"\b(?:зал|каб)", following)
                and not re.search(r"\b(?:19|20)\d{2}\b|\d:\d", following))


def separate_conditions(page, start, end):
    # «Назначить ... в 16:00, а при отсутствии возражений ... в 16:10».
    for match in ALSO.finditer(page, start, end):
        left = normalize(page[start:match.start()])
        right = normalize(page[match.end():end])
        if (re.search(r"\b(?:назначить|провести)\b", left)
                and re.search(r"\d{4}\b", left) and HOUR.search(left)
                and re.search(r"\b(?:заседание|разбирательство)\b", right)
                and NEXT_HEARING.search(right) and HOUR.search(right)):
            yield start, match.start()
            start = match.end()
    yield start, end


def spans(page):
    start = 0
    for boundary in BOUNDARY.finditer(page):
        left = page[max(start, boundary.start() - 12):boundary.start()]
        if ADDRESS.search(left):
            continue
        yield from separate_conditions(page, start, boundary.start())
        start = boundary.end()
    yield from separate_conditions(page, start, len(page))


@dataclass(frozen=True)
class Order:
    kind: str
    page: int
    quote: str
    ordered: bool
    conditional: bool


def instructions(pages, dictionary):
    marks = [(i, m.end()) for i, page in enumerate(pages, 1) for m in HEADING.finditer(page)]
    first, pos = marks[-1] if marks else (1, 0)
    front = normalize(pages[0]) if pages else ""
    protocol = not marks and bool(PROTOCOL.search(front[:800]))
    short = (not marks and len(pages) == 1 and len(front) < 3500
             and not re.search(r"\b(?:установил[аи]?|рассмотрев|заслушав)\b", front))
    for number in range(first, len(pages) + 1):
        page = pages[number - 1][pos if number == first else 0:]
        pieces = list(spans(page))
        i = 0
        while i < len(pieces):
            start, end = pieces[i]
            i += 1
            clause = normalize(page[start:end])
            kind = action(clause, dictionary, protocol)
            if not kind:
                continue
            if i < len(pieces):
                a, b = pieces[i]
                following = normalize(page[a:b])
                if kind == "break" and not marks and PAST.search(following):
                    continue
                if linked(kind, clause, following):
                    end = b
                    i += 1
            quote = page[start:end].strip()
            text = normalize(quote)
            standalone = short and kind == "break" and RECESS.search(clause) and (
                "заседании" in front or "после перерыва" in text
            )
            ordered = bool(marks or protocol or standalone or ISSUED.search(clause))
            yield Order(kind, number, quote, ordered, bool(CONDITION.search(text)))

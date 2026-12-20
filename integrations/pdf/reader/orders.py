"""Границы распоряжения и связь соседних фраз. Здесь нет расчёта действующей даты."""

from dataclasses import dataclass, replace
import re

from language import (
    AFTER, CASE_NUMBER, CONDITION, DISPUTE, FIX, FOOTNOTE, HOUR, IGNORE, INSTEAD,
    ISSUED, ISSUED_SET, MERGED, MINUTES, NEXT_HEARING, PAST, PLACEMENT, POST_NOTICE,
    PROTOCOL, PROTOCOL_NOTICE, RECESS, RECORD, REGISTER, RESUMED, REVISION, action, normalize,
    revision_of_hearing,
)


def spaced(word):
    return r"\s*".join(word)


HEADING = re.compile(
    r"\b(?:" + "|".join(map(spaced, ("определил", "постановил", "решил")))
    + r")(?:\s*[аио])?\b[ \t]*(?::|$)", re.I | re.M
)
# Сохраняем разделители между связанными фразами, чтобы цитата была дословной.
BOUNDARY = re.compile(
    r'(?<=[»”"])\s+(?=(?:Настоящее )?Определение может быть обжаловано\b)|'
    r"(?<=[;!?])\s+|(?<=\.)\s+(?=\([Вв] соответствии с (?:п\.|пунктом))|(?<=\.)\s+"
    r"(?=[А-ЯЁ][а-яё]{2,}\b|В\s|На\s|По\s|(?:ООО|АО|ПАО|ИП)\b|\d{1,2}[.)](?:\s+|[А-ЯЁ]))|"
    r"\n[ \t]*(?=\d{1,2}[.)](?:\s+|[А-ЯЁ]))"
)
ADDRESS = re.compile(r"(?:\b(?:г(?:\.\s*[а-я])?|ул|д|пр|просп|пер|пл|наб|ш|стр|им|кв|оф|пом|корп|зд)\.|№)\s*$", re.I)
ROOM_LABEL = re.compile(r"\b(?:зал[еа]?|кабинет[еа]?|каб\.)\s*$", re.I)
STREET = re.compile(r"\b(?:ул\.|наб\.|пр-кт|пр\.)\s+(?:[А-ЯЁ][а-яё-]+\s+)?[А-ЯЁр]\.$")
INITIALS = re.compile(r"\b[А-ЯЁ]\.\s*[А-ЯЁ]\.$")
SURNAME = re.compile(r"[А-ЯЁ][а-яё-]{2,}\s+(?:на|в|до|с)\b")
ALSO = re.compile(
    r",\s+(?:а\s+|и\s+)?(?=если\b|в\s+(?:таком\s+)?случае\b|при\s+(?:наличии|отсутствии|условии|готовности)\b)",
    re.I,
)

REPLACEMENT = re.compile(r"^(?:вместо\b|дату |следует читать)")
PROCEEDING = r"(?:судебное )?(?:разбирательство|заседание|слушание|рассмотрение дела)(?: по делу)?"
DEFER = re.compile(
    r"(?:(\d{1,2})[.)]\s*)?(?:отложить " + PROCEEDING + "|" + PROCEEDING + r" отложить)[.;]?"
)
NEW_DATE = re.compile(
    r"(?:(\d{1,2})[.)]\s*)?назначить (?:судебное )?"
    r"(?:заседание|разбирательство|слушание) (?:на |в )?[«\"]?\d"
)


def redated(clause, following):
    """Связь только для двух соседних фраз без самостоятельных предметов спора."""
    left = DEFER.fullmatch(clause)
    right = NEW_DATE.match(following)
    if (not left or not right or DISPUTE.search(following)
            or re.search(r"\bпо (?:заявлению|спору|иску|жалобе|делу)\b", following)):
        return False
    if left[1] or right[1]:
        return bool(left[1] and right[1] and int(right[1]) == int(left[1]) + 1)
    return True


def linked(kind, clause, following):
    if IGNORE.search(following) or CONDITION.search(following):
        return False
    if set(CASE_NUMBER.findall(following)) - set(CASE_NUMBER.findall(clause)):
        return False
    current, other = set(DISPUTE.findall(clause)), set(DISPUTE.findall(following))
    if other - current:
        # Суд мог раскрыть предмет единственного дела только при его продолжении.
        if not (kind == "break" and not current and len(other) == 1
                and "после перерыва" in following
                and re.match(r"^(?:судебное )?заседание по рассмотрению заявления (?:ао|ооо|пао|ип) ",
                             following)):
            return False
    if kind == "move" and ISSUED.search(clause) and RESUMED.match(following):
        return True
    if kind == "move" and redated(clause, following):
        return True
    if re.match(r"^\d+[.)]", following):
        return False
    if kind == "break" and AFTER.search(following):
        return bool(re.match(r"^(?:судебное )?(?:заседание|разбирательство)|^после перерыва",
                             following))
    if kind == "move" and FIX.search(clause):
        return bool(REPLACEMENT.match(following))
    return bool(PLACEMENT.match(following) and re.search(r"\b(?:зал|каб)", following)
                and not re.search(r"\b(?:19|20)\d{2}\b|\d:\d", following))


def second_hearing(left, right):
    return bool(re.search(r"\b(?:назначить|провести)\b", left)
                and re.search(r"\d{4}\b", left) and HOUR.search(left)
                and re.search(r"\b(?:заседани|разбирательств)", right)
                and NEXT_HEARING.search(right) and HOUR.search(right))


def separate_conditions(page, start, end):
    # «Назначить ... в 16:00, а при отсутствии возражений ... в 16:10».
    for match in ALSO.finditer(page, start, end):
        left = normalize(page[start:match.start()])
        right = normalize(page[match.end():end])
        if second_hearing(left, right):
            yield start, match.start()
            start = match.end()
    yield start, end


def spans(page):
    start = 0
    for boundary in BOUNDARY.finditer(page):
        left = page[max(start, boundary.start() - 12):boundary.start()]
        # Последний номер зала иногда оказывается на отдельной строке «5.».
        if (ROOM_LABEL.search(left)
                and re.fullmatch(r"\d{1,2}\.\s*", page[boundary.end():])):
            continue
        if (ADDRESS.search(left) or STREET.search(page[max(start, boundary.start() - 48):boundary.start()])
                or (INITIALS.search(left) and SURNAME.match(page, boundary.end()))
                or re.fullmatch(r"\s*\d{1,2}\.", page[start:boundary.start()])):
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
    continuation: str | None = None
    prefix: str | None = None
    note: tuple[int, str] | None = None
    disputed_note: bool = False


# На новой странице допускается только явное продолжение оборванной фразы.
HEADER = re.compile(
    r"^\s*(?:(?:\d{1,3}[ \t]+)?(?:\d{1,3}|[АAД]\d{0,3}-\d+/\d{4}|[\d_/-]{7,})"
    r"(?:[ \t]+\d{1,3})?[ \t]*\n\s*){0,3}", re.I
)
OBLIGATION = re.compile(
    r"\s+(?:Истцу|Ответчику|Заявителю|Сторонам|Участникам|Лицам|Третьему лицу)\s*[:,–-]?"
)
START_OF_POINT = re.compile(r"^\d{1,2}[.)](?:\s|[а-я])")
NEW_ORDER = re.compile(
    r"\b(?:назначить|отложить|отменить|перенести|представить|направить|"
    r"объявить|явиться|срок|по заявлению|по делу|по иному|по жалобе|по спору)\b"
)
OFFSET = re.compile(r"\bмск\s*(?:[+\-−–]|плюс|минус)?$")


def continuation(kind, clause, page, known):
    if kind not in ("set", "move", "break") or not re.search(r"\d{4}", clause):
        return None
    header = HEADER.match(page)
    tail = page[header.end():]
    start, end = next(spans(tail))
    duty = OBLIGATION.search(tail, start, end)
    if duty:
        end = duty.start()
    quote = tail[start:end].strip()
    text = normalize(quote)
    if not text:
        return None
    # Упоминание чужого дела во вводной части не связывает с ним распоряжение.
    # При единственном номере в колонтитуле без номера выше можно закончить
    # открытую скобку «(время ... )» при уже заданных часах. Новые часы не берём.
    in_header = set(CASE_NUMBER.findall(normalize(header[0])))
    in_tail = set(CASE_NUMBER.findall(text))
    target = in_header | in_tail
    source = set(CASE_NUMBER.findall(clause)) or known
    zone = clause.endswith("(время") and re.match(r"(?:в г\. |местное|московское|мск)", text)
    zone_only = (zone and HOUR.search(clause) and not HOUR.search(text)
                 and re.match(r"[^()]{1,48}\)", text) and not source and not in_tail)
    if target and (len(target) != 1 or (target != source and not zone_only)):
        return None
    if clause.endswith(",") and CONDITION.match(text):
        return None if second_hearing(clause, text) else quote
    if DISPUTE.search(text):
        return None
    # После оборванного «(МСК +» цифра и скобка завершают пояс, не пункт.
    if (re.search(r"\(мск\s*(?:[+\-−–]|плюс|минус)$", clause)
            and re.match(r"\d{1,2}\)(?:[.,]| в (?:зале|каб|помещении)|$)", text)
            and not NEW_ORDER.search(text)):
        return quote
    if START_OF_POINT.match(text):
        return None
    if NEW_ORDER.search(text) or CONDITION.search(text):
        return None
    if OFFSET.search(clause) and re.match(r"(?:[+\-−–]|плюс|минус|\d)", text):
        return quote
    if re.search(r"\b(?:в|на|до)$", clause) and HOUR.match(text):
        return quote
    if zone:
        return quote
    if (clause.endswith("которое")
            and re.match(r"^состоится в (?:помещении|здании) (?:\w+ )?суда\b", text)):
        return quote
    if re.match(r"^в (?:помещении|здании) (?:\w+ )?суда\b", text) and not clause.endswith("."):
        return quote
    if (re.search(r"\b(?:суда|адресу:|помещении|здании)$", clause)
            and re.match(r"^(?:г\. |ул\. |[а-я-]+ (?:области|края)|республики |зал|каб)", text)):
        return quote
    return None


def merged_hearing(pages, first, pos, disposition):
    """Только прямое сообщение суда о будущем слушании именно объединённого дела."""
    if not re.search(r"\bобъединить (?:дела|в одно производство)\b", disposition):
        return
    if re.search(r"\b(?:отказать|назначить|перенести|отложить|отменить)\b", disposition):
        return
    for number in range(1, first + 1):
        page = pages[number - 1]
        if number == first:
            page = page[:pos]
        for a, b in spans(page):
            quote = page[a:b].strip()
            text = normalize(quote)
            body = re.sub(r"^установил[аи]?:\s*", "", text)
            if MERGED.match(body) and not IGNORE.search(body):
                yield Order("set", number, quote, True, bool(CONDITION.search(text)))


# В таблице Poppler читает строки слева направо. У частей одной графы могут
# оказаться соседние ячейки, а номер дела может переноситься после дефиса.
REGISTER_COLUMN = re.compile(
    r"\bдата (?:[а-я() /]{1,90} )?продолжения (?:[а-я() /]{1,90} )?судебного "
    r"(?:[а-я() /]{1,90} )?заседания (?:[а-я() /]{1,90} )?после перерыва\b"
)
DOCKET_START = re.compile(r"\b[аaд]\d* *-")
DOCKET_END = re.compile(r"\b\d+ */ *\d{4}\b")


def register_row(page, text):
    """Только однострочный реестр с одним делом и заголовком нужной графы."""
    if len(page) >= 3500 or not REGISTER.search(text):
        return False
    column = REGISTER_COLUMN.search(text)
    if not column:
        return False
    row = text[column.end():]
    return (len(DOCKET_START.findall(row)) == len(DOCKET_END.findall(row)) == 1
            and DOCKET_START.search(row).end() <= DOCKET_END.search(row).start()
            and not IGNORE.search(row) and not NEW_ORDER.search(row))


def dated_point(clause, page, known):
    """Дата в самостоятельном пункте на следующей странице после отложения."""
    if not (DEFER.fullmatch(clause) or INSTEAD.search(clause)):
        return None
    header = HEADER.match(page)
    tail = page[header.end():]
    parts = iter(spans(tail))
    start, end = next(parts)
    if INSTEAD.search(clause):
        # Не теряем отказ даже при неизвестной шапке или повторе предмета.
        following = next(parts, None)
        if following and REVISION.match(normalize(tail[following[0]:following[1]])):
            end = following[1]
        right = normalize(tail[start:end])
        if (IGNORE.search(clause) or PAST.search(clause)) and REVISION.search(right):
            return tail[start:end].strip(), header.end() + end
    target = set(CASE_NUMBER.findall(normalize(page[:header.end() + end])))
    if target and (len(target) != 1 or target != known):
        return None
    quote = tail[start:end].strip()
    right = normalize(quote)
    if not quote or IGNORE.search(right) or CONDITION.search(right):
        return None
    if redated(clause, right) or (
        INSTEAD.search(clause) and revision_of_hearing(clause + " " + right)
    ):
        return quote, header.end() + end
    return None


def minutes_heading(first):
    # Заголовок протокола часто набран вразрядку и занимает несколько строк.
    lines = first[:1000].splitlines()
    return any(MINUTES.match(normalize("".join(lines[i:i + 3])).replace(" ", ""))
               for i in range(len(lines)))


def orders(pages, dictionary):
    marks = [(i, m.end()) for i, page in enumerate(pages, 1) for m in HEADING.finditer(page)]
    first, pos = marks[-1] if marks else (1, 0)
    front = normalize(pages[0]) if pages else ""
    if not marks and len(pages) == 1 and register_row(pages[0], front):
        yield Order("break", 1, pages[0].strip(), True, bool(CONDITION.search(front)))
        return
    known = set()
    for earlier in pages[:first - 1]:
        known.update(CASE_NUMBER.findall(normalize(earlier)))
    protocol = not marks and bool(pages and (PROTOCOL.search(front[:800])
                                           or minutes_heading(pages[0])))
    short = (not marks and len(pages) == 1 and len(front) < 3500
             and not re.search(r"\b(?:установил[аи]?|рассмотрев|заслушав)\b", front))
    context = ""
    if marks:
        context = normalize(" ".join((*pages[:first - 1], pages[first - 1][:pos])))
        disposition = normalize(" ".join((pages[first - 1][pos:], *pages[first:])))
        yield from merged_hearing(pages, first, pos, disposition)
    skip = pos
    for number in range(first, len(pages) + 1):
        known.update(CASE_NUMBER.findall(normalize(pages[number - 1])))
        page = pages[number - 1][skip:]
        skip = 0
        pieces = list(spans(page))
        i = 0
        while i < len(pieces):
            start, end = pieces[i]
            i += 1
            clause = normalize(page[start:end])
            following = ""
            if i < len(pieces):
                a, b = pieces[i]
                following = normalize(page[a:b])
            if (marks and REVISION.match(following)
                    and revision_of_hearing(clause + " " + following)):
                clause = normalize(page[start:b])
                end = b
                i += 1
                following = ""
            if marks and not following and number < len(pages):
                dated = dated_point(clause, pages[number], known)
                if dated:
                    quote, skip = dated
                    if not (IGNORE.search(clause) or PAST.search(clause)):
                        conditional = bool(CONDITION.search(clause) or CONDITION.search(normalize(quote)))
                        yield Order("move", number + 1, quote, True, conditional,
                                    prefix=page[start:end].strip())
                    continue
            kind = action(clause, dictionary, protocol, context, REPLACEMENT.match(following),
                          notice=short)
            if not kind:
                continue
            if following:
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
            ordered = bool(marks or protocol or standalone or ISSUED.search(clause)
                           or (short and (RECORD.search(clause) or POST_NOTICE.search(clause)
                                          or PROTOCOL_NOTICE.search(clause) or ISSUED_SET.search(clause))))
            extra = None
            if i == len(pieces) and number < len(pages):
                extra = continuation(kind, text, pages[number], known)
            conditional = CONDITION.search(text) or (extra and CONDITION.match(normalize(extra)))
            yield Order(kind, number, quote, ordered, bool(conditional), extra)


def qualify_footnote(pages, order):
    """Проверяем все пометки, включая стоящие рядом с часами на второй странице."""
    parts = (order.quote, order.continuation or "")
    saw_reference = False
    for page, quote in enumerate(parts, order.page):
        for ref in re.finditer(r"\*+", quote):
            # Текст самих сносок не добавляет ссылок к распоряжению.
            if re.match(r"\s*Условием\b", quote[ref.end():], re.I) and saw_reference:
                break
            saw_reference = True
            checked = follow_mark(pages, order, page, quote, ref)
            if checked is not None:
                return checked
    return order


def follow_mark(pages, order, page, quote, ref):
    before, _, after = pages[page - 1].partition(quote)
    source = normalize(" ".join((*pages[:page - 1], before, quote[:ref.start()])))
    current = set(CASE_NUMBER.findall(source))
    suffix = quote[ref.start():]
    # Ищем именно * или **. Условие для иной пометки отношения к дате не имеет.
    pattern = re.compile(r"(?<!\*)" + re.escape(ref[0]) + r"\s*Условием\b", re.I)
    for number, part in enumerate((suffix + after, *pages[page:page + 1]), page):
        for marker in pattern.finditer(part):
            body = part[marker.start():]
            start, end = next(spans(body))
            text = body[start:end].strip()
            if not FOOTNOTE.match(normalize(text)):
                continue
            target = set(CASE_NUMBER.findall(normalize(part[:marker.start() + end])))
            if target and (len(target) != 1 or current != target):
                return replace(order, disputed_note=True)
            embedded = number == page and marker.start() + end <= len(suffix)
            return replace(order, conditional=True, note=None if embedded else (number, text))
    return None


def instructions(pages, dictionary):
    for order in orders(pages, dictionary):
        if order.kind in ("set", "move"):
            order = qualify_footnote(pages, order)
        yield order

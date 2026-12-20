"""Даты, часы и направления замены. Время остаётся таким, как указал суд."""

from datetime import date, time
import re

from language import (
    AFTER, CASE_NUMBER, DISPUTE, DISPUTED_DATE, EDITION, FIX, HOUR, ISSUED,
    POST_NOTICE, POST_PROTOCOL, PROTOCOL_NOTICE, REGISTER, different_subjects, normalize,
    revision_of_hearing,
)


MONTHS = "января февраля марта апреля мая июня июля августа сентября октября ноября декабря".split()
DAY = re.compile(
    r'(?<!\d)(?:[«"“„]\s*)?(\d{1,2})(?:\s*[»"“”])?(?:\s*[./-]\s*(\d{1,2})\s*[./-]|\s*('
    + "|".join(MONTHS) + r")\s*)\s*((?:19|20)\d\d)(?!\d)"
)
ROOM = re.compile(
    r"\b(?:зал[ае]?\.?(?:\s+(?:(?:судебн\w+ )?заседани[яй]|с/з|\(каб\.\)))?|"
    r"(?:каб(?:инет[ае]?)?|кб|помещение(?=\s*№)|(?<=, )помещение)\.?)"
    r"\s*№?\s*(\d+(?:[./-]\d+)*[а-яa-z]?)\b(?![./-]\d)"
)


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


def rooms(text):
    """«Зал № 16 (кабинет 210)» обозначает место одного слушания."""
    matches = list(ROOM.finditer(text))
    result = set()
    for i, m in enumerate(matches):
        if m[0].startswith("каб"):
            if re.search(r"\bпомощник(?:а)? судьи\b[^()№\d;]{0,60}$", text[:m.start()]):
                continue
            if i and matches[i - 1][0].startswith("зал"):
                between = text[matches[i - 1].end():m.start()].strip()
                tail = text[m.end():].lstrip()
                if ((between == "(" and tail.startswith(")"))
                        or (between == "," and re.match(r", этаж \d+\b", tail))):
                    continue
        result.add(m[1])
    return result


SOURCE_DAY = re.compile(
    r"\b(?:в (?:судебном )?заседании(?: суда)?(?: от)?|судебное заседание состоялось|"
    r"(?:из протокола|к протоколу|согласно протоколу)(?: судебного заседания)?(?: от)?|"
    r"заседани[еи],? состоявше(?:еся|мся)|по результатам судебного заседания|"
    r"реестр перерывов,? объявленных)\s*$"
)
RECORD_TITLE = re.compile(
    r"протокол(?:предварительного)?судебногозаседания"
    r"(?:\(протокольноеопределение\))?(?:город|г\.)[а-я-]+(?:дело[№а-яa-z0-9/-]*)?$"
)


MINUTES_DATE = re.compile(
    r"(?:^|арбитражныйсуд[а-я-]+(?:области|края|округа))протокольноеопределение$|"
    r"протоколсудебногозаседания\(выписка\)$|"
    r"выпискаизпротокола(?:\(протокольноеопределение\))?судебногозаседания"
    r"(?:поделу№[аaд][\d/-]+)?(?:город|г\.)[а-я-]+(?:дело№[аaд][\d/-]+)?$"
)
PARTY_ACTION = re.compile(
    r"^(?: года| г\.)? (?:устно |письменно )?(?:заявлен\w*|представлен\w*|поступил\w*|"
    r"обсуждал\w*|допрошен\w*|подан\w*)\b"
)


RESUMPTION = re.compile(
    r"\b(?:объявлен|объявлялся|объявил) перерыв(?: в судебном заседании)? до "
    r"(?:\d{1,2}\s*(?:час(?:ов|а)?\.?|ч\.?|:)\s*\d{2}(?:\s*мин(?:ут[ыа]?)?\.?)? )?$"
    r"|\bпосле окончания перерыва судебное заседание продолжено $"
)
APPOINTED = re.compile(
    r"\bсудебное (?:заседание|разбирательство) (?:назначено на|отложено (?:на|до)) $"
)


def source_date(pages, order):
    """Одна дата из другого вопроса по тому же номеру не определяет прежнее заседание."""
    quote = normalize(order.quote)
    head = pages[order.page - 1].partition(order.quote)[0]
    text = normalize(" ".join((*pages[:order.page - 1], head, quote)))
    if (len(set(CASE_NUMBER.findall(text))) > 1
            or re.search(r"\b(?:объединить дела|обособленн\w+ спор\w*)\b", text)):
        return None
    subjects = set(DISPUTE.findall(text))
    if len(subjects) > 1:
        return None
    protocol = "протокольное определение" in text[:550]
    candidates, resumed, scheduled = set(), set(), set()
    issued = ISSUED.search(quote)
    for m in DAY.finditer(text):
        left = text[max(0, m.start() - 135):m.start()]
        # Допустимы дата самого протокола и указание в той же фразе, что и перерыв.
        title = left.replace(" ", "")
        record = m.start() < 550 and (RECORD_TITLE.search(title) or MINUTES_DATE.search(title) or (
            protocol and left.endswith("судебное заседание состоялось ")
            and not DISPUTE.search(text[:m.start()])
        ))
        local = m.start() >= len(text) - len(quote)
        if local and issued and m.start() >= len(text) - len(quote) + issued.end():
            continue
        if not local and order.kind == "move" and RESUMPTION.search(left):
            # Заседание продолжилось позднее, чем открылось. Не заимствуем другую дату.
            if subjects or re.search(r"\b(?:просит|просил[иа]?|не был|не) [^.]{0,45}$", left):
                return None
            group = resumed
        elif record or (SOURCE_DAY.search(left) and (local or not subjects)
                        and not PARTY_ACTION.match(text[m.end():])):
            group = candidates
        elif (order.kind == "break" and local
              and re.search(r"\b(?:объявление о перерыве|уведомление об объявлении перерыва) $", left)
              and re.match(r"(?: года)? в судебном заседании\b", text[m.end():])):
            group = candidates
        elif not local and not subjects and (plan := APPOINTED.search(left)):
            if re.search(r"\b(?:ошибочн\w*|по мнению|полага\w*|счита\w*|со слов|не подтвержд\w*)"
                         r"[^.;]{0,80}$", left):
                return None
            # Для цепочки нужна ссылка на определение именно в ранее назначенный день.
            if len(scheduled) == 1 and "отложено" in plan[0]:
                reference = left[:plan.start()]
                match = re.search(r"\bопределением [^.;]{1,80} от ([\d./-]+) $", reference)
                if match and DAY.fullmatch(match[1]):
                    try:
                        if dates(match[1])[0][1] in scheduled:
                            scheduled.clear()
                    except ValueError:
                        return None
            group = scheduled
        else:
            continue
        try:
            group.add(dates(m[0])[0][1])
        except ValueError:
            return None
    # Объявление давнего перерыва без даты самого заседания не доказывает,
    # какое из слушаний теперь отложено.
    if resumed and not candidates:
        return None
    values = resumed or candidates or scheduled
    return next(iter(values)) if len(values) == 1 else None


def substitute(text):
    # В формуле замены обе даты могут содержать собственный предлог «на».
    _, sep, body = text.partition("вместо")
    if not sep:
        if not revision_of_hearing(text):
            return text, None, "Неясно, какая дата заменяет прежнюю"
        body = text
    separator = re.search(r"\b(?:читать|считать)\b|[»\"]\s*(?:заменить )?на\s+[«\"]", body)
    if not separator:
        return text, None, "Неясно, какая дата заменяет прежнюю"
    old = dates(body[:separator.start()])
    if len(old) != 1:
        return text, None, "Не установлена полная дата"
    return body[separator.end():], old[0][1], None


def reschedule(text, previous):
    if DISPUTED_DATE.search(text) or (
        (FIX.search(text) or EDITION.search(text) or "вместо" in text) and different_subjects(text)
    ):
        return text, None, "Неясно, какая дата заменяет прежнюю"
    if EDITION.search(text) and "редакции" in text and "вместо" not in text:
        return text.partition("редакции")[2], None, None
    if FIX.search(text) or revision_of_hearing(text):
        return substitute(text)
    notice = POST_NOTICE.search(text) or POST_PROTOCOL.search(text) or PROTOCOL_NOTICE.search(text)
    if notice:
        return text[notice.end():], previous, None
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
    # «Назначенное на 12:00 28 января» и «с 12 часов 00 минут 28 января».
    for stamp in HOUR.finditer(before):
        if re.fullmatch(r"\s*(?:мин(?:ут[ыа]?)?\.?)?\s*", before[stamp.end():]):
            before = before[:stamp.start()]
            break
    if re.search(r"(?:\bс|назначенн\w*\s+на)\s*$", before):
        if len(days) == 1:
            return text, None, "Не установлена новая дата"
        if len(days) == 2:
            between = text[first.end():days[1][0].start()]
            separators = list(re.finditer(r"\bна\s+", between))
            if len(separators) == 2 and HOUR.match(between, separators[0].end()):
                separators.pop(0)
            if len(separators) == 1 and not re.search(r"\b(?:или|либо)\b", between):
                return text[first.end()+separators[0].end():], day, None
        return text, None, "Неясно, какая дата заменяет прежнюю"
    return text, previous, None


def after_break(text, previous):
    # Ищем окончание перерыва, а не время начала заседания или дату протокола.
    register = REGISTER.search(text) and "после перерыва" in text
    if register:
        text = text.partition("после перерыва")[2]
    else:
        marker = re.search(r"\bперерыв(?:е)?\b", text)
        if marker:
            text = text[marker.end():]
    if re.search(r"\bне (?:будет|возобновится|продолжится|продолжить)\b", text):
        return None, None
    if register:
        if re.search(r"\b(?:отмен\w*|аннулир\w*|снято с рассмотрения|не состоится)\b", text):
            return None, None
        return text, previous
    end = re.search(r"\bдо\s+", text)
    continued = AFTER.search(text)
    if continued and (not end or continued.start() < end.start()):
        return text[continued.end():], previous
    if end and not re.search(
        r"\b(?:представить|предоставить|направить|подать|срок|поступления)\b", text[:end.start()]
    ):
        start = re.search(r"\bс\s+(.+)$", text[:end.start()])
        if start and (DAY.match(start[1]) or HOUR.match(start[1])):
            old = dates(start[1])
            if len(old) == 1:
                previous = old[0][1]
        return text[end.end():], previous
    return None, None


def repeat_end(text, days, times):
    """Два полных одинаковых указания до и после слов о продолжении."""
    if len(days) != 2 or len(times) != 2:
        return False
    if days[0][1] != days[1][1] or times[0][1] != times[1][1]:
        return False
    word = AFTER.search(text)
    return (word is not None and max(days[0][0].end(), times[0][0].end()) <= word.start()
            and word.end() <= min(days[1][0].start(), times[1][0].start()))


def paired_move(text, day, times):
    """Только два явно названных заседания на один день, с общим местом."""
    if len(times) != 2 or different_subjects(text):
        return False
    (first, earlier), (second, later) = times
    return bool(earlier < later and day.end() <= first.start()
                and re.fullmatch(r"(?:\d{1,2}[.)] *)?перенести предварительное (?:судебное )?"
                                 r"и (?:основное )?судебное заседани[ея] на ", text[:day.start()])
                and re.fullmatch(r" (?:года |г\. )?в ", text[day.end():first.start()])
                and re.fullmatch(r"(?: мин(?:ут[ыа]?)?\.?)? и в ", text[first.end():second.start()])
                and not re.search(r"\b(?:или|либо|вместо|соответственно по|время|пояс[ау]?)\b",
                                  text[second.end():]))


def connected(text, kind, day, clock):
    a, b = sorted((day, clock), key=lambda m: m.start())
    link = text[a.end():b.start()]
    if len(link) > 60 or re.search(r"\b(?:представить|направить|срок|или|подать|отзыв|отправить)\b", link):
        return False
    if kind == "break" or not re.search(r"\bдо\b", link):
        return True
    return (kind == "move" and re.search(r"\bдо\s*$", text[:a.start()])
            and re.fullmatch(r"\s*(?:года|г\.?)?\s*до\s*", link))

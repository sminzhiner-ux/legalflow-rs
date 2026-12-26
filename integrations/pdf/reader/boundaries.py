"""До отправки проверяем шапку, предмет и обе границы распоряжений суда."""
import re

from language import CASE_NUMBER, different_subjects, normalize
from orders import HEADING


LABEL = re.compile(r"^дело\s*(?:№\s*|номер\s+)?")
LOOSE = re.compile(r"\b[аaд]\d*\s*[-–—]\s*\d+\s*/\s*\d{4}\b")
OTHER = re.compile(
    r"\b(?:(?:в рамках )?(?:(?:друг\w+|иного) )?обособленн\w+ спор\w*|"
    r"(?:по|в рамках) (?:друг\w+|ин\w+) "
    r"(?:спор\w+|дел\w+|заявлени\w+|жалоб\w+|иск\w+|производств\w+))\b"
)
END = re.compile(
    r"(?im)(?:^|(?<=[.!?;])[ \t]+)[ \t]*(?:судья\b|председательствующий\b|"
    r"(?:электронная[ \t]+)?подпис[ьи]\b|документ подписан\b|приложени[ея]\b|"
    r"дело и все обстоятельства вымышлены\.)"
)
POINT = re.compile(
    r"^(?:\d+[.)]\s*)?(?:перенести|отложить|назначить|отменить|объявить|"
    r"судебное заседание|предложить|обязать|истребовать|истцу|ответчику|заявителю|"
    r"должнику|кредитору|третьему лицу)\b"
)


def numbers(text):
    found = set(CASE_NUMBER.findall(text))
    for match in LOOSE.finditer(text):
        found.add(re.sub(r"\s+", "", match[0]).replace("–", "-").replace("—", "-"))
    return sorted(found)


def header(pages):
    # Упоминание в тексте, даже единственное, не заменяет реквизит первой страницы.
    for raw in pages[0][:1600].splitlines()[:16]:
        line = normalize(raw)
        if re.match(r"^(?:установил|определил|постановил|решил)\b", line):
            return
        if re.match(r"^дело\b", line):
            match = CASE_NUMBER.match(LABEL.sub("", line))
            return match[0] if match else None


def main_text(pages):
    """Подпись и приложения нельзя принимать за пункты определения и при местном чтении."""
    started = False
    for index, page in enumerate(pages):
        offset = 0
        if not started:
            heading = HEADING.search(page)
            if not heading:
                continue
            offset = heading.end()
            started = True
        if end := END.search(page, offset):
            # При цитате старого определения с подписью до нового заголовка
            # нельзя автоматически выдать ни дату цитаты, ни дату приложения.
            rest = (page[end.end():], *pages[index + 1:])
            ambiguous = any(HEADING.search(text) for text in rest)
            return (*pages[:index], page[:end.start()]), ambiguous
    return pages, False


def separate(pages, text):
    marker = OTHER.search(text)
    case = header(pages)
    if marker and case and numbers(text) == [case]:
        # Отдельно проверяем главный раздел только при явной границе
        # после законченного распоряжения. Следующие пункты ограждает scope.
        before = text[:marker.start()].rstrip()
        if before.endswith((".", ";")) and HEADING.search(before):
            return different_subjects(before)
    return different_subjects(text)


def sections(pages):
    text = normalize(" ".join(pages))
    case = header(pages)
    if not case or numbers(text) != [case] or different_subjects(text) or OTHER.search(text):
        return
    headings = [(n, m) for n, page in enumerate(pages) for m in HEADING.finditer(page)]
    if len(headings) != 1:
        return
    start, title = headings[0]
    chosen = []
    for n in range(start, min(len(pages), start + 4)):
        page = pages[n]
        first = title.start() if n == start else 0
        end = END.search(page, first)
        block = page[first:end.start() if end else None].strip()
        if block:
            chosen.append((n + 1, block))
        if end:
            break
    else:
        return
    if not chosen or sum(len(body) for _, body in chosen) > 12000:
        return
    # Отдельная неизвестная фраза или оборванный пункт не уходят за пределы службы.
    for n, block in chosen:
        body = HEADING.sub("", block, count=1) if n == start + 1 else block
        # Разделитель не зависит от регистра следующей фразы. Сокращения
        # и неясные границы безопаснее разобрать локально.
        for sentence in re.split(r"(?<=[.!?;])(?=\D)", body):
            point = normalize(sentence)
            if point and (not POINT.match(point) or not point.endswith((".", ";"))):
                return
    return [case], False, chosen


def scope(pages, items):
    """Не переносим оговорку об ином споре назад, на самостоятельные ранние пункты."""
    text = normalize(" ".join(pages))
    marker = OTHER.search(text)
    for item in items:
        if marker:
            quote = normalize(item["quote"])
            # У повторённого или разорванного текста неясно, какой пункт наш.
            if not quote or quote not in text[:marker.start()] or quote in text[marker.start():]:
                item.pop("day", None)
                item.pop("condition", None)
                item["reason"] = "Сверьте связь пункта с обособленным спором."
        yield item

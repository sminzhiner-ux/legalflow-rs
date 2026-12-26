"""Распоряжения суда. Цитата сохраняет написание и разрывы строк оригинала."""
import re

from language import normalize
from timing import dates


HEADING = re.compile(r"(?im)^\s*(?:(?:арбитражный )?суд\s+)?(?:определил[аи]?|решил[аи]?|постановил[аи]?)\s*:")
END = re.compile(r"[;!?]|\.(?!\d)|\Z")
ROLES = {
    "истцу": "истец", "истца": "истец", "ответчику": "ответчик", "ответчика": "ответчик",
    "заявителю": "заявитель", "заявителя": "заявитель", "должнику": "должник", "должника": "должник",
    "кредитору": "кредитор", "кредитора": "кредитор", "третьему лицу": "третье лицо",
    "третье лицо": "третье лицо", "третьего лица": "третье лицо",
}
ORDER = re.compile(
    r"^(?:(?:предложить|обязать)\s+(?:стороне\s+)?|истребовать\s+у\s+)?"
    r"(?P<party>" + "|".join(ROLES) + r")\b\s*[:,-]?\s*(?P<body>.*)"
)
NEGATIVE = re.compile(r"\b(?:не требуется|не обязан\w*|просит|просил\w*|отказать|отказано|отклон\w*|вправе|не представлять)\b")
LIST = re.compile(r":\s*(?:(\d+)([.)])|$)")
# Только однозначные формы в распорядительной части. Остальные требуют сверки.
ACTION = re.compile(
    r"(?:(?:представить|предоставить|направить|передать) (?:(?P<recipient>в суд|истцу|ответчику) )?)?"
    r"(?:уточненный |письменный |мотивированный )?"
    r"(?P<subject>расчет(?: задолженности| неустойки)?|контррасчет|отзыв(?: на иск)?|"
    r"возражения(?: на отзыв)?|пояснения|документы|доказательства|копию расчета)"
)
TRIGGER = re.compile(r"в течение (?:\d+|трех|пяти|десяти) (?:рабочих |календарных )?дней "
                     r"с (?:даты|момента|дня) получения .+")
CHECK = "Сверьте адресата, действие, условие и дату по тексту определения."


def classify(text):
    match = ORDER.fullmatch(text)
    if not match or NEGATIVE.search(text):
        return
    body = match["body"]
    demand = text.startswith("истребовать у ")
    if not body or (not text.startswith(("предложить ", "обязать ", "истребовать "))
                    and not re.search(r"\b(?:представить|предоставить|направить|передать)\b", body)):
        return
    role = ROLES[match["party"]]
    result = dict(role=role, action=body, reason=CHECK)
    try:
        found = dates(body)
    except ValueError:
        return result
    if not found and " в течение " in body:
        pos = body.index(" в течение ")
        action, condition = body[:pos], body[pos+1:]
        if ACTION.fullmatch(action) and TRIGGER.fullmatch(condition):
            relative = dict(role=role, action=action, condition=condition)
            previous = re.search(r"получения (расчета|отзыва) от (ответчика|истца)$", condition)
            if previous:
                owner = "ответчик" if previous[2] == "ответчика" else "истец"
                relative["prerequisite"] = (owner, previous[1][:-1])
            return relative
    if len(found) != 1:
        return result
    (span, day), = found
    before = body[:span.start()].strip()
    after = body[span.end():].strip()
    if after not in ("", "года"):
        return result
    if before.endswith(" не позднее"):
        action = before.removesuffix(" не позднее")
    elif before.endswith(" в срок по"):
        action = before.removesuffix(" в срок по")
    else:
        return result
    item = ACTION.fullmatch(action)
    if not item:
        return result
    if not demand and not action.startswith(("представить ", "предоставить ", "направить ", "передать ")):
        return result
    result = dict(role=role, action=action, day=day)
    if item["subject"].split()[0] in ("расчет", "отзыв"):
        result["provides"] = (item["subject"].split()[0], ROLES.get(item["recipient"], item["recipient"]))
    return result


def instructions(pages):
    anchors = [(i, m.end()) for i, page in enumerate(pages) for m in HEADING.finditer(page)]
    if not anchors:
        return
    start, offset = anchors[0]
    refusal = pending = None
    conditional_list = None
    for index in range(start, len(pages)):
        page = pages[index]
        pos = offset if index == start else 0
        for stop in END.finditer(page, pos):
            quote = page[pos:stop.end()].strip()
            pos = stop.end()
            if not quote:
                continue
            # Точка отделяет номер пункта от его текста, скобка остаётся
            # в том же фрагменте. Различаем основной и вложенный перечни.
            if re.fullmatch(r"\d+\.", quote):
                pending = "."
                continue
            marker, pending = pending, None
            if re.match(r"^\d+\)", quote):
                marker = ")"
            original = " ".join(quote.rstrip(".;!?").split())
            text = re.sub(r"^\d+\)\s*", "", normalize(original))
            intro = LIST.search(normalize(quote))
            # В обороте «В удовлетворении ...: 1. ...; 2. ... - отказать»
            # отказ нередко стоит в самом конце, в том числе на другой странице.
            if intro and (NEGATIVE.search(text) or re.search(r"\bв удовлетворении\b", text)):
                refusal = (marker, intro[2])
                if intro[2] == ".":
                    pending = "."
                continue
            if conditional_list:
                outer, inner = conditional_list
                if marker and not inner:
                    conditional_list = (outer, marker)
                elif marker and marker == outer and marker != inner:
                    conditional_list = None
            if intro and re.search(r"\b(?:если|в случае|при условии|требован\w*|просьб\w*)\b", text):
                conditional_list = (marker, intro[2])
            uncertain = bool(conditional_list)
            if refusal:
                outer, inner = refusal
                if marker and not inner:
                    refusal = (outer, marker)
                    continue
                if marker and marker == inner and marker != outer:
                    continue
                if marker and marker == outer and marker != inner:
                    refusal = None
                else:
                    # Граница неясна. Не теряем цитату и не подтверждаем дату.
                    uncertain = True
            result = classify(text)
            if not result:
                continue
            start_action = normalize(original).find(result["action"])
            if start_action >= 0:
                result["action"] = original[start_action:start_action + len(result["action"])]
            if text.startswith("истребовать у ") and ACTION.fullmatch(normalize(result["action"])):
                if not normalize(result["action"]).startswith(("представить ", "предоставить ", "направить ", "передать ")):
                    result["action"] = "представить " + result["action"]
            if uncertain or len(anchors) > 1 or not quote.endswith((".", ";")) or len(quote) > 1024:
                result.pop("day", None)
                result["reason"] = CHECK
            yield dict(**result, page=index + 1, quote=quote)

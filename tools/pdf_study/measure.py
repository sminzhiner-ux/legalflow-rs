"""Сравнение № 25 на всех актах. В итогах нет строк из PDF, дат и номеров дел."""

from collections import Counter, defaultdict
from datetime import date, time
import re
import unicodedata

from corpus import require
from metrics import KINDS
from reference import Target


CONDITION = "Распоряжение зависит от условия"
DETAILS = ("zone", "room", "previous")
REASONS = (
    CONDITION, "Не найдена резолютивная часть", "Несколько распоряжений в одном предложении",
    "Не установлено окончание перерыва", "Невозможная дата или время",
    "Не установлена полная дата", "Неясно, какая дата заменяет прежнюю",
    "Не установлена новая дата", "Несколько возможных дат", "Несколько указаний времени",
    "Не установлено время до минуты", "Неясна связь даты и времени", "Указано несколько залов",
    "Несколько указаний часового пояса", "Неясно смещение относительно Москвы",
    "Оборвано указание часового пояса", "Неясно, относится ли сноска к этому заседанию",
)


def compact(text):
    # Разметка и распознаватель читают PDF разными средствами.
    return re.sub(r"[^а-яa-z0-9]", "", unicodedata.normalize("NFKC", text.lower().replace("ё", "е")))


def target(row):
    t = time.fromisoformat(row["at"]) if row["at"] else None
    require(row["action"] == "cancel" or t is not None)
    return Target(row["action"], row["page"], date.fromisoformat(row["day"]), t)


def same_event(row, finding):
    """Только действие, страница и момент. Связь с цитатой проверяется отдельно."""
    return bool(not finding.reason and row["action"] != "conditional"
                and row["day"] and (row["at"] or row["action"] == "cancel")
                and target(row) == Target(finding.kind, finding.page, finding.day, finding.at))


def related(row, finding, pages):
    """Для сигнала допустима и заранее указанная фраза об объявлении перерыва."""
    if finding.page != row["page"]:
        return False
    page = compact(pages[finding.page - 1])
    quote = compact(finding.quote)
    anchor = compact(row["anchor"])
    if not anchor or page.count(anchor) != 1:
        return False
    if anchor in quote:
        return True
    # Короткая первая фраза только внутри размеченного объявления с продолжением.
    signal = compact(row.get("signal", ""))
    return bool(finding.reason and row["action"] == "break" and signal and
                signal in anchor and page.count(signal) == 1 and signal in quote)


def extra_fields(row, found):
    result = {}
    for field in DETAILS:
        expected = row[field] or None
        value = getattr(found, field)
        if field == "previous" and value:
            value = value.isoformat()
        if value:
            result[field] = "right" if value == expected else "wrong"
        else:
            result[field] = "missing" if expected else "blank"
    return result


def position(pages, number, quote):
    require(1 <= number <= len(pages))
    page = pages[number - 1]
    require(quote.strip() and quote in page)
    start = page.index(quote)
    # Позиции нужны составителю для открытия цитаты на исходной странице.
    return dict(page=number, start=len(compact(page[:start])), size=len(compact(quote)))


def claim(f, pages):
    require(f.kind in (*KINDS, "conflict"))
    detail = dict(kind=f.kind, **position(pages, f.page, f.quote))
    note = getattr(f, "note", None)
    if note is not None:
        number, quote = note
        last = f.page + int(bool(getattr(f, "continuation", None)))
        require(f.reason == CONDITION and f.page <= number <= last + 1)
        detail["note"] = position(pages, number, quote)
    prefix = getattr(f, "prefix", None)
    if prefix is not None:
        detail["prefix"] = position(pages, f.page - 1, prefix)
    continuation = getattr(f, "continuation", None)
    if continuation is not None:
        detail["continuation"] = position(pages, f.page + 1, continuation)
    if f.reason:
        require(f.day is None and f.at is None and f.previous is None)
        detail.update(state="unrelated", reason=REASONS.index(f.reason))
    else:
        require(f.kind in KINDS and f.day and (f.kind == "cancel" or f.at))
        detail.update(state="extra")
    return detail


def assess(labels, findings, pages):
    """Каждый ответ расходуется один раз. Условия и прямые распоряжения разделены."""
    require(all(r["action"] in (*KINDS, "conditional") for r in labels))
    claims = [claim(f, pages) for f in findings]
    marks = ["missed"] * len(labels)
    used = set()
    for phase in ("correct", "referred", "conditional"):
        for i, row in enumerate(labels):
            conditional = row["action"] == "conditional"
            if conditional != (phase == "conditional") or marks[i] != "missed":
                continue
            for j, f in enumerate(findings):
                if j in used or not related(row, f, pages):
                    continue
                if conditional:
                    if f.reason != CONDITION or f.kind != row["kind"]:
                        continue
                elif phase == "correct":
                    if not same_event(row, f):
                        continue
                    claims[j].update(extra_fields(row, f))
                elif not f.reason or f.reason == CONDITION or f.kind != row["action"]:
                    continue
                marks[i] = phase
                claims[j].update(state=phase, label=i)
                used.add(j)
                break
    return dict(readable=bool(pages), outcome=marks, claims=claims)


def summarize(batch, records):
    score = defaultdict(Counter)
    cases = defaultdict(set)
    reasons = Counter()
    totals = Counter()
    details = defaultdict(Counter)
    for doc, result in zip(batch, records, strict=True):
        labels = doc["labels"]
        totals["acts"] += 1
        totals["pages"] += doc["pages"]
        totals["read_errors"] += not result["readable"]
        for label, state in zip(labels, result["outcome"], strict=True):
            kind = label["action"]
            cases[kind].add(doc["case"])
            score[kind]["expected"] += 1
            score[kind][state] += 1
            if kind != "conditional":
                for name in DETAILS:
                    if label[name]:
                        details[name]["explicit"] += 1
                        if state != "correct":
                            details[name]["not_matched"] += 1
        relevant = False
        opened = not result["readable"]
        risk = "missed" in result["outcome"]
        for item in result["claims"]:
            if "reason" in item:
                opened = True
                relevant |= item["state"] in ("conditional", "referred")
                reasons[REASONS[item["reason"]]] += 1
                totals["unrelated_checks"] += item["state"] == "unrelated"
            elif item["state"] == "extra":
                score[item["kind"]]["extra"] += 1
                risk = True
            else:
                for name in DETAILS:
                    details[name][item[name]] += 1
                    risk |= item[name] in ("wrong", "missing")
        totals["open"] += opened
        totals["needless"] += opened and result["readable"] and not relevant
        totals["open_or_error"] += opened or risk
        totals["no_direct"] += not any(row["action"] in KINDS for row in labels)
    for kind in (*KINDS, "conditional"):
        row = score[kind]
        row["cases"] = len(cases[kind])
        require(row["expected"] == row["correct"] + row["referred"] +
                row["missed"] + row["conditional"])
    totals["cases"] = len({d["case"] for d in batch})
    totals["positive_cases"] = len(set().union(*(cases[k] for k in KINDS)))
    for field in ("expected", "correct", "referred", "missed", "extra"):
        totals[field] = sum(score[k][field] for k in KINDS)
    return dict(totals=totals, kinds=dict(score), fields=dict(details), reasons=reasons)

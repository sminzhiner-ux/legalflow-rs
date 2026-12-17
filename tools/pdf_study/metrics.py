"""Одна строка счёта на распоряжение, без оценки действующей даты по делу."""

from collections import Counter, defaultdict
from datetime import datetime

from reference import Target


KINDS = ("set", "move", "cancel", "break")


def distance(a, b):
    return ((a.day != b.day) + (a.at != b.at) + (a.page != b.page),
            a.day != b.day, a.page != b.page)


def mismatch_counts(row, left, right):
    # Это диагностика после точного счёта. Одна ошибка даёт пропуск и лишний ответ.
    while left and right:
        a, b = min(((a, b) for a in left for b in right), key=lambda pair: distance(*pair))
        row["wrong_day"] += a.day != b.day
        row["wrong_time"] += a.at != b.at
        row["wrong_page"] += a.page != b.page
        left.remove(a)
        right.remove(b)


def count(events, findings, pages):
    rows = defaultdict(Counter)
    expected = Counter(events)
    guesses = Counter()
    checks = Counter()
    for f in findings:
        if f.kind not in (*KINDS, "conflict"):
            raise ValueError("Неизвестное действие")
        if not (1 <= f.page <= len(pages) and f.quote.strip() and f.quote in pages[f.page - 1]):
            raise ValueError("Недостоверная страница или цитата")
        if f.reason:
            if f.day is not None or f.at is not None or f.previous is not None:
                raise ValueError("Сверка с придуманной датой")
            checks[f.kind, f.page] += 1
            rows[f.kind]["checks"] += 1
        else:
            if f.kind not in KINDS or f.day is None or (f.kind != "cancel" and f.at is None):
                raise ValueError("Неполное автоматическое событие")
            guesses[Target(f.kind, f.page, f.day, f.at)] += 1

    for e in expected.elements():
        rows[e.kind]["expected"] += 1
    for e in guesses.elements():
        rows[e.kind]["automatic"] += 1
    for e in (expected & guesses).elements():
        rows[e.kind]["correct"] += 1
    left = list((expected - guesses).elements())
    right = list((guesses - expected).elements())
    for e in left:
        if checks[e.kind, e.page]:
            rows[e.kind]["referred"] += 1
            checks[e.kind, e.page] -= 1
        else:
            rows[e.kind]["missed"] += 1
    for e in right:
        rows[e.kind]["extra"] += 1
    for kind in KINDS:
        mismatch_counts(rows[kind], [e for e in left if e.kind == kind],
                        [e for e in right if e.kind == kind])
    return rows


def label_matches(doc, results):
    """Страница и местное время из CSV. Это ещё не проверка смысла."""
    labels = Counter()
    for row in doc.labels:
        stamp = datetime.fromisoformat(row["Местная дата и время"])
        labels[int(row["Страница"]), stamp.date(), stamp.time()] += 1
    guesses = Counter((f.page, f.day, f.at) for f in results if not f.reason)
    return (labels & guesses).total()


def exclusion(batch, audited):
    ref = audited[batch[0].key]
    if any(audited[d.key].exclusion != ref.exclusion or
           Counter(audited[d.key].events) != Counter(ref.events) for d in batch[1:]):
        return "copy_disagreement"
    return ref.exclusion


def summarize(batches, audited, answers):
    """Все экземпляры сверены. Повтор не добавляет второго успеха."""
    report = defaultdict(Counter)
    totals = Counter()
    cases = defaultdict(set)
    for batch in batches:
        doc = batch[0]
        results = answers[doc.key]
        ref = audited[doc.key]
        totals["copies"] += len(batch) - 1
        totals["acts"] += 1
        totals["labels"] += len(doc.labels)
        totals["label_matches"] += label_matches(doc, results)
        totals["copy_variants"] += sum(answers[d.key] != results for d in batch[1:])
        flagged = any(f.reason for f in results) or not doc.pages
        totals["open"] += flagged
        reason = exclusion(batch, audited)
        if reason:
            # Дополнительно считаем полноту на согласованных пунктах неполных актов.
            # Ответ вне этих пунктов ещё нельзя объявлять ложным.
            partial = reason == "partial"
            stats = count(ref.events if partial else (), results, doc.pages)
            if partial:
                for kind, row in stats.items():
                    for key in ("expected", "correct", "missed", "referred"):
                        report[kind]["partial_" + key] += row[key]
            totals["excluded_" + reason] += 1
            for f in results:
                totals[("outside_checks_" if f.reason else "outside_automatic_") + f.kind] += 1
            totals["outside_open"] += flagged
            totals["outside_silent"] += not flagged and not results
            continue
        totals["evaluated"] += 1
        totals["positive" if ref.events else "negative"] += 1
        totals["evaluated_open"] += flagged
        for event in ref.events:
            cases[event.kind].add(doc.case)
        stats = count(ref.events, results, doc.pages)
        for kind, row in stats.items():
            report[kind].update(row)
        incorrect = any(row["missed"] or row["extra"] for row in stats.values())
        totals["errors_no_warning"] += incorrect and not flagged
        totals["open_or_error"] += incorrect or flagged
    for kind in KINDS:
        report[kind]["cases"] = len(cases[kind])
    return report, totals


def show(part, label, report, totals, output):
    print("SUMMARY", part, label, dict(sorted(totals.items())), file=output)
    for kind in sorted(report.keys() | set(KINDS)):
        row = report[kind]
        if (row["correct"] + row["missed"] + row["referred"] != row["expected"]
                or row["partial_correct"] + row["partial_missed"]
                + row["partial_referred"] != row["partial_expected"]
                or row["correct"] + row["extra"] != row["automatic"]):
            raise ValueError("Нарушен баланс ответов")
        print("RESULT", part, label, kind, {k: v for k, v in sorted(row.items()) if v}, file=output)

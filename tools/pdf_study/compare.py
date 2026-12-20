"""Внешнее измерение № 25 в одноразовом контейнере GitHub Actions."""

from collections import Counter
from contextlib import redirect_stderr, redirect_stdout
from hashlib import sha256
from io import StringIO
import json
from pathlib import Path
import sys
from zipfile import ZipFile

from corpus import Copy, groups, require
from extract import recognize
from measure import assess, same_event, summarize
from reader import read_pdf
from reference import read_again, verify


def answer(pages, rule):
    if not pages:
        return []
    events = rule(pages, dictionary=True)
    require(events == rule(pages, dictionary=True))
    return events


def reference_status(pages, other, labels):
    """Фильтр № 23 принимает только полные отметки. Основной расчёт уже учёл все."""
    direct = [row for row in labels if row["action"] != "conditional"]
    if pages and any(not r["day"] or (not r["at"] and r["action"] != "cancel") for r in direct):
        return "incomplete"
    marks = [{"Страница": r["page"], "Местная дата и время": r["day"] + "T" + r["at"]}
             for r in direct if r["at"]]
    return verify(pages, other, marks).exclusion or "complete"


def unlinked(labels, findings, record):
    """Только для разбора ошибок после зачёта. Никакого изменения ответов и баллов."""
    extras = [f for f, c in zip(findings, record["claims"], strict=True) if c["state"] == "extra"]
    return [i for i, (row, outcome) in enumerate(zip(labels, record["outcome"], strict=True))
            if outcome == "missed" and any(same_event(row, f) for f in extras)]


def compare(archive, baseline):
    data = json.loads(archive.read("labels.json"))
    require(150 <= len(data) <= 200 and len(archive.infolist()) == len(data) + 1)
    copies = []
    records = {"before": [], "after": []}
    filter_counts = Counter()
    for i, doc in enumerate(data):
        entry = archive.getinfo(f"{i}.pdf")
        require(0 < entry.file_size <= 32 * 1024**2)
        raw = archive.read(entry)
        digest = sha256(raw).hexdigest()
        require(digest == doc["sha"])
        pages = read_pdf(raw)
        if len(pages) != doc["pages"]:
            pages = ()
        before = answer(pages, baseline)
        after = answer(pages, recognize)
        copies.append(Copy(str(i), doc["case"], digest, doc["pages"], pages, ()))
        labels = doc["labels"]
        for tag, found in (("before", before), ("after", after)):
            records[tag].append(assess(labels, found, pages))
        record = records["after"][-1]
        if indices := unlinked(labels, after, record):
            record["unlinked"] = indices
        # Вспомогательный фильтр № 23 не определяет состав выборки.
        filter_counts[reference_status(pages, read_again(raw), labels)] += 1

    require(len(groups(copies)) == len(data))
    totals = {tag: summarize(data, rows) for tag, rows in records.items()}
    totals["reference_filter"] = dict(filter_counts)
    return {"totals": totals, "records": records}


def run():
    try:
        with redirect_stdout(StringIO()), redirect_stderr(StringIO()):
            if "--summary" in sys.argv:
                result = json.load(sys.stdin)["totals"]
            else:
                # Файл исходной версии монтируется только для внешнего измерения.
                from original import recognize as baseline
                with ZipFile("/input.zip") as archive:
                    result = compare(archive, baseline)
            content = json.dumps(result, ensure_ascii=False, sort_keys=True)
        print(content)
        return 0
    except Exception as error:
        trace = error.__traceback__
        while trace:
            frame = Path(trace.tb_frame.f_code.co_filename)
            if frame.parent == Path("/study"):
                print("Ошибка сравнения", frame.name, trace.tb_lineno, file=sys.stderr)
            trace = trace.tb_next
        return 1


if __name__ == "__main__":
    sys.exit(run())

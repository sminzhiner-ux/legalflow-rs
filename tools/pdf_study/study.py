"""Внешняя проверка. Из исключений наружу не попадают данные."""

from collections import Counter
from pathlib import Path
import sys

from corpus import groups, inventory, load, split
from extract import recognize
from metrics import show, summarize
from reference import read_again, uncertainty, verify


def audit(part, docs):
    totals = Counter()
    audited = {}
    for doc in docs:
        other = read_again((Path("/corpus/pdf") / (doc.key + ".pdf")).read_bytes())
        result = verify(doc.pages, other, doc.labels)
        audited[doc.key] = result
        totals.update(pdf=1, labels=len(doc.labels), evidenced=result.checked,
                      supported=result.supported)
        status = result.exclusion or ("positive" if result.events else "negative")
        totals[("tagged_" if doc.labels else "untagged_") + status] += 1
        if result.exclusion:
            totals["cause_" + uncertainty(doc.pages)] += 1
        if not result.exclusion:
            totals.update(t.kind for t in result.events)
            totals["additional"] += len(result.events) - len(doc.labels)
    print("AUDIT", part, dict(sorted(totals.items())), flush=True)
    return audited


def main():
    docs = load(Path("/corpus"))
    inventory(docs)
    part = "dev"
    sample = split(docs)[part]
    audited = audit(part, sample)
    batches = groups(sample)
    for dictionary in (False, True):
        label = "dictionary" if dictionary else "basic"
        answers = {d.key: recognize(d.pages, dictionary=dictionary) for d in sample}
        show(part, label, *summarize(batches, audited, answers))
        causes = Counter(f.reason for batch in batches for f in answers[batch[0].key] if f.reason)
        print("SUMMARY", part, label, "checks", dict(sorted(causes.items())))


if __name__ == "__main__":
    try:
        main()
    except Exception as exc:
        tb = exc.__traceback__
        while tb:
            if Path(tb.tb_frame.f_code.co_filename).parent == Path("/study"):
                print("study error at", tb.tb_frame.f_code.co_name, tb.tb_lineno)
            tb = tb.tb_next
        sys.exit(1)

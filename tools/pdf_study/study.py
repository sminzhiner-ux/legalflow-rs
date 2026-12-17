"""Внешняя проверка. Из исключений наружу не попадают данные."""

from collections import Counter
from pathlib import Path
import sys

from corpus import inventory, load, split
from reference import read_again, verify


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
        if not result.exclusion:
            totals.update(t.kind for t in result.events)
            totals["additional"] += len(result.events) - len(doc.labels)
    print("AUDIT", part, dict(sorted(totals.items())), flush=True)
    return audited


def main():
    docs = load(Path("/corpus"))
    inventory(docs)
    audit("dev", split(docs)["dev"])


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

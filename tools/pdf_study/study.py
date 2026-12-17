"""Внешняя проверка. Из исключений наружу не попадают данные."""

from collections import Counter
from contextlib import redirect_stderr, redirect_stdout
from io import StringIO
from pathlib import Path
import sys

from corpus import groups, inventory, load, require, split
from extract import additional_forms, recognize
from metrics import KINDS, exclusion, show, summarize
from reference import Target, read_again, verify


def audit(part, docs, root, output):
    totals = Counter()
    audited = {}
    for doc in docs:
        other = read_again((root / "pdf" / (doc.key + ".pdf")).read_bytes())
        result = verify(doc.pages, other, doc.labels)
        audited[doc.key] = result
        totals.update(pdf=1, labels=len(doc.labels), evidenced=result.checked,
                      supported=result.supported)
        status = result.exclusion or ("positive" if result.events else "negative")
        totals[("tagged_" if doc.labels else "untagged_") + status] += 1
        for doubt in result.doubts:
            totals["cause_" + doubt] += 1
        if not result.exclusion:
            totals.update(t.kind for t in result.events)
            totals["additional"] += len(result.events) - len(doc.labels)
    print("AUDIT", part, dict(sorted(totals.items())), file=output)
    return audited


def compare(part, sample, root, output):
    require(part in ("dev", "control"))
    audited = audit(part, sample, root, output)
    batches = groups(sample)
    exact = {}
    forms = Counter()
    for dictionary in (False, True):
        label = "dictionary" if dictionary else "basic"
        answers = {}
        matches = Counter()
        for doc in sample:
            found = recognize(doc.pages, dictionary=dictionary)
            require(found == recognize(doc.pages, dictionary=dictionary))
            answers[doc.key] = found
        for batch in batches:
            if exclusion(batch, audited):
                continue
            key = batch[0].key
            auto = Counter(Target(f.kind, f.page, f.day, f.at) for f in answers[key] if not f.reason)
            for event in (auto & Counter(audited[key].events)).elements():
                matches[key, event] += 1
        exact[label] = matches
        if dictionary:
            for key, event in (matches - exact["basic"]).elements():
                match = next(f for f in answers[key] if not f.reason
                             and Target(f.kind, f.page, f.day, f.at) == event)
                forms[additional_forms(match.quote)] += 1
        show(part, label, *summarize(batches, audited, answers), output=output)
    for a, b in (("dictionary", "basic"), ("basic", "dictionary")):
        diff = Counter(event.kind for _, event in (exact[a] - exact[b]).elements())
        print("SUMMARY", part, "only", a, {k: diff[k] for k in KINDS}, file=output)
    print("SUMMARY", part, "new_forms", dict(sorted(forms.items())), file=output)


def main(output):
    root = Path("/corpus")
    docs = load(root)
    inventory(docs, output)
    for part, sample in split(docs).items():
        if part == "dev" or "--include-control" in sys.argv[1:]:
            compare(part, sample, root, output)


def run():
    # Библиотечные предупреждения и текст исключения могут содержать данные.
    output = StringIO()
    try:
        with redirect_stdout(StringIO()), redirect_stderr(StringIO()):
            main(output)
    except Exception as exc:
        tb = exc.__traceback__
        while tb:
            if Path(tb.tb_frame.f_code.co_filename).parent == Path("/study"):
                print("study error at", tb.tb_frame.f_code.co_name, tb.tb_lineno)
            tb = tb.tb_next
        return 1
    print(output.getvalue(), end="")
    return 0


if __name__ == "__main__":
    sys.exit(run())

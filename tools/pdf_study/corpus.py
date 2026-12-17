"""Реестр и разделение до подбора правил. Доступны только при внешней проверке."""

import csv
from collections import defaultdict
from dataclasses import dataclass
from hashlib import sha256
from pathlib import Path
import re

from reader import read_pdf


# Прогон 49980005677 до подбора правил. Только общие отпечатки состава.
EXPECTED = {
    "dev": "04b8bcf98d80b06c7257e6c1bee22fcefde5fae83744415ccd589a8552fce359",
    "control": "47c73863b6af4530e89669f8548cd03530ec5c68165681021547ff55f91609ba",
}


@dataclass(frozen=True)
class Copy:
    key: str
    case: str
    digest: str
    count: int
    pages: tuple[str, ...]
    labels: tuple[dict, ...]


def rows(path):
    with path.open(encoding="utf-8-sig", newline="") as stream:
        return list(csv.DictReader(stream, delimiter=";"))


def require(ok):
    if not ok:
        raise ValueError("Нарушена целостность внешней подборки")


def load(root: Path):
    manifest = rows(root / "manifest.csv")
    labels = defaultdict(list)
    for row in rows(root / "schedule.csv"):
        labels[row["Код"]].append(row)
    keys = {row["id"] for row in manifest}
    require(len(keys) == len(manifest) == 151)
    require(keys == {p.stem for p in (root / "pdf").glob("*.pdf")})
    require(labels.keys() <= keys and len(labels) == 89 and sum(map(len, labels.values())) == 91)
    docs = []
    for row in manifest:
        key = row["id"]
        require(re.fullmatch(r"[\w.-]+", key))
        path = root / "pdf" / (key + ".pdf")
        require(not path.is_symlink() and path.stat().st_size <= 32 * 1024**2)
        data = path.read_bytes()
        require(sha256(data).hexdigest() == row["sha256"])
        tagged = tuple(labels.get(key, ()))
        require(all(r["Код дела"] == row["case"] for r in tagged))
        count = int(row["pages"])
        pages = read_pdf(data)
        docs.append(Copy(key, row["case"], row["sha256"], count,
                         pages if len(pages) == count else (), tagged))
    require(len({d.case for d in docs}) == 23 and sum(d.count for d in docs) == 505)
    return docs


def groups(docs):
    """Компоненты связности по всем трём признакам повтора."""
    owner = {}
    components = {}
    for doc in docs:
        signals = {("bytes", doc.digest)}
        if doc.pages:
            text = "".join("".join(page.split()) for page in doc.pages)
            signals.add(("text", sha256(text.encode()).digest()))
        signals.update(("act", r["Группа акта"]) for r in doc.labels if r["Группа акта"])
        matches = {owner[s] for s in signals if s in owner}
        copies = [doc]
        for previous in matches:
            other, other_signals = components.pop(previous)
            signals.update(other_signals)
            copies.extend(other)
        require(all(d.case == doc.case for d in copies))
        components[doc.key] = copies, signals
        owner.update(dict.fromkeys(signals, doc.key))
    return [sorted(copies, key=lambda d: (d.digest, d.key))
            for copies, _ in components.values()]


def split(docs):
    by_case = defaultdict(list)
    for doc in docs:
        by_case[doc.case].append(doc)
    order = sorted(by_case, key=lambda c: (-len(by_case[c]), sha256(c.encode()).digest()))
    parts = {"dev": [], "control": []}
    for n, case in enumerate(order, 1):
        parts["dev" if n % 3 == 2 else "control"].extend(by_case[case])
    return parts


def fingerprint(docs):
    keys = sorted((d.case, d.key, d.digest) for d in docs)
    return sha256(repr(keys).encode()).hexdigest()


def inventory(docs, output):
    groups(docs)  # В том числе проверка пересечений до разделения.
    for part, copies in split(docs).items():
        require(fingerprint(copies) == EXPECTED[part])
        print(part, fingerprint(copies), file=output)
        print(part, "cases pdf pages read_failures extra_copies",
              len({d.case for d in copies}), len(copies), sum(d.count for d in copies),
              sum(not d.pages for d in copies), len(copies) - len(groups(copies)), file=output)

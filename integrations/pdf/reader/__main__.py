"""Текст страниц приходит по каналу ввода. Параметров дела и готовых дат нет."""

from dataclasses import asdict
import json
import sys

from recognition import CONDITIONAL, VIDEO, recognize
from language import CASE_NUMBER, different_subjects, normalize
from instructions import instructions
from orders import HEADING


def sections(raw):
    """До смыслового разбора отделяем распорядительную часть от вводной."""
    pages = raw.removesuffix("\f").split("\f")
    headings = [(n, m.start()) for n, page in enumerate(pages) for m in HEADING.finditer(page)]
    if len(headings) != 1:
        return None
    first, start = headings[0]
    if len(pages) - first > 4:
        return None
    chosen = [(first + 1, pages[first][start:].strip())]
    chosen.extend((n + 1, pages[n].strip()) for n in range(first + 1, len(pages)))
    if sum(len(body) for _, body in chosen) > 12000:
        return None
    text = normalize(" ".join(pages))
    return sorted(set(CASE_NUMBER.findall(text))), different_subjects(text), chosen


def read(raw):
    pages = tuple(raw.removesuffix("\f").split("\f"))
    text = normalize(" ".join(pages))
    numbers = sorted(set(CASE_NUMBER.findall(text)))
    video = bool(VIDEO.search(text))
    return {
        "numbers": numbers,
        "separate": different_subjects(text),
        "instructions": list(instructions(pages)),
        "findings": [dict(asdict(f), video=video, conditional=f.reason == CONDITIONAL)
                     for f in recognize(pages)],
    }


if __name__ == "__main__":
    raw = sys.stdin.buffer.read().decode()
    value = sections(raw) if sys.argv[1:] == ["--sections"] else read(raw)
    print(json.dumps(value, default=str, ensure_ascii=False))

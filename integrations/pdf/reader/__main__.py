"""Текст страниц приходит по каналу ввода. Параметров дела и готовых дат нет."""

from dataclasses import asdict
import json
import sys

from recognition import VIDEO, recognize
from language import CASE_NUMBER, different_subjects, normalize


def read(raw):
    pages = tuple(raw.removesuffix("\f").split("\f"))
    if not all(p.strip() for p in pages):
        return {"warning": "В PDF есть страница без текста. Откройте оригинал."}
    text = normalize(" ".join(pages))
    numbers = sorted(set(CASE_NUMBER.findall(text)))
    return {
        "numbers": numbers,
        "separate": different_subjects(text),
        "findings": [dict(asdict(f), video=bool(VIDEO.search(text))) for f in recognize(pages)],
    }


if __name__ == "__main__":
    print(json.dumps(read(sys.stdin.buffer.read().decode()), default=str, ensure_ascii=False))

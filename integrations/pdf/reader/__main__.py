"""Текст страниц приходит по каналу ввода. Параметров дела и готовых дат нет."""

from dataclasses import asdict
import json
import sys

from recognition import CONDITIONAL, VIDEO, recognize
from language import CASE_NUMBER, different_subjects, normalize
from instructions import instructions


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
    print(json.dumps(read(sys.stdin.buffer.read().decode()), default=str, ensure_ascii=False))

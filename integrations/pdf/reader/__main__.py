"""Текст страниц приходит по каналу ввода. Параметров дела и готовых дат нет."""

from dataclasses import asdict
import json
import sys

from recognition import CONDITIONAL, VIDEO, recognize
from language import normalize
from instructions import instructions
from boundaries import main_text, numbers, scope, sections, separate


def read(raw):
    pages, ambiguous = main_text(tuple(raw.removesuffix("\f").split("\f")))
    if ambiguous:
        return {"warning": "В PDF несколько распорядительных частей. Сверьте оригинал."}
    text = normalize(" ".join(pages))
    video = bool(VIDEO.search(text))
    return {
        "numbers": numbers(text),
        "separate": separate(pages, text),
        "instructions": list(scope(pages, instructions(pages))),
        "findings": list(scope(pages, (dict(asdict(f), video=video, conditional=f.reason == CONDITIONAL)
                                       for f in recognize(pages)))),
    }


if __name__ == "__main__":
    raw = sys.stdin.buffer.read().decode()
    value = sections(raw.removesuffix("\f").split("\f")) if sys.argv[1:] == ["--sections"] else read(raw)
    print(json.dumps(value, default=str, ensure_ascii=False))

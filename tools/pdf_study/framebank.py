"""Применимость фреймов оцениваем отдельно, без актов и без модели SRL."""

import csv
from pathlib import Path
import re


def rows(name):
    with (Path("/dictionary") / name).open(encoding="utf-8-sig") as stream:
        yield from csv.DictReader(stream, delimiter="\t", quoting=csv.QUOTE_NONE)


def main():
    slots = {r["ConstrIndex"] for r in rows("framebank_dict_cx_items.txt")
             if re.search(r"врем|срок|момент|дата", r["Role"], re.I)}
    frames = list(rows("framebank_dict_cx.txt"))
    print("FRAME constructions with_time_role", len(frames), len(slots))
    for verb in ("назначить", "отложить", "перенести", "отменить", "объявить", "продолжить"):
        hits = {r["ConstrIndex"] for r in frames
                if verb in re.findall("[а-яё]+", r["KeyLexemes"].lower())}
        print("FRAME", verb, len(hits), len(hits & slots))


if __name__ == "__main__":
    main()

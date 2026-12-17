"""Внешняя проверка. Из исключений наружу не попадают данные."""

from pathlib import Path
import sys

from corpus import inventory, load


def main():
    docs = load(Path("/corpus"))
    inventory(docs)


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

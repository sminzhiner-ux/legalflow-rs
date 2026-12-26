"""Один этап проверки поставки. Каждый этап начинает новый процесс службы."""
import json
from pathlib import Path
import sqlite3
import sys

from demo_ai import calendar, model
from demo_ai_service import report, settings
from demo_scenario import answer, done, event, start, until
from demo_telegram import key, telegram

STATE = Path("/state")
DB = STATE / "db"
FIRST = STATE / "first.json"
EXE = "/legalflow"
PAUSE = "2030-01-15T15:00:00Z"
LATER = "2030-01-15T15:05:00Z"


def case():
    with sqlite3.connect("file:/state/db?mode=ro", uri=True) as db:
        (value,), = db.execute("SELECT payload FROM cases").fetchall()
        return json.loads(value)


def collect(chat, at):
    messages, files = [], []
    for _ in range(4):
        messages.extend(chat.tick(at=at))
        files.extend(chat.files)
        until(lambda: done(EXE, STATE))
    return messages, files


def opening(chat):
    start(chat)
    files = list(chat.files)
    until(lambda: done(EXE, STATE))
    assert not chat.tick()
    files.extend(chat.files)
    previous, = files
    fields = event(previous, True)
    assert fields["DTSTART"] == "20300128T080000Z"
    assert len(case()["kad"]["entries"]) == 40
    with FIRST.open("x") as ticket:
        json.dump([fields["UID"], int(fields["SEQUENCE"])], ticket)
    print("40 записей. Одна сводка и один файл на 28 января, 11:00 МСК.")


def receipt(chat, orders):
    messages, files = collect(chat, "2030-01-15T10:02:00Z")
    notice, = messages
    assert all(s in notice["text"] for s in ("28.01.2030 11:00", "30.01.2030 11:00"))
    assert len(files) == 1 + orders
    files.sort(key=lambda part: "DTSTART;VALUE=DATE" in part)
    move = event(files[0], True)
    old, sequence = json.loads(FIRST.read_text())
    assert old == move["UID"] and int(move["SEQUENCE"]) > sequence
    assert move["DTSTART"] == "20300130T080000Z"
    if orders:
        deadline = event(files[1], True)
        assert deadline["DTSTART;VALUE=DATE"] == "20300122"
        assert deadline["DTEND;VALUE=DATE"] == "20300123"
        assert "25.01.2030" not in notice["text"]
    assert len(list(Path("/archive").rglob("*.pdf"))) == 1
    print("Перенос на 30 января, 11:00 МСК. Номер события прежний, версия увеличена.")


def pause(chat):
    alert, = chat.tick(at=PAUSE)
    assert "КАД на паузе" in alert["text"] and not chat.files
    assert not chat.tick(at=PAUSE) and not chat.files
    state, = chat.tick("Проверки", at=PAUSE)
    assert "Пауза с" in state["text"] and "1 из 1" in state["text"]
    print("Одна пауза. Повторной выдачи нет.")


def ready():
    documents = case()["archive"]["entries"]
    return (len(documents) >= 2 and any(item.get("mail") for item in documents)
            and any(not item.get("mail") for item in documents)
            and all(d.get("pdf") and d.get("file") and not d.get("error") for d in documents))


def restore(chat):
    state, = chat.tick("Проверки", at=LATER)
    assert "Пауза с" in state["text"] and "1 из 1" in state["text"] and not chat.files
    assert not chat.tick(at=LATER, restore=PAUSE) and not chat.files
    until(ready)
    assert not chat.tick(at=LATER) and not chat.files
    assert len(case()["kad"]["entries"]) == 41
    assert len(list(Path("/archive").rglob("*.pdf"))) == 1
    card, = chat.tick("/lf40 Д-011/2030", at=LATER)
    assert "30.01.2030 11:00" in card["text"] and not chat.files
    assert "По данным КАД" in card["text"] and "Почта ·" in card["text"]
    assert not chat.tick(key(card, "В календарь · 30.01"), at=LATER)
    current, = chat.files
    assert event(current, None)["DTSTART"] == "20300130T080000Z"
    print("После остановки проверен пропуск. Два источника, один PDF, выдача по запросу.")


def run(phase, mode):
    assert __debug__ and mode in ("move", "orders")
    orders = mode == "orders"

    def generate(task):
        if "pages" in task:
            return answer(task, "ok" if orders else "empty")
        return calendar(task)

    with telegram() as chat, model() as ai:
        ai.produce = generate
        env = settings(EXE, Path("/tmp"), ai, timeout=8000, document=True)
        chat.last_id = chat.base = 100 * ("open", "receipt", "pause", "restore").index(phase)
        with chat.run(EXE, STATE, env, source="/input/source.json", mail="/mail", policy="/input/rights"):
            if phase == "open":
                opening(chat)
            elif phase == "receipt":
                receipt(chat, orders)
            elif phase == "pause":
                pause(chat)
            else:
                restore(chat)
        assert all(call[0] == "/p/legalflow/v1/chat/completions" for call in ai.calls)
        assert report(EXE, STATE)["обращений"] == (1 if phase == "open" else 3 + orders)


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("Нужен полный режим проверки.")
    run(*sys.argv[1:])

"""Отмена во время ожидания подтверждения от чата или ответа модели."""
import hashlib
import json
import os
from pathlib import Path
import sqlite3
import sys
import threading
import time

from demo_ai import calendar, model
from demo_ai_service import report, settings
from demo_scenario import until
from demo_telegram import key, telegram

ROOT = Path("/state")
SETTINGS = dict(source="/input/source.json", mail="/mail", policy="/input/rights")
PAUSE = "2030-01-16T09:00:00Z"
BEFORE = "2030-01-17T08:59:55Z"
CANCEL = "2030-01-17T09:00:00Z"
AFTER = "2030-01-17T09:01:00Z"


def phase(chat, name):
    if name == "lost":
        messages = chat.tick("Проверки", at=PAUSE)
        assert len(messages) == 2 and not chat.files
        report, = [m["text"] for m in messages if "Проверки на" in m["text"]]
        assert "Пауза с" in report and "Почта не проверена" in report
        assert sum("КАД на паузе" in m["text"] for m in messages) == 1
    elif name == "mail":
        report, = chat.tick("Проверки", at="2030-01-16T09:02:00Z")
        assert "Пауза с" in report["text"] and "Почта не проверена" not in report["text"]
        with sqlite3.connect("file:/state/db?mode=ro", uri=True) as db:
            assert db.execute("SELECT count(*) FROM mail_receipts").fetchone() == (4,)
        assert not chat.files
    elif name == "resume":
        report, = chat.tick("Проверки", at="2030-01-16T09:03:00Z", restore=PAUSE)
        assert "Пауза с" not in report["text"] and "не проверено 0 из 1" in report["text"]
        assert not chat.files
    elif name == "late":
        delayed(chat)
    elif name in ("repeat", "repeat-ai"):
        assert not chat.tick(at=AFTER) and not chat.files
        with sqlite3.connect("file:/state/db?mode=ro", uri=True) as db:
            expected = 5 if name == "repeat" else 2
            assert db.execute("SELECT count(*) FROM mail_receipts").fetchone() == (expected,)
        cancellation_saved()
        # Первое нажатие именно после перезапуска. Потеря кнопки не должна
        # выглядеть как отказ от устаревшей выдачи.
        old = (ROOT / "old-button").read_text()
        reminder, = chat.tick(old, at=AFTER)
        assert "Заседание отменено" in reminder["text"] and "прежнюю запись в календаре" in reminder["text"]
        assert not chat.files and not chat.uncertain
        assert not chat.tick(old, at=AFTER) and not chat.files
        card, = chat.tick("/lf40 Д-011/2030", at=AFTER)
        assert "Дело на контроле" in card["text"] and "В календарь · 31.01" not in str(card) and not chat.files
        if name == "repeat-ai":
            assert "22.01.2030" in card["text"] and "25.01.2030" not in card["text"]
        cancellation_saved()
        kind = "move" if name == "repeat" else "orders"
        original, = Path("/archive").rglob("*.pdf")
        with original.open("rb") as f:
            assert hashlib.file_digest(f, "sha256").hexdigest() == Path(f"/input/{kind}.sha256").read_text().strip()


def cancellation_saved():
    with sqlite3.connect("file:/state/db?mode=ro", uri=True) as db:
        case = json.loads(db.execute("SELECT payload FROM cases").fetchone()[0])
        (state,), = db.execute("SELECT state FROM hearings").fetchall()
        assert json.loads(state) == "Cancelled"
        assert len(case["kad"]["entries"]) == 43
        assert {"a41", "a42", "a43"} <= {row["event"]["id"] for row in case["kad"]["entries"]}


def wait_for_page():
    page = Path("/pages/romashka11.first.demo.html")
    for _ in range(300):
        if 'id="a43"' in page.read_text():
            return
        time.sleep(0.025)
    raise AssertionError("Ожидается учебная отмена")


def delayed_model(chat):
    release = threading.Event()
    premature = threading.Event()

    def hold(data):
        result = calendar(data)
        assert "DTSTART:20300131T113000Z" in result
        (ROOT / "sending").touch(exist_ok=False)
        if not release.wait(13):
            premature.set()
        return result

    with model(port=16432) as ai:
        ai.produce = hold
        env = settings("/legalflow", Path("/tmp"), ai, document=True, timeout=15000)
        with chat.run("/legalflow", ROOT, env, **SETTINGS):
            try:
                move, = chat.tick(at=BEFORE)
                assert "30.01.2030 12:30" in move["text"] and "31.01.2030 14:30" in move["text"]
                assert not chat.files
                until(lambda: (ROOT / "sending").exists())
                wait_for_page()
                cancel, = chat.tick(at=CANCEL)
                assert "отменено" in cancel["text"].lower() and "31.01.2030 14:30" in cancel["text"]
                assert not chat.files
                cancellation_saved()
            finally:
                release.set()

            def received():
                return any(row["задача"] == "Заседание" and row["время"] == BEFORE
                           and row["результат"] == "Ответ не применён" and row["выход"] == 21
                           for row in report("/legalflow", ROOT)["задания"])

            until(received)
            assert not premature.is_set() and len(ai.calls) == 1
            assert not chat.tick(at=AFTER) and not chat.files
            old = key(move, "В календарь · 31.01")
            (ROOT / "old-button").write_text(old)
            card, = chat.tick("/lf40 Д-011/2030", at=AFTER)
            assert "22.01.2030" in card["text"] and not chat.files
            assert "В календарь · 31.01" not in str(card)


def delayed(chat):
    started = threading.Event()
    release = threading.Event()
    premature = threading.Event()

    def hold(text):
        if "31.01.2030 14:30" in text and not started.is_set():
            (ROOT / "sending").touch(exist_ok=False)
            started.set()
            if not release.wait(11):
                premature.set()

    def submit(at):
        chat.service.stdin.write(at + "\n")
        chat.service.stdin.flush()
        result = json.loads(chat.service.stdout.readline())
        assert result["as_of"] == at and not result["warnings"]

    chat.on_text = hold
    chat.files, chat.messages = [], []
    submit(BEFORE)
    assert started.wait(10)
    try:
        wait_for_page()
        submit(CANCEL)
        cancellation_saved()
    finally:
        release.set()
    for _ in range(2):
        assert json.loads(chat.service.stdout.readline()) == {"telegram": False}
    assert not chat.files
    assert not premature.is_set()
    move, cancellation = chat.messages
    assert "30.01.2030 11:00" in move["text"] and "31.01.2030 14:30" in move["text"]
    assert "отменено" in cancellation["text"].lower() and "31.01.2030 14:30" in cancellation["text"]
    old = key(move, "В календарь · 31.01")
    (ROOT / "old-button").write_text(old)


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError
    name = sys.argv[1]
    with telegram() as chat:
        chat.last_id = chat.base = 500 + 20 * ("lost", "mail", "resume", "late", "repeat", "ai", "repeat-ai").index(name)
        env = {k: v for k, v in os.environ.items() if not k.startswith("LEGALFLOW_AI_")}
        if name == "ai":
            delayed_model(chat)
        else:
            with chat.run("/legalflow", ROOT, env, **SETTINGS):
                phase(chat, name)
        print("Закончена проверка", name)

"""Одна проверенная копия акта из письма, отдельные задания разбора и календаря."""
import json
from pathlib import Path
import sqlite3
import sys
import tempfile
import threading

from check_ai_calendar import by_ai, cancel, done, edit, until
from check_telegram_orders import prepare
from demo_ai import calendar, model
from demo_ai_service import report, settings
from demo_telegram import key, telegram
from pdf_study.demo import demo

LATER = "2030-01-15T10:02:00Z"


def answer(task, mode):
    (page, text), = task["pages"]
    assert page == 2 and "ОПРЕДЕЛИЛ" in text and "Перенести" in text
    assert all(word not in text for word in ("просит", "Ромашка", "УСТАНОВИЛ", "5 февраля"))
    hearing = dict(kind="move", page=2, day="2030-01-30", at="11:00:00",
                   quote="Перенести судебное заседание с 28 января 2030 года на 30 января 2030 года, 11:00 по Москве, зал 7.")
    ours = dict(role="истец", action="представить расчёт", page=2, day="2030-01-22",
                quote="Предложить истцу представить расчёт не позднее 22 января 2030 года.")
    other = dict(role="ответчик", action="представить отзыв", page=2, day="2030-01-25",
                 quote="Обязать ответчика представить отзыв не позднее 25.01.2030.")
    value = dict(hearings=[hearing], orders=[ours, other])
    if mode == "time":
        hearing["at"] = "15:00:00"
    if mode == "quote":
        ours["quote"] = "private-reply"
    if mode == "page":
        other["page"] = 1
    if mode == "party":
        other["role"] = "истец"
    if mode == "array":
        value = [value["hearings"], value["orders"]]
    if mode == "empty":
        value["orders"] = []
    return json.dumps(value, ensure_ascii=False)


def read_status(exe, root):
    return [r for r in report(exe, root)["задания"] if r["задача"] == "Разбор акта"]


def run(exe, root, ai, chat, mode):
    prepare(exe, root)
    env = settings(exe, root, ai, document=True, timeout=11000,
                   document_timeout=1500 if mode == "timeout" else None)
    received = threading.Event()
    release = threading.Event()

    def produce(task):
        if "pages" not in task:
            return calendar(task)
        received.set()
        release.wait(13)
        return answer(task, mode)

    ai.produce = produce
    with chat.run(exe, root, env):
        assert not chat.tick() and not chat.files
        assert received.wait(5)
        assert len(ai.calls) == 1
        with sqlite3.connect(root / "db") as db:
            db.execute("BEGIN IMMEDIATE")
            saved = json.loads(db.execute("SELECT payload FROM cases").fetchone()[0])
            assert not any(d.get("pdf") for d in saved["archive"]["entries"])
        if mode == "cancel":
            cancel(root)
            assert any("отменено" in m["text"].lower() for m in chat.tick(at=LATER))
            assert not chat.files
        elif mode == "manual":
            edit(exe, root)
            chat.tick(at=LATER)
            assert not chat.files
        elif mode == "revoke":
            path = Path(env["LEGALFLOW_AI_POLICY"])
            row, = json.loads(path.read_text())
            del row["document"]
            path.write_text(json.dumps([row]))
        elif mode == "repeat":
            assert not chat.tick() and not chat.files and len(ai.calls) == 1
        elif mode == "timeout":
            until(lambda: done(exe, root))
        if mode not in ("restart", "offline"):
            release.set()
            until(lambda: done(exe, root))
            row, = read_status(exe, root)
            assert row["обращений"] == 1
            if mode == "timeout":
                assert row["вход"] is None and row["выход"] is None
            else:
                assert row["вход"] == 42 and row["выход"] == 21
            assert row["результат"] == ("ИИ" if mode in ("ok", "repeat") else "Программа"), (mode, row)
            messages = list(chat.tick(at=LATER))
            files = list(chat.files)
            if mode == "manual":
                card, = chat.tick("/lf40 Д-011/2030", at=LATER)
                files.extend(chat.files)
                assert "12:30" in card["text"]
                if not any("20300130T093000Z" in f for f in files):
                    chat.tick(key(card, "В календарь · 30.01"), at=LATER)
                    files.extend(chat.files)
            elif mode != "cancel":
                move, = messages
                assert "30.01.2030" in move["text"] and "22.01.2030" in move["text"]
                assert "25.01.2030" not in move["text"]
            until(lambda: done(exe, root))
            chat.tick(at=LATER)
            files.extend(chat.files)
            assert any("20300122" in f for f in files)
            assert all(by_ai(f) and "20300125" not in f and "private-reply" not in f for f in files)
            if mode == "cancel":
                assert len(files) == 1
            else:
                stamp = "20300130T093000Z" if mode == "manual" else "20300130T080000Z"
                assert len(files) == 2 and any(stamp in f for f in files)
            assert not chat.tick(at=LATER) and not chat.files
    release.set()
    if mode == "offline":
        (root / "mail" / "inbox.json").rename(root / "mail" / "offline")
    with chat.run(exe, root, env):
        messages = chat.tick(at=LATER)
        if mode in ("restart", "offline"):
            assert any("30.01.2030" in m["text"] for m in messages)
            until(lambda: done(exe, root))
            assert not chat.tick(at=LATER) and len(chat.files) == 2
            row, = read_status(exe, root)
            assert row["результат"] == "Программа"
        else:
            assert not messages and not chat.files
        assert not chat.tick(at=LATER) and not chat.files
        assert sum("pages" in str(data) for _, _, data in ai.calls) == 1
        with sqlite3.connect(root / "db") as db:
            jobs = str(db.execute("SELECT data FROM ai_jobs").fetchall())
            assert not any(text in jobs for text in ("Д-011", "quote", "истец", "private-reply"))
            assert "private-reply" not in str(db.execute("SELECT payload FROM cases").fetchall())


def denied(exe, root, ai, chat, mode):
    prepare(exe, root)
    if mode == "another":
        data = demo(deadlines=True, case="Д-012/2030")
        for name in ["2.pdf", "romashka11/a41/move.pdf"]:
            (root / "mail" / name).write_bytes(data)
    env = settings(exe, root, ai, document=True, no_cloud=mode == "cloud",
                   originals={"only": []} if mode == "excluded" else None)
    with chat.run(exe, root, env):
        chat.tick()
        until(lambda: done(exe, root))
        assert not any("pages" in str(data) for _, _, data in ai.calls)
        if mode != "another":
            assert len(chat.files) == 2 and not ai.calls


if __name__ == "__main__":
    failures = []
    for mode in ("ok", "time", "quote", "page", "party", "array", "empty", "repeat", "cancel", "manual", "revoke",
                 "restart", "offline", "timeout", "another", "excluded", "cloud"):
        try:
            with tempfile.TemporaryDirectory() as tmp, model() as ai, telegram() as chat:
                scenario = denied if mode in ("another", "excluded", "cloud") else run
                scenario(sys.argv[1], Path(tmp), ai, chat, mode)
        except Exception as error:
            error.add_note("Сценарий разбора " + mode)
            failures.append(error)
    if failures:
        raise ExceptionGroup("Не прошёл разбор акта", failures)

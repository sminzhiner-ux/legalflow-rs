"""Одна проверенная копия акта из письма, отдельные задания разбора и календаря."""
import json
from copy import deepcopy
from pathlib import Path
import sqlite3
import subprocess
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
RESTART = {"restart", "offline", "published", "rollback", "retry"}


def original(root, data):
    for name in ["2.pdf", "romashka11/a41/move.pdf"]:
        (root / "mail" / name).write_bytes(data)


def again_from_card(root):
    source = root / "source"
    data = json.loads(source.read_text())
    events = data["cards"][0]["kad"]["events"]
    duplicate = deepcopy(events[-1])
    duplicate.update(id="a41", date="2030-01-14")
    duplicate["hearing"]["order"] = 3
    duplicate["hearing"]["decision"]["local"] = "2030-01-30T11:00:00"
    events.append(duplicate)
    source.write_text(json.dumps(data))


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
    if mode in ("line", "page_tail"):
        original(root, demo(deadlines=True, tail="line" if mode == "line" else "page"))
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
        assert all(t not in str(ai.calls) for t in ("Подпись", "Судья", "Банковские", "Приложение",
                                                   "Закрытый маркер", "вымышлены"))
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
        if mode not in RESTART:
            release.set()
            until(lambda: done(exe, root))
            row, = read_status(exe, root)
            assert row["обращений"] == 1
            if mode == "timeout":
                assert row["вход"] is None and row["выход"] is None
            else:
                assert row["вход"] == 42 and row["выход"] == 21
            success = mode in ("ok", "repeat", "line", "page_tail")
            assert row["результат"] == ("ИИ" if success else "Программа"), (mode, row)
            messages = list(chat.tick(at=LATER))
            files = list(chat.files)
            if mode == "manual":
                card, = chat.tick("/lf40 Д-011/2030", at=LATER)
                files.extend(chat.files)
                # Впервые прочитанное определение даёт 11:00, правка уже на 12:30.
                # ADR-018 сохраняет выбор и требует сверки нового основания.
                assert "12:30" in card["text"] and "требует сверки" in card["text"]
                assert "В календарь · 30.01" not in str(card["reply_markup"])
                assert all("20300130T" not in f for f in files)
                path = root / "manual"
                confirmed = json.loads(path.read_text())
                confirmed["reports"][0]["edited_at"] = LATER
                path.write_text(json.dumps(confirmed))
                subprocess.check_output([exe, "replay", path, "--db", root / "db"])
                card, = chat.tick("/lf40 Д-011/2030", at=LATER)
                assert "12:30" in card["text"] and "Время подтверждено юристом" in card["text"]
                files.extend(chat.files)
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
    if mode in RESTART - {"restart"}:
        (root / "mail" / "inbox.json").rename(root / "mail" / "offline")
    if mode == "published":
        with sqlite3.connect(root / "db") as db:
            case = json.loads(db.execute("SELECT payload FROM cases").fetchone()[0])
            for doc in case["archive"]["entries"]:
                doc["error"] = "Запись оригинала не подтверждена. Требуется сверка файла."
            db.execute("UPDATE cases SET payload=?", (json.dumps(case),))
    if mode == "rollback":
        with sqlite3.connect(root / "db") as db:
            db.execute("""CREATE TRIGGER interrupted BEFORE UPDATE ON cases
                          WHEN json_type(NEW.payload,'$.archive.entries[0].pdf')='object'
                          BEGIN SELECT RAISE(ABORT, 'interrupted'); END""")
        with chat.run(exe, root, env):
            assert not chat.tick(at=LATER) and not chat.files
            assert not done(exe, root)
        with sqlite3.connect(root / "db") as db:
            assert not db.execute("SELECT json_extract(payload,'$.archive.entries[0].pdf') FROM cases").fetchone()[0]
            db.execute("DROP TRIGGER interrupted")
    if mode == "retry":
        with chat.run(exe, root, dict(env, LEGALFLOW_PYTHON=str(root / "unavailable"))):
            chat.tick(at=LATER)
            assert not done(exe, root)
            with sqlite3.connect(root / "db") as db:
                assert db.execute("SELECT json_extract(payload,'$.archive.entries[0].pdf.retry') FROM cases").fetchone()[0]
    if mode == "repeat":
        again_from_card(root)
    check_at = "2030-01-15T15:00:00Z" if mode == "repeat" else LATER
    with chat.run(exe, root, env):
        messages = chat.tick(at=check_at)
        if mode in RESTART:
            if mode != "retry":
                assert any("30.01.2030" in m["text"] for m in messages)
            files = list(chat.files)
            until(lambda: done(exe, root))
            assert not chat.tick(at=LATER)
            files.extend(chat.files)
            assert len(files) == 2 and any("20300122" in f for f in files)
            assert any("20300130T080000Z" in f for f in files)
            row, = read_status(exe, root)
            assert row["результат"] == "Программа"
        else:
            assert not messages and not chat.files
        assert not chat.tick(at=check_at) and not chat.files
        assert sum("pages" in str(data) for _, _, data in ai.calls) == 1
        with sqlite3.connect(root / "db") as db:
            if mode == "repeat":
                row = json.loads(db.execute("SELECT payload FROM cases").fetchone()[0])
                assert "a41" in str(row["kad"])
            jobs = str(db.execute("SELECT data FROM ai_jobs").fetchall())
            assert not any(text in jobs for text in ("Д-011", "quote", "истец", "private-reply"))
            assert "private-reply" not in str(db.execute("SELECT payload FROM cases").fetchall())


def denied(exe, root, ai, chat, mode):
    prepare(exe, root)
    if mode == "another":
        original(root, demo(deadlines=True, case="Д-012/2030"))
    elif mode == "header":
        original(root, demo(case="Д-012 / 2030", clauses=["См. дело Д-011/2030."]))
    elif mode == "unclear":
        original(root, demo(tail="unclear"))
    elif mode == "dispute":
        original(root, demo(clauses=["Истцу представить отзыв не позднее 21.01.2030.",
                                     "В рамках другого обособленного спора: 1.",
                                     "Предложить истцу представить расчёт",
                                     "не позднее 22 января 2030 года."]))
    elif mode == "previous":
        with chat.run(exe, root):
            chat.tick()
            assert len(chat.files) == 2
        with sqlite3.connect(root / "db") as db:
            case = json.loads(db.execute("SELECT payload FROM cases").fetchone()[0])
            for doc in case["archive"]["entries"]:
                doc["pdf"].pop("instruction_version")
            db.execute("UPDATE cases SET payload=?", (json.dumps(case),))
            db.execute("PRAGMA user_version=20")
    env = settings(exe, root, ai, document=True, no_cloud=mode == "cloud",
                   originals={"only": []} if mode == "excluded" else None)
    with chat.run(exe, root, env):
        chat.tick()
        files = list(chat.files)
        until(lambda: done(exe, root))
        chat.tick()
        files.extend(chat.files)
        assert not any("pages" in str(data) for _, _, data in ai.calls)
        if mode in ("excluded", "cloud"):
            assert len(files) == 2 and not ai.calls
        if mode == "dispute":
            assert any("20300121" in f for f in files)
            assert all("20300122" not in f for f in files)
        if mode == "previous":
            assert not files and not ai.calls
            with sqlite3.connect(root / "db") as db:
                payload = json.loads(db.execute("SELECT payload FROM cases").fetchone()[0])
                assert all(d["pdf"]["instruction_version"] for d in payload["archive"]["entries"])


if __name__ == "__main__":
    failures = []
    for mode in ("ok", "time", "quote", "page", "party", "array", "empty", "repeat", "cancel", "manual", "revoke",
                 "line", "page_tail", "timeout", *sorted(RESTART),
                 "another", "header", "unclear", "dispute", "previous", "excluded", "cloud"):
        try:
            with tempfile.TemporaryDirectory() as tmp, model() as ai, telegram() as chat:
                local = {"another", "header", "unclear", "dispute", "previous", "excluded", "cloud"}
                scenario = denied if mode in local else run
                scenario(sys.argv[1], Path(tmp), ai, chat, mode)
        except Exception as error:
            error.add_note("Сценарий разбора " + mode)
            failures.append(error)
    if failures:
        raise ExceptionGroup("Не прошёл разбор акта", failures)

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
RESTART = {"restart", "offline", "published", "rollback", "retry", "renamed"}
TAILS = {"line": "line", "page_tail": "page", "signature": "signature"}


def original(root, data):
    for name in ["2.pdf", "romashka11/a41/move.pdf"]:
        (root / "mail" / name).write_bytes(data)


def again_from_card(root, title=None):
    source = root / "source"
    data = json.loads(source.read_text())
    events = data["cards"][0]["kad"]["events"]
    duplicate = deepcopy(events[-1])
    duplicate.update(id="a41", date="2030-01-14")
    if title:
        duplicate["title"] = title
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
    if mode in TAILS:
        original(root, demo(deadlines=True, tail=TAILS[mode]))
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
                                                   "Закрытый маркер", "вымышлены", "МАРКЕР", "24.01.2030"))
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
            success = mode in ("ok", "repeat") or mode in TAILS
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
                confirmed["reports"].append(dict(confirmed["reports"][0], edited_at=LATER))
                path.write_text(json.dumps(confirmed))
                subprocess.check_output([exe, "replay", path, "--db", root / "db"])
                notice, = chat.tick(at=LATER)
                assert "12:30" in notice["text"]
                files.extend(chat.files)
                until(lambda: done(exe, root))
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
    if mode == "renamed":
        stored, = (root / "case").rglob("*.pdf")
        stored.rename(stored.with_name("Прочитано.pdf"))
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
            if mode == "renamed":
                row = json.loads(db.execute("SELECT payload FROM cases").fetchone()[0])
                assert all(doc["file"]["path"].endswith("Прочитано.pdf") for doc in row["archive"]["entries"])
            if mode == "repeat":
                row = json.loads(db.execute("SELECT payload FROM cases").fetchone()[0])
                assert "a41" in str(row["kad"])
            jobs = str(db.execute("SELECT data FROM ai_jobs").fetchall())
            assert not any(text in jobs for text in ("Д-011", "quote", "истец", "private-reply"))
            assert "private-reply" not in str(db.execute("SELECT payload FROM cases").fetchall())


def old_finding(exe, root, ai, chat, mode):
    """В базе 20 у акта ещё нет установленной связи с заседанием."""
    prepare(exe, root)
    clauses = ["Истцу представить отзыв не позднее 21.01.2030."]
    foreign = mode == "old_appendix"
    day, time = ("31", "15") if foreign else ("30", "16")
    quote = f"Назначить заседание на {day} января 2030 года в {time}:00 по Москве."
    if not foreign:
        clauses.extend(["В рамках обособленного спора № 1:", quote,
                        "В рамках обособленного спора № 2:", "Оставить ходатайство без рассмотрения."])
    original(root, demo(hearing=False, clauses=clauses, tail="foreign" if foreign else None))
    with chat.run(exe, root, {"LEGALFLOW_PYTHON": str(root / "unavailable")}):
        chat.tick()
    with sqlite3.connect(root / "db") as db:
        case = json.loads(db.execute("SELECT payload FROM cases").fetchone()[0])
        for doc in case["archive"]["entries"]:
            assert doc["pdf"]["retry"]
            doc["pdf"] = dict(
                instruction_version=1, separate=True,
                numbers=["д-011/2030", "д-012/2030"] if foreign else ["д-011/2030"],
                findings=[dict(kind="set", page=3 if foreign else 2, quote=quote, day=f"2030-01-{day}",
                               at=time + ":00:00", zone="Europe/Moscow")],
                instructions=[dict(page=2, role="истец", quote=clauses[0], action="представить отзыв",
                                   day="2030-01-21")])
        db.execute("UPDATE cases SET payload=?", (json.dumps(case),))
        db.execute("PRAGMA user_version=20")
    env = settings(exe, root, ai, document=True)
    with chat.run(exe, root, env):
        files = []
        for _ in range(3):
            chat.tick(at=LATER)
            files.extend(chat.files)
            until(lambda: done(exe, root))
        assert not any("pages" in str(data) for _, _, data in ai.calls)
        assert all("20300131T" not in f and "20300130T130000Z" not in f for f in files)
        with sqlite3.connect(root / "db") as db:
            case = json.loads(db.execute("SELECT payload FROM cases").fetchone()[0])
            for doc in case["archive"]["entries"]:
                text = doc["pdf"]
                assert text["instruction_version"] == 2 and text["numbers"] == ["д-011/2030"]
                assert text["instructions"][0]["day"] == "2030-01-21"
                assert all(item["reason"] and item["day"] is None for item in text["findings"])
                if foreign:
                    assert not text["findings"] and "Д-012" not in str(text)


def denied(exe, root, ai, chat, mode):
    prepare(exe, root)
    if mode == "another":
        original(root, demo(deadlines=True, case="Д-012/2030"))
    elif mode in ("header", "previous_header"):
        original(root, demo(case="Д-012 / 2030", clauses=["См. дело Д-011/2030.",
                                                        "Истцу представить отзыв не позднее 21.01.2030."]))
    elif mode == "unclear":
        original(root, demo(tail="unclear"))
    elif mode == "unknown":
        original(root, demo(clauses=["БАНКОВСКИЕ РЕКВИЗИТЫ: МАРКЕР."]))
    elif mode == "quoted":
        original(root, demo(tail="quoted"))
    elif mode in ("dispute", "two_disputes", "previous_dispute"):
        clauses = ["Истцу представить отзыв не позднее 21.01.2030.",
                   "В рамках другого обособленного спора: 1.",
                   "Предложить истцу представить расчёт",
                   "не позднее 22 января 2030 года."]
        if mode == "two_disputes":
            clauses[1] = "В рамках обособленного спора № 1: 1."
            clauses.extend(["В рамках обособленного спора № 2: 1.",
                            "Истцу представить документы не позднее 23.01.2030."])
        original(root, demo(clauses=clauses))
    if mode.startswith("previous"):
        with chat.run(exe, root):
            chat.tick()
            if mode == "previous":
                assert len(chat.files) == 2
        with sqlite3.connect(root / "db") as db:
            case = json.loads(db.execute("SELECT payload FROM cases").fetchone()[0])
            for doc in case["archive"]["entries"]:
                pdf = doc["pdf"]
                if mode == "previous":
                    pdf.pop("instruction_version")
                else:
                    pdf.update(instruction_version=1, numbers=["д-011/2030"], separate=False)
                    if mode == "previous_dispute":
                        pdf["instructions"][1].update(day="2030-01-22", reason=None)
            db.execute("UPDATE cases SET payload=?", (json.dumps(case),))
            db.execute("PRAGMA user_version=20")
    env = settings(exe, root, ai, document=True, no_cloud=mode == "cloud",
                   originals={"only": []} if mode == "excluded" else None)
    with chat.run(exe, root, env):
        files = []
        for _ in range(3):
            chat.tick()
            files.extend(chat.files)
            until(lambda: done(exe, root))
        assert not any("pages" in str(data) for _, _, data in ai.calls)
        if mode == "quoted":
            assert not any("20300131T" in f for f in files)
            with sqlite3.connect(root / "db") as db:
                case = json.loads(db.execute("SELECT payload FROM cases").fetchone()[0])
                assert all(doc["pdf"]["warning"] for doc in case["archive"]["entries"])
        if mode in ("excluded", "cloud"):
            assert len(files) == 2 and not ai.calls
        if mode in ("dispute", "two_disputes"):
            with sqlite3.connect(root / "db") as db:
                payload = json.loads(db.execute("SELECT payload FROM cases").fetchone()[0])
                text = payload["archive"]["entries"][0]["pdf"]
                items = text["instructions"]
                assert len(items) == (2 if mode == "dispute" else 3)
                assert not text["separate"] and items[0]["day"] == "2030-01-21"
                assert all(item["day"] is None and item["reason"] for item in items[1:])
            assert any("DTSTART;VALUE=DATE:20300121" in f for f in files), (len(files), len(ai.calls))
            assert all("DTSTART;VALUE=DATE:20300122" not in f and
                       "DTSTART;VALUE=DATE:20300123" not in f for f in files)
        if mode.startswith("previous"):
            assert not files and not ai.calls
            with sqlite3.connect(root / "db") as db:
                payload = json.loads(db.execute("SELECT payload FROM cases").fetchone()[0])
                for doc in payload["archive"]["entries"]:
                    pdf = doc["pdf"]
                    assert pdf["instruction_version"] == 2
                    if mode == "previous_header":
                        assert len(pdf["numbers"]) == 2
                    if mode == "previous_dispute":
                        our, other = pdf["instructions"]
                        assert our["day"] == "2030-01-21" and other["day"] is None and other["reason"]


if __name__ == "__main__":
    failures = []
    for mode in ("ok", "time", "quote", "page", "party", "array", "empty", "repeat", "cancel", "manual", "revoke",
                 *TAILS, "timeout", *sorted(RESTART),
                 "another", "header", "unclear", "unknown", "dispute", "two_disputes", "previous",
                 "previous_header", "previous_dispute", "quoted", "old_appendix", "old_dispute", "excluded", "cloud"):
        try:
            with tempfile.TemporaryDirectory() as tmp, model() as ai, telegram() as chat:
                local = {"another", "header", "unclear", "unknown", "quoted", "dispute", "two_disputes", "excluded", "cloud"}
                scenario = denied if mode in local or mode.startswith("previous") else run
                if mode.startswith("old_"):
                    scenario = old_finding
                scenario(sys.argv[1], Path(tmp), ai, chat, mode)
        except Exception as error:
            error.add_note("Сценарий разбора " + mode)
            failures.append(error)
    if failures:
        raise ExceptionGroup("Не прошёл разбор акта", failures)

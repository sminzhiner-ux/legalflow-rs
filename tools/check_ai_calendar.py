"""Служба и личный чат. Независимые воспроизведения одного вымышленного события."""
from pathlib import Path
import json
import shutil
import sqlite3
import subprocess
import sys
import tempfile
import threading
import time

from check_telegram_orders import prepare
from demo_ai import model, calendar
from demo_ai_service import settings, report
from demo_telegram import key, rights, telegram


def until(predicate):
    for _ in range(220):
        if predicate():
            return
        time.sleep(0.025)
    raise AssertionError("Ожидаемое задание не завершилось")


def done(exe, root):
    return all(row["результат"] != "Нет подтверждённого результата"
               for row in report(exe, root)["задания"])


def by_ai(file):
    assert file.count("BEGIN:VEVENT") == 1 and "VALARM" not in file
    return file.index("DESCRIPTION:") < file.index("UID:")


def success(exe, root, ai, chat):
    env = settings(exe, root, ai)
    release = threading.Event()

    def pause(data):
        release.wait(6)
        return calendar(data)

    ai.produce = pause
    with chat.run(exe, root, env):
        move, = chat.tick()
        assert "30.01.2030" in move["text"] and not chat.files
        until(lambda: len(ai.calls) == 2)
        assert not chat.tick(key(move, "В календарь · 30.01")) and not chat.files
        assert not chat.tick(key(move, "В календарь · 22.01")) and not chat.files
        release.set()
        until(lambda: done(exe, root))
        assert not chat.tick()
        files = sorted(chat.files)
        assert len(files) == 2 and all(map(by_ai, files))
        assert any("20300130T080000Z" in f for f in files) and any("20300122" in f for f in files)
        assert not chat.tick() and not chat.files
    with chat.run(exe, root, env):
        card, = chat.tick("/lf40 Д-011/2030")
        assert not chat.files
        assert not chat.tick(key(card, "В календарь · 30.01"))
        assert len(chat.files) == 1 and by_ai(chat.files[0])
        assert len(ai.calls) == 2
        page, = chat.tick("Покажи сроки ответчика")
        assert not chat.tick(key(page, "В календарь")) and not chat.files
        until(lambda: len(ai.calls) == 3 and done(exe, root))
        assert not chat.tick() and len(chat.files) == 1
        assert by_ai(chat.files[0]) and "20300125" in chat.files[0]
        assert not chat.tick() and not chat.files
        stats = report(exe, root)
        assert stats["обращений"] == len(ai.calls) == 3
        assert {r["задача"]: r["обращений"] for r in stats["по_подключениям"]} == {"Срок": 2, "Заседание": 1}
        assert all(j["результат"] == "ИИ" and j["вход"] == 42 and j["выход"] == 21
                   for j in stats["задания"])
        assert all(p == "/p/legalflow/v1/chat/completions" for p, _, _ in ai.calls)
        assert all("ООО" not in str(b) for _, _, b in ai.calls)
        with sqlite3.connect(root / "db") as db:
            rows = str(db.execute("SELECT data FROM ai_jobs").fetchall())
            assert "DTSTART" not in rows and "Ромашка" not in rows and "VEVENT" not in rows


def refusal(exe, root, ai, chat, mode):
    env = settings(exe, root, ai, timeout=200 if mode == "delay" else 3500)
    ai.mode = mode
    with chat.run(exe, root, env):
        move, = chat.tick()
        assert not chat.files and "30.01.2030" in move["text"]
        until(lambda: len(ai.calls) == 2 and done(exe, root))
        assert not chat.tick() and len(chat.files) == 2 and not any(map(by_ai, chat.files))
        assert any("20300130T080000Z" in f for f in chat.files)
        assert not chat.tick() and not chat.files
        assert len(ai.calls) == report(exe, root)["обращений"] == 2


def denied(exe, root, ai, chat, option):
    env = settings(exe, root, ai, no_cloud=option == "cloud",
                   originals={"only": []} if option == "document" else None)
    if option == "route":
        path = Path(env["LEGALFLOW_AI_CONFIG"])
        path.write_text(path.read_text().replace("legalflow", "changed"))
    if option == "off":
        del env["LEGALFLOW_AI_CONFIG"]
    with chat.run(exe, root, env):
        move, = chat.tick()
        assert "30.01.2030" in move["text"]
        assert len(chat.files) == 2 and not any(map(by_ai, chat.files))
        assert not chat.tick() and not chat.files
        assert not ai.calls and report(exe, root)["обращений"] == 0

def cancel(root):
    mail = root / "mail"
    items = json.loads((mail / "inbox.json").read_text())
    items.append(dict(items[1], uid=4, received_at="2030-01-15T10:01:00Z"))
    (mail / "inbox.json").write_text(json.dumps(items))
    shutil.copyfile(mail / "2.headers", mail / "4.headers")
    cancel = (mail / "2.txt").read_text().replace("a41", "a42").replace("об отложении", "об отмене")
    (mail / "4.txt").write_text(cancel.replace("3 | 30.01.2030 11:00 | Europe/Moscow | зал 7", "4 | отменено"))


def edit(exe, root):
    key = dict(case_id="romashka11", proceeding_id="first", court_id="demo", hearing_id="session",
               number="Д-011/2030", court="Учебный суд Москвы")
    item = dict(act_id="a41", edited_at="2030-01-15T10:01:00Z", author="Юрист",
                action=dict(kind="manual", local="2030-01-30T12:30:00"))
    path = root / "manual"
    path.write_text(json.dumps(dict(hearing=key, as_of="2030-01-15T10:02:00Z", reports=[item])))
    subprocess.check_output([exe, "replay", path, "--db", root / "db"])


def change(exe, root, ai, chat, option):
    env = settings(exe, root, ai, timeout=8000)
    release = threading.Event()

    def pause(data):
        release.wait(10)
        return calendar(data)

    ai.produce = pause
    at = "2030-01-15T10:02:00Z"
    with chat.run(exe, root, env):
        move, = chat.tick()
        assert "30.01.2030" in move["text"] and not chat.files
        until(lambda: len(ai.calls) == 2)
        if option == "restart":
            pass
        elif option == "cancel":
            cancel(root)
            assert any("отменено" in m["text"].lower() for m in chat.tick(at=at))
            assert not chat.files
        elif option == "manual":
            edit(exe, root)
            chat.tick(at=at)
            assert not chat.files
        elif option == "access":
            rights(root, {})
            assert not chat.tick(at=at) and not chat.files
        else:
            Path(env["LEGALFLOW_AI_POLICY"]).write_text("[]")
            assert not chat.tick(at=at) and len(chat.files) == 2
            assert not any(map(by_ai, chat.files))
        if option != "restart":
            release.set()
            until(lambda: done(exe, root))
            chat.tick(at=at)
            if option == "cancel":
                assert len(chat.files) == 1 and "20300122" in chat.files[0]
            elif option == "manual":
                assert not any("20300130T080000Z" in f for f in chat.files)
                card, = chat.tick("/lf40 Д-011/2030", at=at)
                assert "12:30" in card["text"]
            else:
                assert not chat.files
            assert not chat.tick(at=at) and not chat.files
    release.set()
    if option == "restart":
        with chat.run(exe, root, env):
            assert not chat.tick(at=at)
            assert len(chat.files) == 2 and not any(map(by_ai, chat.files))
            assert not chat.tick(at=at) and not chat.files
    if option != "manual":
        assert len(ai.calls) == 2


if __name__ == "__main__":
    cases = [(success,)]
    cases += [(refusal, mode) for mode in ("error", "delay", "extra")]
    cases += [(denied, mode) for mode in ("cloud", "document", "off", "route")]
    cases += [(change, mode) for mode in ("cancel", "access", "revoke", "restart", "manual")]
    for scenario, *args in cases:
        with tempfile.TemporaryDirectory() as tmp, model() as ai, telegram() as chat:
            directory = Path(tmp)
            prepare(sys.argv[1], directory)
            scenario(sys.argv[1], directory, ai, chat, *args)

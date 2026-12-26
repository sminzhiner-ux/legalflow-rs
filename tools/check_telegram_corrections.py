"""Личный ответ к конкретному заседанию, повтор и смена источника."""
from copy import deepcopy
import json
from pathlib import Path
import sqlite3
import sys
import tempfile
import threading

from check_ai_calendar import cancel, done, until
from check_ai_document import again_from_card
from check_full_service import event, time_in_moscow
from check_service_archive import fresh, start
from check_telegram_orders import prepare
from demo_ai import calendar, model
from demo_ai_service import settings
from demo_telegram import LINK, key, rights, telegram


def at(minute):
    return f"2030-01-15T10:{minute:02}:00Z"


def edits(root):
    with sqlite3.connect(root / "db") as db:
        return [json.loads(row[0]) for row in db.execute(
            "SELECT payload FROM reports WHERE json_extract(payload,'$.edited_at') IS NOT NULL ORDER BY id")]


def slot(chat, time, ai=False):
    part, = chat.files
    item = event(part, ai)
    assert time_in_moscow(item) == time and "зал 7" in part
    return item


def ask(chat, notice, minute, selector="Исправить"):
    prompt, = chat.tick(key(notice, selector), at=at(minute))
    assert "Ответить" in prompt["text"] and "Д-011/2030" in prompt["text"]
    assert not chat.files and prompt["test_id"] > 0
    return prompt


def confirm(chat, prompt, minute, time):
    text = f"30.01.2030 {time}"
    result, = chat.tick(text, at=at(minute), reply=prompt)
    assert text in result["text"] and "подтверждено юристом" in result["text"]
    return result


def timeline(exe, root, chat):
    prepare(exe, root)
    with chat.run(exe, root):
        move, = chat.tick()
        assert len(chat.files) == 2
        previous = event(chat.files[0], False)
        button = key(move, "Исправить")
        assert not chat.tick(button, user=18)
        prompt = ask(chat, move, 0)
        assert not chat.tick("30.01.2030 12:30")
        assert not chat.tick("30.01.2030 12:30", reply=prompt, user=18)
        assert not chat.tick("30.01.2030 12:30", reply=dict(prompt, test_id=99))
        invalid, = chat.tick("31.02.2030 11:15", reply=prompt)
        assert "Проверьте дату" in invalid["text"] and not edits(root)
        assert not chat.tick("30.01.2030 12:30", reply=prompt)
    with chat.run(exe, root):
        first = confirm(chat, invalid, 1, "12:30")
        assert "Правка времени юристом" in first["text"] and "перенесено" not in first["text"]
        assert "Было 30.01.2030 11:00" in first["text"]
        changed = slot(chat, "30.01.2030 12:30")
        assert changed["UID"] == previous["UID"]
        assert int(changed["SEQUENCE"]) > int(previous["SEQUENCE"])
        assert not chat.tick("30.01.2030 12:30", at=at(2), reply=invalid) and not chat.files
        assert not chat.tick(button, at=at(2))
        card, = chat.tick("/lf40 Д-011/2030", at=at(2))
        assert "30.01.2030 12:30" in card["text"] and "22.01.2030" in card["text"]
        assert not chat.tick(key(first, "В календарь · 30.01"), at=at(2))
        assert slot(chat, "30.01.2030 12:30")["SEQUENCE"] == changed["SEQUENCE"]
        second = confirm(chat, ask(chat, card, 2), 3, "13:45")
        slot(chat, "30.01.2030 13:45")
        choose = ask(chat, second, 4)
        undo, = chat.tick(key(choose, "Отменить правку"), at=at(4))
        slot(chat, "30.01.2030 12:30")
        assert "12:30" in undo["text"]
        choose = ask(chat, undo, 5)
        final, = chat.tick(key(choose, "Выбирать автоматически"), at=at(5))
        assert "30.01.2030 11:00" in final["text"]
        slot(chat, "30.01.2030 11:00")
        assert not chat.tick(at=at(6)) and not chat.files
        history = edits(root)
        assert [edit["action"]["kind"] for edit in history] == ["manual", "manual", "undo", "automatic"]
        assert all(edit["author"] == "Владелец" and edit["act_id"] == "a41" for edit in history)
        ask_again = ask(chat, final, 6)
        assert "Отменить правку" not in str(ask_again)
        old, = chat.tick("12.01.2030 10:00", at=at(7), reply=ask_again)
        assert "время уже прошло" in old["text"] and not chat.files
        correction = ask(chat, old, 8)
        resumed, = chat.tick(key(correction, "Отменить правку"), at=at(9))
        assert "Отмена правки" in resumed["text"]
        slot(chat, "30.01.2030 11:00")


def closed(exe, root, chat, mode):
    prepare(exe, root)
    with chat.run(exe, root):
        move, = chat.tick()
        prompt = ask(chat, move, 0)
        if mode == "revoked":
            rights(root, {})
            assert not chat.tick(at=at(1))
            rights(root, {LINK: dict(since=101, subscribed=True)})
            assert not chat.tick("30.01.2030 12:30", at=at(2), reply=prompt)
        else:
            cancel(root)
            cancelled, = chat.tick(at=at(2))
            assert "отменено" in cancelled["text"] and "Исправить" not in str(cancelled)
            stale, = chat.tick("30.01.2030 12:30", at=at(3), reply=prompt)
            assert "Правка не применена" in stale["text"]
            assert not chat.tick(key(move, "Исправить"), at=at(4))
        assert not chat.files and not edits(root)


def concurrent(exe, root, chat):
    env = fresh(root)
    source = root / "source"
    data = json.loads(source.read_text())
    events = data["cards"][0]["kad"]["events"]
    other = deepcopy(events[-1])
    other["id"] = "another"
    other["hearing"].update(id="other", order=1)
    events.insert(0, other)
    source.write_text(json.dumps(data))
    with chat.run(exe, root, env):
        first = start(chat)
        assert len(chat.files) == 2
        prompt = ask(chat, first, 1, "Исправить · 28.01.2030 11:00 · session")
        again_from_card(root)
        later = "2030-01-15T15:00:00Z"
        moved, = chat.tick(at=later)
        assert "30.01.2030" in moved["text"]
        stale, = chat.tick("30.01.2030 12:30", at=later, reply=prompt)
        assert "Правка не применена" in stale["text"] and not edits(root)
        card, = chat.tick("/lf40 Д-011/2030", at=later)
        assert "30.01.2030 11:00" in card["text"] and "28.01.2030 11:00" in card["text"]


def dispute(exe, root, chat, mode):
    prepare(exe, root)
    with chat.run(exe, root):
        move, = chat.tick()
        assert len(chat.files) == 2
        again_from_card(root)
        path = root / "source"
        data = json.loads(path.read_text())
        facts = data["cards"][0]["kad"]["events"][-1]["hearing"]["decision"]
        facts[mode] = "зал 5" if mode == "room" else "Asia/Yekaterinburg"
        path.write_text(json.dumps(data))
        later = "2030-01-15T15:00:00Z"
        warning, = chat.tick(at=later)
        assert not chat.files and "свер" in warning["text"].lower()
        prompt, = chat.tick(key(warning, "Исправить"), at=later)
        denied, = chat.tick("30.01.2030 12:30", at=later, reply=prompt)
        assert "Правка не применена" in denied["text"] and not edits(root)
        assert not chat.files
        chat.tick(key(move, "В календарь · 30.01"), at=later)
        assert not chat.files


def interrupted(exe, root, chat):
    prepare(exe, root)
    with chat.run(exe, root):
        chat.reject = "20300130"
        move, = chat.tick()
        assert all("20300130" not in file for file in chat.files)
        chat.reject = "20300130"
        prompt = ask(chat, move, 1)
        with sqlite3.connect(root / "db") as db:
            db.execute("""
                CREATE TRIGGER interrupted BEFORE UPDATE ON telegram
                WHEN json_extract(OLD.state,'$.pending.command.Correction.Apply') IS NOT NULL
                AND json_extract(NEW.state,'$.pending') IS NULL
                AND EXISTS (SELECT 1 FROM reports WHERE json_extract(payload,'$.edited_at') IS NOT NULL)
                BEGIN SELECT RAISE(ABORT,'interrupted'); END
            """)
        result = chat.tick("30.01.2030 12:30", at=at(2), reply=prompt)
        assert not result and not chat.files and not edits(root)
        with sqlite3.connect(root / "db") as db:
            db.execute("DROP TRIGGER interrupted")
            pending = json.loads(db.execute("SELECT state FROM telegram").fetchone()[0])["pending"]
            assert "Apply" in pending["command"]["Correction"]
    with chat.run(exe, root):
        result, = chat.tick(at=at(3))
        assert "30.01.2030 12:30" in result["text"]
        slot(chat, "30.01.2030 12:30")
        assert len(edits(root)) == 1
        with sqlite3.connect(root / "db") as db:
            state, = db.execute("SELECT state FROM hearings").fetchone()
            assert json.loads(state)["Scheduled"] == dict(
                start="2030-01-30T09:30:00Z", room="зал 7", zone="Europe/Moscow")
        assert not chat.tick(at=at(4)) and not chat.files


def delayed(exe, root, chat, ai):
    prepare(exe, root)
    env = settings(exe, root, ai, timeout=11000)
    release = threading.Event()

    def slow(data):
        if "20300130T080000Z" in str(data):
            release.wait(12)
        return calendar(data)

    ai.produce = slow
    with chat.run(exe, root, env):
        move, = chat.tick()
        until(lambda: len(ai.calls) == 2)
        files = list(chat.files)
        prompt, = chat.tick(key(move, "Исправить"))
        files.extend(chat.files)
        confirm(chat, prompt, 1, "12:30")
        files.extend(chat.files)
        release.set()
        for _ in range(3):
            until(lambda: done(exe, root))
            assert not chat.tick(at=at(2))
            files.extend(chat.files)
        assert len(files) == 2
        assert any("20300122" in f for f in files)
        assert any("20300130T093000Z" in f for f in files)
        assert all("20300130T080000Z" not in f for f in files)
        assert len(edits(root)) == 1


if __name__ == "__main__":
    errors = []
    for mode in ("timeline", "cancel", "revoked", "concurrent", "room", "zone", "interrupted", "slow"):
        try:
            with tempfile.TemporaryDirectory() as tmp, telegram() as chat:
                root = Path(tmp)
                if mode in ("cancel", "revoked"):
                    closed(sys.argv[1], root, chat, mode)
                elif mode == "interrupted":
                    interrupted(sys.argv[1], root, chat)
                elif mode == "slow":
                    with model() as ai:
                        delayed(sys.argv[1], root, chat, ai)
                elif mode in ("room", "zone"):
                    dispute(sys.argv[1], root, chat, mode)
                elif mode == "concurrent":
                    concurrent(sys.argv[1], root, chat)
                else:
                    timeline(sys.argv[1], root, chat)
        except Exception as error:
            error.add_note("Правка с телефона " + mode)
            errors.append(error)
    if errors:
        raise ExceptionGroup("Не прошла ручная сверка", errors)

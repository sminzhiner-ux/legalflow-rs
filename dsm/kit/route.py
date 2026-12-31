"""Одна часть контрольной недели. Только вымышленное дело и местные получатели."""
from datetime import datetime, timedelta, timezone
import json
from pathlib import Path
import sqlite3
import subprocess
import sys

from check import EXE, STATE, case, collect, ready, same_event
from demo_ai import calendar, model
from demo_ai_service import report, settings
from demo_scenario import answer, done, event, until
from demo_telegram import key, telegram

TICKET = STATE / "calendar-version"
BUTTON = STATE / "before-cancellation"
POSITION = STATE / "next-update"
CARD = "/lf40 Д-011/2030"
MSK = timezone(timedelta(hours=3))


def clock(day, time):
    hour, minute = map(int, time.split(":"))
    local = datetime(2030, 1, day, hour, minute, tzinfo=MSK)
    return local.astimezone(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def info():
    return json.loads(subprocess.check_output([EXE, "service-info", "--db", STATE / "db"]))


def check_letters(count):
    with sqlite3.connect("file:/state/db?mode=ro", uri=True) as db:
        assert db.execute("SELECT COUNT(*) FROM mail_receipts").fetchone() == (count,)
    assert len(case()["mail"]["entries"]) == 1
    same_event()


def delivery(chat, at, first=None):
    # Принятие текста и выдача вложения могут попасть в разные циклы.
    messages, files = [], []
    if first is not None:
        messages.extend(chat.tick(first, at=at))
        files.extend(chat.files)
        until(lambda: done(EXE, STATE))
    more, parts = collect(chat, at)
    notice, = messages + more
    return notice, files + parts


def version(files, date, *, initial=False, generated=True):
    file, = files
    fields = event(file, generated)
    assert fields["DTSTART"] == date
    uid, number = fields["UID"], int(fields["SEQUENCE"])
    if initial:
        assert not TICKET.exists()
    else:
        old, previous = json.loads(TICKET.read_text())
        assert uid == old and number > previous
    TICKET.write_text(json.dumps([uid, number]))


def phase(chat, day, step):
    def at(time):
        return clock(day, time)

    def reply(command, time, **options):
        message, = chat.tick(command, at=at(time), **options)
        assert not chat.files
        return message

    def checked(time, *, restored=None):
        text = reply("Проверки", time, restore=restored)["text"]
        assert "не проверено 0 из 1" in text and "Пауза с" not in text
        assert "Почта не проверена" not in text
        stamp = f"{day}.01.2030 {time}:00 МСК"
        assert "КАД · последняя успешная проверка - " + stamp in text
        assert "Почта · последняя успешная проверка - " + stamp in text

    if step == "open":
        party = reply(CARD, "09:00")
        choice = reply(key(party, "Ромашка"), "09:00")
        summary, files = delivery(chat, at("09:00"), key(choice, "Взять на контроль"))
        assert "Первая сводка" in summary["text"] and "28.01.2030 11:00" in summary["text"]
        assert len(case()["kad"]["entries"]) == 40
        version(files, "20300128T080000Z", initial=True)
    elif step == "move":
        notice, files = delivery(chat, at("10:01"))
        assert "Было 28.01.2030 11:00" in notice["text"] and "Стало 30.01.2030 11:00" in notice["text"]
        version(files, "20300130T080000Z")
    elif step == "published":
        assert not chat.tick(at=at("12:00")) and not chat.files
        until(ready)
        card = reply(CARD, "12:01")
        assert all(s in card["text"] for s in ("30.01.2030 11:00", "По данным КАД", "Почта ·"))
        check_letters(1)
    elif step == "offline":
        assert "Почта не проверена" in reply("Проверки", "09:00")["text"]
    elif step == "online":
        assert "Почта не проверена" not in reply("Проверки", "09:06")["text"]
        check_letters(2)
        checked("12:00")
    elif step == "restart":
        checked("12:05")
        check_letters(2)
    elif step == "pause":
        alert, = chat.tick(at=at("12:00"))
        assert "КАД на паузе" in alert["text"] and not chat.files
        assert info()["пауза_кад"] == at("12:00")
    elif step == "mail":
        text = reply("Проверки", "12:05")["text"]
        assert "Пауза с" in text and "1 из 1" in text and "Почта не проверена" not in text
        check_letters(3)
    elif step == "resume":
        # Возврата страницы недостаточно. Нужна команда для этой паузы.
        assert "Пауза с" in reply("Проверки", "12:20")["text"]
        checked("12:21", restored=at("12:00"))
    elif step == "later":
        move, files = delivery(chat, at("12:00"))
        assert "Было 30.01.2030 11:00" in move["text"] and "Стало 31.01.2030 14:30" in move["text"]
        version(files, "20300131T113000Z", generated=False)
        BUTTON.write_text(key(move, "В календарь · 31.01"))
    elif step == "cancel":
        notice, files = delivery(chat, at("12:00"))
        assert "отменено" in notice["text"].lower() and "31.01.2030 14:30" in notice["text"]
        assert not files
    elif step == "button":
        note = reply(BUTTON.read_text(), "10:00")
        assert "Заседание отменено" in note["text"] and "прежнюю запись в календаре" in note["text"]
    elif step == "repeat":
        assert not chat.tick(BUTTON.read_text(), at=at("10:01")) and not chat.files
        card = reply(CARD, "10:02")
        assert "Дело на контроле" in card["text"] and "В календарь ·" not in str(card)
        assert "Будущие заседания не указаны." in card["text"] and "Заседание ·" not in card["text"]
        checked("12:00")
    elif step == "finish":
        assert not chat.tick(at=at("09:00")) and not chat.files
        with sqlite3.connect("file:/state/db?mode=ro", uri=True) as db:
            assert db.execute("SELECT count(*) FROM mail_receipts").fetchone() == (4,)
    elif step == "morning":
        checked("06:30")
    else:
        raise ValueError
    if step in ("published", "online", "restart", "resume", "later", "cancel", "repeat"):
        checked("18:00")


def run(day, step):
    with telegram() as chat, model(port=16432) as ai:
        # Позицию следующего обновления определяет имитатор по уже выданным
        # командам, независимо от того, что служба прочитала из базы.
        offset = 0 if step == "open" else int(POSITION.read_text())
        chat.base = max(0, offset - 1)
        chat.last_id = 100 * chat.base
        ai.produce = lambda task: answer(task, "empty") if "pages" in task else calendar(task)
        if step == "later":
            ai.mode = "error"
        env = settings(EXE, Path("/tmp"), ai, document=True, timeout=8000)
        with chat.run(EXE, STATE, env, source="/input/source.json", mail="/mail", policy="/input/rights"):
            phase(chat, day, step)
        assert chat.offsets[0] == offset
        state = info()
        assert not state["неизвестная_доставка"]
        expected = chat.base + len(chat.updates) + 1
        assert state["чат"] == {"имитация": True, "позиция": expected,
                                "обработка": False, "ожидают": 0, "без_подтверждения": False}
        POSITION.write_text(str(expected))
        assert len(ai.calls) == {"open": 1, "move": 2, "later": 1}.get(step, 0)
        if step == "finish":
            assert report(EXE, STATE)["обращений"] == 4
        print("Имитация. Январь 2030.", day, step, "Обращений к учебной модели", len(ai.calls))


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError
    run(int(sys.argv[1]), sys.argv[2])

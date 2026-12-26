"""Один этап проверки поставки. Каждый этап начинает новый процесс службы."""
import json
from pathlib import Path
import sqlite3
import subprocess
import sys

from demo_ai import calendar, model
from demo_ai_service import report, settings
from demo_scenario import answer, done, event, start, until
from demo_telegram import key, telegram

STATE = Path("/state")
DB = STATE / "db"
FIRST = STATE / "first.json"
MOVED = STATE / "moved.json"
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
    ticket = {k: move.get(k) for k in ("UID", "SEQUENCE", "DTSTART", "SUMMARY", "DURATION", "LOCATION")}
    deadline_id = None
    if orders:
        deadline = event(files[1], True)
        deadline_id = deadline["UID"]
        assert deadline_id != move["UID"]
        assert deadline["DTSTART;VALUE=DATE"] == "20300122"
        assert deadline["DTEND;VALUE=DATE"] == "20300123"
        assert "22.01.2030" in notice["text"] and "25.01.2030" not in notice["text"]
    with MOVED.open("x") as out:
        json.dump([ticket, deadline_id], out)
    assert len(list(Path("/archive").rglob("*.pdf"))) == 1
    print("Перенос на 30 января, 11:00 МСК. Номер события прежний, версия увеличена.")


def check_mail(message, clock, orders):
    assert "Почта не проверена" not in message
    assert f"Почта · последняя успешная проверка - 15.01.2030 {clock} МСК" in message
    with sqlite3.connect("file:/state/db?mode=ro", uri=True) as db:
        receipts = {uid for uid, in db.execute("SELECT uid FROM mail_receipts")}
    docs = case()["archive"]["entries"]
    letters = [d["mail"]["uid"] for d in docs if d.get("mail")]
    expected = 1 if orders else 2
    assert len(letters) == len(set(letters)) == expected
    assert len(receipts) == expected + 1 and set(letters) < receipts


def pause(chat, orders):
    alert, = chat.tick(at=PAUSE)
    assert "КАД на паузе" in alert["text"] and not chat.files
    assert not chat.tick(at=PAUSE) and not chat.files
    state, = chat.tick("Проверки", at=PAUSE)
    assert "Пауза с" in state["text"] and "1 из 1" in state["text"] and not chat.files
    check_mail(state["text"], "18:00:00", orders)
    info = json.loads(subprocess.check_output([EXE, "service-info", "--db", DB]))
    assert info["пауза_кад"] == PAUSE and info["чат"]["имитация"]
    print("Одна пауза. Повторной выдачи нет.")


def ready():
    documents = case()["archive"]["entries"]
    return (len(documents) >= 2 and any(item.get("mail") for item in documents)
            and any(not item.get("mail") for item in documents)
            and all(d.get("pdf") and d.get("file") and not d.get("error") for d in documents))


def requested_deadline(chat, card, used):
    ours, = chat.tick(key(card, "Все сроки"), at=LATER)
    assert "22.01.2030" in ours["text"] and "25.01.2030" not in ours["text"] and not chat.files
    theirs, = chat.tick(key(ours, "Дальше"), at=LATER)
    assert "25.01.2030" in theirs["text"] and "ответчик" in theirs["text"] and not chat.files
    assert not chat.tick(key(theirs, "В календарь"), at=LATER)
    files = list(chat.files)
    until(lambda: done(EXE, STATE))
    assert not chat.tick(at=LATER)
    other, = files + chat.files
    deadline = event(other, True)
    assert deadline["DTSTART;VALUE=DATE"] == "20300125"
    assert deadline["DTEND;VALUE=DATE"] == "20300126"
    assert deadline["UID"] not in used
    print("Срок ответчика на 25 января получен отдельно по запросу.")


def no_repeat(chat, **options):
    messages = chat.tick(at=LATER, **options)
    if messages or chat.files:
        # Только категории и счётчики, без текста, идентификаторов и документов.
        terms = ("КАД на паузе", "ожидания КАД", "Сверьте", "на сверку", "Заседание",
                 "отменено", "Перенос", "перенесено", "заседания", "Определение",
                 "Первая сводка", "Проверьте", "акта", "календар", "дат", "срок")
        tags = [[s for s in terms if s.lower() in m["text"].lower()] for m in messages]
        snapshot = case()
        raise AssertionError(("Неожиданная выдача", tags, len(chat.files),
                              len(snapshot["kad"]["entries"]), len(snapshot["mail"]["entries"])))


def same_event():
    assert len(case()["kad"]["entries"]) == 41
    docs = case()["archive"]["entries"]
    assert any(doc.get("mail") for doc in docs)
    assert sum(not d.get("mail") for d in docs) == 1
    assert all(d["event"].rsplit(":", 1)[-1] == "a41" for d in docs)
    assert len({(d["file"]["path"], d["file"]["sha256"]) for d in docs}) == 1
    assert len(list(Path("/archive").rglob("*.pdf"))) == 1


def restore(chat, orders, ai):
    state, = chat.tick("Проверки", at=LATER)
    assert "Пауза с" in state["text"] and "1 из 1" in state["text"] and not chat.files
    check_mail(state["text"], "18:05:00", orders)
    no_repeat(chat, restore=PAUSE)
    until(ready)
    info = json.loads(subprocess.check_output([EXE, "service-info", "--db", DB]))
    assert info["пауза_кад"] is None and info["чат"]["позиция"] > 300
    assert not info["неизвестная_доставка"] and not info["чат"]["без_подтверждения"]
    no_repeat(chat)
    same_event()
    card, = chat.tick("/lf40 Д-011/2030", at=LATER)
    assert "30.01.2030 11:00" in card["text"] and not chat.files
    assert "По данным КАД" in card["text"] and "Почта ·" in card["text"]
    # В новой карточке добавился источник. Проверяем происхождение
    # первоначальной выдачи до запроса файла с обновлённым описанием.
    assert all(row["результат"] == "ИИ" for row in report(EXE, STATE)["задания"])
    assert not chat.tick(key(card, "В календарь · 30.01"), at=LATER)
    current, = chat.files
    fields = event(current, None)
    ticket, ours = json.loads(MOVED.read_text())
    assert all(fields.get(key) == value for key, value in ticket.items())
    assert "По данным КАД" in current and "Судебная почта" in current
    assert not ai.calls
    if orders:
        assert "22.01.2030" in card["text"] and "25.01.2030" not in card["text"]
        requested_deadline(chat, card, {fields["UID"], ours})
    print("После остановки проверен пропуск. Два источника, один PDF, выдача по запросу.")
    if orders:
        # После смены меню прежняя кнопка правки не даёт доступа к действию.
        assert not chat.tick(key(card, "Исправить"), at=LATER) and not chat.files
        card, = chat.tick("/lf40 Д-011/2030", at=LATER)
        prompt, = chat.tick(key(card, "Исправить"), at=LATER)
        assert "Ответить" in prompt["text"] and not chat.files
        when = "2030-01-15T15:10:00Z"
        notice, = chat.tick("30.01.2030 12:30", at=when, reply=prompt)
        assert "Правка времени юристом" in notice["text"] and "12:30" in notice["text"]
        files = list(chat.files)
        until(lambda: done(EXE, STATE))
        more, extra = collect(chat, when)
        assert not more
        updated, = files + extra
        newer = event(updated, True)
        assert newer["DTSTART"] == "20300130T093000Z"
        assert newer["UID"] == fields["UID"] and int(newer["SEQUENCE"]) > int(fields["SEQUENCE"])
        print("Время исправлено на 12:30 МСК перед копированием.")


def run(phase, mode):
    assert __debug__ and mode in ("move", "orders")
    orders = mode == "orders"

    def generate(task):
        if "pages" in task:
            return answer(task, "ok" if orders else "empty")
        return calendar(task)

    # Во всех четырёх изолированных контейнерах один адрес получателя.
    with telegram() as chat, model(port=16432) as ai:
        ai.produce = generate
        env = settings(EXE, Path("/tmp"), ai, timeout=8000, document=True)
        index = ("open", "receipt", "pause", "restore").index(phase)
        chat.last_id = chat.base = 100 * index
        with chat.run(EXE, STATE, env, source="/input/source.json", mail="/mail", policy="/input/rights"):
            if phase == "open":
                opening(chat)
            elif phase == "receipt":
                receipt(chat, orders)
            elif phase == "pause":
                pause(chat, orders)
            else:
                restore(chat, orders, ai)
        assert all(call[0] == "/p/legalflow/v1/chat/completions" for call in ai.calls)
        expected = (1, 2 + orders, 0, 2 * orders)
        assert len(ai.calls) == expected[index]
        assert sum("pages" in str(payload) for _, _, payload in ai.calls) == int(phase == "receipt")
        summary = report(EXE, STATE)
        if phase == "restore":
            assert sum(row["задача"] == "Заседание" and row["время"] == "2030-01-15T10:02:00Z"
                       for row in summary["задания"]) == 1
        for row in summary["задания"]:
            repeated = (phase == "restore" and row["задача"] == "Заседание"
                        and row["время"] == "2030-01-15T10:02:00Z")
            if repeated:
                assert row["результат"] == "Программа"
            else:
                assert row["результат"] == "ИИ"
        assert summary["обращений"] == sum(expected[:index + 1])


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("Нужен полный режим проверки.")
    run(*sys.argv[1:])

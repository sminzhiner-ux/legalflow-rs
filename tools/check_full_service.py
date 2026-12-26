"""Общий учебный прогон от чистой базы до единственного файла из личного чата."""
from contextlib import contextmanager
from datetime import datetime
import json
from pathlib import Path
import sqlite3
import sys
import tempfile
from zoneinfo import ZoneInfo

from check_ai_document import again_from_card
from check_imap import fixture
from check_service_archive import fresh
from demo_ai import calendar, model
from demo_ai_service import report, settings
from demo_mail import message
from demo_scenario import answer, done, event, start, until
from demo_telegram import key, telegram
from pdf_study.demo import demo


ROUTES = {
    "hermes": "/p/legalflow/v1/chat/completions",
    "ollama": "/api/chat",
    "chat": "/v1/chat/completions",
    "responses": "/v1/responses",
    "anthropic": "/v1/messages",
    "gemini": "/v1beta/models/legalflow:generateContent",
}


@contextmanager
def inbox(root):
    server, config = fixture(root)
    try:
        path = root / "private" / "imap.json"
        path.write_text(json.dumps(config))
        ordinary = server.messages[14].replace(b"Other", "Д-011/2030".encode())
        server.messages = {}
        yield server, ordinary, path
        assert not server.violations
        raw = (root / "db").read_bytes()
        assert all(secret not in raw for secret in (server.password.encode(), b"PRIVATE-MARKER", b"fictional-key"))
    finally:
        server.shutdown()
        server.server_close()


def time_in_moscow(fields):
    assert fields["DURATION"] == "PT30M" and fields["DTSTART"].endswith("Z")
    moment = datetime.strptime(fields["DTSTART"], "%Y%m%dT%H%M%S%z")
    return moment.astimezone(ZoneInfo("Europe/Moscow")).strftime("%d.%m.%Y %H:%M")


def day(fields, start, end):
    assert fields["DTSTART;VALUE=DATE"] == start and fields["DTEND;VALUE=DATE"] == end
    assert "DURATION" not in fields and "DTSTART" not in fields


def test(exe, root, chat, ai, mode):
    orders = mode == "orders"
    enabled = mode != "off"
    generated = enabled and mode != "down"
    env = {k: v for k, v in fresh(root).items()
           if not k.startswith("LEGALFLOW_") or k == "LEGALFLOW_CASE_DIRS"}
    connection = mode if mode in ROUTES else "hermes"
    if enabled:
        local = settings(exe, root, ai, timeout=8000, document=True,
                         no_cloud=connection == "ollama", connection=connection)
        for name in ("LEGALFLOW_AI_CONFIG", "LEGALFLOW_AI_POLICY"):
            env[name] = local[name]

    def produce(task):
        if "pages" not in task:
            return calendar(task)
        result = json.loads(answer(task, "ok"))
        if not orders:
            result["orders"] = []
        return json.dumps(result)

    ai.produce = produce
    if mode == "down":
        ai.mode = "error"
    data = demo(deadlines=orders)
    letter = message(data).replace("\n", "\r\n").encode()
    with inbox(root) as (server, ordinary, path):
        env["LEGALFLOW_IMAP_CONFIG"] = str(path)
        with chat.run(exe, root, env):
            first = start(chat)
            with sqlite3.connect(root / "db") as db:
                case = json.loads(db.execute("SELECT payload FROM cases").fetchone()[0])
                assert len(case["kad"]["entries"]) == 40
            files = list(chat.files)
            until(lambda: done(exe, root))
            assert not chat.tick()
            files.extend(chat.files)
            part, = files
            previous = event(part, generated)
            assert time_in_moscow(previous) == "28.01.2030 11:00"
            assert len(ai.calls) == int(enabled)
            # На входе только локального IMAP изолированный получатель
            # добавляет учебный результат проверки отправителя.
            proof = b"Authentication-Results: mx.demo; dkim=pass header.d=arbitr.ru\r\n"
            server.messages = {14: ordinary, 17: proof + letter}
            server.interrupt = True
            assert not chat.tick(at="2030-01-15T10:01:00Z") and not chat.files
            assert server.calls == [(14, True), (17, True), (17, False)]
            server.interrupt = False
            server.calls.clear()

        with chat.run(exe, root, env):
            received, files = [], []
            for _ in range(4):
                received.extend(chat.tick(at="2030-01-15T10:02:00Z"))
                files.extend(chat.files)
                until(lambda: done(exe, root))
            move, = received
            for when in ("28.01.2030 11:00", "30.01.2030 11:00"):
                assert when in move["text"], move["text"]
            assert len(files) == 1 + int(orders), len(files)
            files.sort(key=lambda part: "DTSTART;VALUE=DATE" in part)
            current = event(files[0], generated)
            assert time_in_moscow(current) == "30.01.2030 11:00"
            assert previous["UID"] == current["UID"]
            assert int(current["SEQUENCE"]) > int(previous["SEQUENCE"])
            # Первое чтение принимает сведения. При сохранении вложения
            # повторно сверяем заголовок, тело и связь с тем же уведомлением.
            assert server.calls == [(17, True), (17, False)] * 2, server.calls
            saved, = (root / "case").rglob("*.pdf")
            assert saved.read_bytes() == data
            if orders:
                assert "22.01.2030" in move["text"] and "25.01.2030" not in move["text"]
                deadline = event(files[1], generated)
                day(deadline, "20300122", "20300123")
                assert deadline["UID"] != current["UID"]
            assert len(ai.calls) == enabled * (3 + int(orders))
            assert sum("pages" in str(payload) for _, _, payload in ai.calls) == int(enabled)
            server.calls.clear()
            server.messages[18] = server.messages[17]
            assert not chat.tick(at="2030-01-15T10:03:00Z") and not chat.files
            assert server.calls == [(18, True), (18, False)] * 2, server.calls
            server.calls.clear()

        later = "2030-01-15T15:00:00Z"
        with chat.run(exe, root, env):
            assert not chat.tick(at="2030-01-15T10:04:00Z") and not chat.files
            assert not chat.tick(key(first, "В календарь"), at="2030-01-15T10:05:00Z")
            repeated, = chat.files
            replayed = event(repeated, generated)
            for field in ("UID", "SEQUENCE", "DTSTART", "SUMMARY", "DURATION", "LOCATION"):
                assert replayed.get(field) == current.get(field)
            assert len(ai.calls) == enabled * (3 + int(orders))
            # Один и тот же a41 с иным порядком — уже не простой повтор.
            conflict = mode == "conflict"
            again_from_card(root, "Определение Об отложении судебного заседания", order=4 if conflict else 3)
            if conflict:
                warning, = chat.tick(at=later)
                assert "сверк" in warning["text"] and "порядок противоречат истории" in warning["text"]
                assert not chat.files and not chat.tick(at=later) and not chat.files
                card, = chat.tick("/lf40 Д-011/2030", at=later)
                assert "Файл приостановлен" in card["text"] and "В календарь · 30.01" not in str(card)
                assert not chat.files and len(ai.calls) == 3
                print("При несовпадении порядка актов одно предупреждение без выдачи файла.")
                return
            for _ in range(2):
                assert not chat.tick(at=later) and not chat.files
            assert not server.calls
            assert list((root / "case").rglob("*.pdf")) == [saved]
            if orders:
                ours, = chat.tick(key(move, "Все сроки"), at=later)
                theirs, = chat.tick(key(ours, "Дальше"), at=later)
                assert "25.01.2030" in theirs["text"] and "22.01.2030" not in theirs["text"]
                assert not chat.tick(key(theirs, "В календарь"), at=later)
                files = list(chat.files)
                until(lambda: done(exe, root))
                assert not chat.tick(at=later)
                files.extend(chat.files)
                part, = files
                day(event(part, generated), "20300125", "20300126")
            assert all(path == ROUTES[connection] for path, _, _ in ai.calls)
            summary = report(exe, root)
            assert summary["обращений"] == len(ai.calls) == enabled * (3 + 2 * orders)
            assert all(row["результат"] == ("ИИ" if generated else "Программа")
                       for row in summary["задания"])
            with sqlite3.connect(root / "db") as db:
                case = json.loads(db.execute("SELECT payload FROM cases").fetchone()[0])
                for source in ("kad", "mail"):
                    assert sum(row["event"]["id"] == "a41" for row in case[source]["entries"]) == 1
            # После повтора меняется описание оснований. Дата, версия и число
            # обращений к модели должны сохраниться даже при ручной выдаче.
            card, = chat.tick("/lf40 Д-011/2030", at=later)
            assert "Заседание · 30.01.2030 11:00" in card["text"] and not chat.files
            assert "Заседание · 28.01.2030" not in card["text"]
            assert "По данным КАД" in card["text"] and "Почта ·" in card["text"]
            assert not chat.tick(key(card, "В календарь · 30.01"), at=later)
            last, = chat.files
            confirmed = event(last, None)
            for field in ("UID", "SEQUENCE", "DTSTART", "SUMMARY", "DURATION", "LOCATION"):
                assert confirmed.get(field) == current.get(field)
            assert "По данным КАД" in last and "Судебная почта" in last
            assert len(ai.calls) == summary["обращений"]
        print(mode, "Получены сводка и один перенос. Проверены UID, версия, время и отсутствие повторов.")


if __name__ == "__main__":
    errors = []
    for mode in (*ROUTES, "down", "off", "orders", "conflict"):
        try:
            with tempfile.TemporaryDirectory() as tmp, model() as ai, telegram() as chat:
                test(sys.argv[1], Path(tmp), chat, ai, mode)
        except Exception as error:
            error.add_note("Испытание с чистой базы " + mode)
            errors.append(error)
    if errors:
        raise ExceptionGroup("Нарушен путь от ящика до календаря", errors)

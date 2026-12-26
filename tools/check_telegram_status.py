"""Тринадцать учебных дел. Чат не должен сам возобновить КАД."""
from copy import deepcopy
from hashlib import sha256
import json
from pathlib import Path
import shutil
import sqlite3
import subprocess
import sys
import tempfile

from check_service_archive import fresh
from demo_telegram import LINK, key, rights, telegram
from pdf_study.demo import demo


def at(minute):
    return f"2030-01-15T09:{minute:02}:00Z"


def prepare(exe, root):
    env = fresh(root)
    path = root / "source"
    source = json.loads(path.read_text())
    cases = []
    grants = {}
    # В каталоге исходного примера несколько самостоятельных производств.
    for name in ["first", "a0", "a1", *(f"z{i}" for i in range(8)), "z" * 140 + "8", "z" * 140 + "9", "only"]:
        other = deepcopy(source)
        if name == "only":
            other["mode"] = "mail_only"
        card, = other["cards"]
        card["proceeding_id"] = name
        cases.append(card)
        path.write_text(json.dumps(other))
        data = subprocess.check_output([exe, "case", path, "--db", root / "db"])
        link = json.loads(data)["link"]
        assert link == LINK.replace("first", name)
        grants[link] = dict(since=100, subscribed=True)
    rights(root, grants)
    source["cards"] = cases
    cases[0]["kad"]["confirmation_required"] = True
    path.write_text(json.dumps(source))
    return env, grants, source


def readings(root):
    with sqlite3.connect(root / "db") as db:
        return {k: json.loads(v)["kad"].get("progress") for k, v in db.execute("SELECT key,payload FROM cases")}


def list_checks(chat, minute, expected, hidden=(), user=17):
    action = "Проверки"
    collected = []
    for number in range(1, 6):
        card, = chat.tick(action, at=at(minute), user=user)
        text = card["text"]
        assert len(text.encode("utf-16-le")) <= 8192 and not chat.files
        assert f"КАД · не проверено {expected}." in text, text
        assert not any(item in text for item in [*hidden, "folder", ".pdf", "guard@", "/tmp/"])
        assert f"Страница {number} из " in text
        collected.append(text)
        if "Дальше" not in str(card):
            return "\n".join(collected), card
        action = key(card, "Дальше")
    raise AssertionError("Не завершается список проверок")


def test(exe, root, chat):
    env, grants, source = prepare(exe, root)
    with chat.run(exe, root, env):
        notice, = chat.tick(at=at(0))
        assert "КАД на паузе" in notice["text"] and "11" in notice["text"]
        assert "Почта работает" not in notice["text"]
        assert not chat.tick("Проверки", user=18, at=at(1))
        assert not chat.files
    initial = readings(root)
    assert sum(bool(row and row.get("success") == at(0)) for row in initial.values()) == 2
    del source["cards"][0]["kad"]["confirmation_required"]
    (root / "source").write_text(json.dumps(source))
    with chat.run(exe, root, env):
        chat.reject = "Страница 1 из"
        assert not chat.tick("Проверки", at=at(2)) and chat.reject is None
        confirmed, = chat.tick(at=at(2))
        assert "КАД · не проверено 11 из 13" in confirmed["text"]
        text, last = list_checks(chat, 2, "11 из 13")
        assert "Пауза с 15.01.2030 12:00:00 МСК" in text
        assert text.count("КАД не проверен с 15.01.2030 09:00:00 МСК по 15.01.2030 12:02:00 МСК") == 11
        assert text.count("Только почта") == 1
        for link in grants:
            code = link.split("/")[-1]
            visible = code if len(code) <= 128 else sha256(code.encode()).hexdigest()[:12]
            assert text.count(visible) == 1
        assert text.count("Почта · последняя успешная проверка - 15.01.2030 12:02:00 МСК") == 14
        assert readings(root) == initial
        (root / "mail/inbox.json").rename(root / "saved")
        failure, = chat.tick(f"/lf40 {LINK} проверки", at=at(3))
        assert "Нет подтверждения последнего приёма почты" in failure["text"]
        assert "Почта не проверена с 15.01.2030 12:02:00 МСК по 15.01.2030 12:03:00 МСК" in failure["text"]
        assert "проверено 1 из 1" in failure["text"]
        assert "romashka11.z" not in failure["text"]
        mail = root / "mail"
        shutil.copytree("examples/mail", mail, dirs_exist_ok=True)
        linked = mail / "romashka11/a41/move.pdf"
        linked.parent.mkdir(parents=True)
        linked.write_bytes(demo())
        (mail / "2.pdf").write_bytes(linked.read_bytes())
        moved, = chat.tick(at=at(4))
        assert "30.01.2030 11:00" in moved["text"] and len(chat.files) == 1
        assert "20300130T080000Z" in chat.files[0]
        assert readings(root) == initial
        old = key(last, "Назад")
        denied = LINK.replace("first", "z7")
        del grants[denied]
        rights(root, grants)
        assert not chat.tick(old, at=at(5))
        assert not chat.tick(f"/lf40 {denied} проверки", at=at(5))
        scoped, = chat.tick(f"/lf40 {LINK}", at=at(5))
        assert "Осталось проверить дел - 10." in scoped["text"] and "romashka11.z7" not in scoped["text"]
        text, _ = list_checks(chat, 5, "10 из 12", ["romashka11.z7"])
        assert "Почта не проверена" not in text and "Нет подтверждения" not in text
        assert readings(root) == initial
        assert not chat.tick(at=at(6), restore=at(0))
        after = readings(root)
        assert sum(bool(row and row.get("success") == at(6)) for row in after.values()) == 11
        text, _ = list_checks(chat, 7, "0 из 12", ["romashka11.z7"])
        assert "Пауза с" not in text and "КАД не проверен" not in text
        assert readings(root) == after
        card, = chat.tick(f"/lf40 {LINK}", at=at(8))
        view, = chat.tick(key(card, "Проверки"), at=at(8))
        assert "не проверено 0 из 1" in view["text"]
        assert "Папка дела не назначена" not in view["text"]
        assert not chat.tick(at=at(9)) and not chat.files
        original, = (root / "case").rglob("*.pdf")
        original.rename(root / "unreachable")
        linked.rename(root / "removed-link")
        (mail / "2.pdf").rename(root / "removed-attachment")
        gap, = chat.tick(f"/lf40 {LINK} проверки", at=at(10))
        assert "Проверьте получение и чтение оригиналов" in gap["text"]
        assert original.name not in gap["text"] and str(root) not in gap["text"]
        assert not chat.files


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as tmp, telegram() as chat:
        test(sys.argv[1], Path(tmp), chat)

"""Служба, получение определения и личный чат на вымышленных данных."""
import json
from pathlib import Path
import shutil
import sqlite3
import subprocess
import sys
import tempfile

from demo_telegram import LINK, key, rights, telegram
from pdf_study.demo import demo


def prepare(exe, root, ambiguous=False):
    source = json.loads(Path("examples/case.json").read_text())
    source["cards"][0]["deadlines"] = []
    if ambiguous:
        source["cards"][0]["parties"].append(dict(id="another", role="истец", name="Второй истец"))
    (root / "source").write_text(json.dumps(source))
    rights(root)
    mail, archive = root / "mail", root / "case"
    archive.mkdir()
    shutil.copytree("examples/mail", mail)
    if ambiguous:
        for path in [mail / "1.txt", mail / "2.txt"]:
            path.write_text(path.read_text().replace("Производство:", "Участник: истец | Второй истец\nПроизводство:"))
    pdf = demo(deadlines=True)
    (mail / "2.pdf").write_bytes(pdf)
    linked = mail / "romashka11/a41/move.pdf"
    linked.parent.mkdir(parents=True)
    linked.write_bytes(pdf)
    cmd = [exe, "case", root / "source", "--db", root / "db", "--case-dir", archive]
    opening = json.loads(subprocess.check_output(cmd))
    assert opening["link"] == LINK and not opening["orders"]


def check(exe, root):
    prepare(exe, root)
    with telegram() as chat:
        with chat.run(exe, root):
            move, = chat.tick()
            assert "22.01.2030" in move["text"] and "25.01.2030" not in move["text"]
            assert len(chat.files) == 2
            assert "20300130T080000Z" in chat.files[0] and "20300122" in chat.files[1]
            assert 'filename="deadline.ics"' in chat.files[1]
            hide = key(move, "Скрыть из плана")
            assert not chat.tick(hide, user=18) and not chat.files
            hidden, = chat.tick(hide)
            assert "Скрыто" in hidden["text"] and not chat.files
            assert LINK in hidden["text"] and "Ромашка" in hidden["text"]
            assert not chat.tick(hide) and not chat.files

        with chat.run(exe, root):
            card, = chat.tick("/lf40 Д-011/2030")
            assert "22.01.2030" not in card["text"] and "30.01.2030" in card["text"]
            assert not chat.files
            ours, = chat.tick(key(card, "Все сроки"))
            assert "Скрыто" in ours["text"] and "Предложить истцу" in ours["text"]
            assert LINK in ours["text"] and "Учебный суд Москвы" in ours["text"]
            assert "стр. 2" in ours["text"] and "25.01.2030" not in ours["text"]
            other, = chat.tick(key(ours, "Дальше"))
            assert "ответчик" in other["text"] and "25.01.2030" in other["text"]
            assert "Скрыть" not in str(other)
            save = key(other, "В календарь")
            assert not chat.tick(save)
            [manual] = chat.files
            assert "DTSTART;VALUE=DATE:20300125" in manual and "DTEND;VALUE=DATE:20300126" in manual
            assert "отзыв" in manual and "20300122" not in manual
            assert not chat.tick(save) and not chat.files
            for query in ["Покажи сроки ответчика", "/lf40 Д-011/2030 Покажи сроки ответчика"]:
                page, = chat.tick(query)
                assert "25.01.2030" in page["text"] and "22.01.2030" not in page["text"]
            old = key(page, "В календарь")
            first, = chat.tick(key(page, "Все сроки"))
            restored, = chat.tick(key(first, "Вернуть"))
            assert "Возвращено" in restored["text"] and not chat.files
            card, = chat.tick("/lf40 Д-011/2030")
            assert "22.01.2030" in card["text"] and "30.01.2030" in card["text"]
            assert "25.01.2030" not in card["text"] and not chat.files
            rights(root, {})
            assert not chat.tick(old) and not chat.files
            rights(root, {LINK: dict(since=101, subscribed=True)})
            assert not chat.tick(old) and not chat.files
            assert not chat.tick() and not chat.files


def delayed(exe, root):
    prepare(exe, root)
    with telegram() as chat, chat.run(exe, root):
        chat.reject = "20300122"
        move, = chat.tick()
        assert len(chat.files) == 1 and "20300130" in chat.files[0]
        save = key(move, "В календарь · 22.01")
        assert not chat.tick(save, at="2030-01-15T09:59:59Z") and not chat.files
        assert not chat.tick(at="2030-01-15T10:01:00Z")
        assert len(chat.files) == 1 and "20300122" in chat.files[0]
        assert not chat.tick(save, at="2030-01-15T10:02:00Z") and not chat.files
        prior, = chat.tick("Покажи сроки ответчика", at="2030-01-25T20:59:59Z")
        refusal, = chat.tick(key(prior, "В календарь"), at="2030-01-25T21:00:00Z")
        assert "Подтверждённой даты" in refusal["text"] and not chat.files


def uncertain(exe, root):
    prepare(exe, root, ambiguous=True)
    with telegram() as chat, chat.run(exe, root):
        move, = chat.tick()
        assert "Скрыть" not in str(move)
        assert not any("20300122" in data for data in chat.files)
        page, = chat.tick(key(move, "Все сроки"))
        assert "Сверьте адресата" in page["text"] and "\nНаш клиент\n" not in page["text"]
        assert "Скрыть" not in str(page) and "В календарь" not in str(page)


def interrupted(exe, root, initial=False):
    prepare(exe, root)
    with telegram() as chat, chat.run(exe, root):
        chat.reject = "20300122"
        move, = chat.tick()
        save = key(move, "В календарь · 22.01")
        sql = sqlite3.connect(root / "db")
        with sql:
            old, new = ("null", "object") if initial else ("object", "null")
            sql.executescript(f"""
                CREATE TRIGGER interrupted BEFORE UPDATE ON telegram
                WHEN json_type(OLD.state,'$.pending')='{old}' AND json_type(NEW.state,'$.pending')='{new}'
                BEGIN SELECT RAISE(ABORT,'stop'); END;""")
        assert not chat.tick(save) and not chat.files
        with sql:
            state, = sql.execute("SELECT state FROM telegram").fetchone()
            assert (json.loads(state)["pending"] is None) == initial
            sql.execute("DROP TRIGGER interrupted")
        sql.close()
        assert not chat.tick() and len(chat.files) == 1 and "20300122" in chat.files[0]
        assert not chat.tick() and not chat.files


def refusal(exe, root):
    prepare(exe, root)
    with telegram() as chat, chat.run(exe, root):
        chat.tick()
        page, = chat.tick("Покажи сроки ответчика")
        save = key(page, "В календарь")
        chat.reject = "20300125"
        assert not chat.tick(save) and not chat.files and chat.reject is None
        mail = root / "mail"
        items = json.loads((mail / "inbox.json").read_text())
        items.append(dict(items[1], uid=4, received_at="2030-01-15T10:01:00Z"))
        (mail / "inbox.json").write_text(json.dumps(items))
        shutil.copyfile(mail / "2.headers", mail / "4.headers")
        cancel = (mail / "2.txt").read_text().replace("a41", "a42").replace("об отложении", "об отмене")
        (mail / "4.txt").write_text(cancel.replace("3 | 30.01.2030 11:00 | Europe/Moscow | зал 7", "4 | отменено"))
        chat.reject = "20300125"
        messages = chat.tick(at="2030-01-15T10:02:00Z")
        assert any("отменено" in m["text"].lower() for m in messages)
        assert not chat.files and chat.reject is None
        assert not chat.tick(at="2030-01-15T10:03:00Z")
        assert len(chat.files) == 1 and "20300125" in chat.files[0]


def separate(exe, root):
    prepare(exe, root)
    with telegram() as chat, chat.run(exe, root):
        chat.tick()
        mail = root / "mail"
        items = json.loads((mail / "inbox.json").read_text())
        items.append(dict(items[1], uid=4, received_at="2030-01-15T10:01:00Z"))
        (mail / "inbox.json").write_text(json.dumps(items))
        shutil.copyfile(mail / "2.headers", mail / "4.headers")
        letter = (mail / "2.txt").read_text().replace("a41", "a42").replace("session | 3", "session | 4")
        (mail / "4.txt").write_text(letter)
        (mail / "4.pdf").write_bytes(demo(clauses=["Предложить истцу представить расчёт",
                                                   "не позднее 22 января 2030 года.",
                                                   "Выдать копию определения."]))
        at = "2030-01-15T10:02:00Z"
        news, = [msg for msg in chat.tick(at=at) if "22.01.2030" in msg["text"]]
        assert str(news).count("Скрыть из плана") == 1
        chat.tick(key(news, "Скрыть из плана"), at=at)
        one, = chat.tick("Покажи сроки истца", at=at)
        two, = chat.tick(key(one, "Дальше"), at=at)
        original, later = sorted([one["text"], two["text"]], key=lambda t: "Акт a42" in t)
        assert "Акт a41" in original and "Скрыто" not in original
        assert "Акт a42" in later and "Скрыто" in later


if __name__ == "__main__":
    for scenario in (check, delayed, uncertain, separate, interrupted, refusal):
        with tempfile.TemporaryDirectory() as temp:
            scenario(sys.argv[1], Path(temp))
    with tempfile.TemporaryDirectory() as temp:
        interrupted(sys.argv[1], Path(temp), initial=True)

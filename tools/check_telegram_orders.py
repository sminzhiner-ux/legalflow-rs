"""Служба, получение определения и личный чат на вымышленных данных."""
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

from demo_telegram import LINK, key, rights, telegram
from pdf_study.demo import demo


def prepare(exe, root):
    source = json.loads(Path("examples/case.json").read_text())
    source["cards"][0]["deadlines"] = []
    (root / "source").write_text(json.dumps(source))
    rights(root)
    mail, archive = root / "mail", root / "case"
    archive.mkdir()
    shutil.copytree("examples/mail", mail)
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
            assert not chat.tick(hide) and not chat.files

        with chat.run(exe, root):
            card, = chat.tick("/lf40 Д-011/2030")
            assert "22.01.2030" not in card["text"] and "30.01.2030" in card["text"]
            assert not chat.files
            ours, = chat.tick(key(card, "Все сроки"))
            assert "Скрыто" in ours["text"] and "Предложить истцу" in ours["text"]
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


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as temp:
        check(sys.argv[1], Path(temp))

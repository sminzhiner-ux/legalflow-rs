"""От пустой базы и команды владельца до сохранённого определения и календаря."""
import json
import os
from pathlib import Path
import shutil
import sqlite3
import sys
import tempfile

from demo_telegram import LINK, key, rights, telegram
from pdf_study.demo import demo


def fresh(root):
    source = json.loads(Path("examples/case.json").read_text())
    source["cards"][0]["deadlines"] = []
    (root / "source").write_text(json.dumps(source))
    rights(root)
    mailbox, archive = root / "mail", root / "case"
    archive.mkdir()
    mailbox.mkdir()
    (mailbox / "inbox.json").write_text("[]")
    private = root / "private"
    private.mkdir()
    bindings = private / "folders.json"
    bindings.write_text(json.dumps([dict(link=LINK, directory=str(archive))]))
    return dict(os.environ, LEGALFLOW_CASE_DIRS=str(bindings))


def start(chat):
    party, = chat.tick("/lf40 Д-011/2030")
    choice, = chat.tick(key(party, "Ромашка"))
    summary, = chat.tick(key(choice, "Взять на контроль"))
    assert "Первая сводка" in summary["text"] and "28.01.2030" in summary["text"]
    return summary


def bound(root):
    with sqlite3.connect(root / "db") as db:
        return db.execute("SELECT json_extract(payload,'$.archive.directory') FROM cases").fetchone()[0]


def test(exe, root, chat, mode):
    env = fresh(root)
    config = Path(env["LEGALFLOW_CASE_DIRS"])
    mail, archive = root / "mail", root / "case"
    valid = mode in ("valid", "offline")
    if mode == "offline":
        env.update(LEGALFLOW_AI_CONFIG=str(config.parent / "offline.json"),
                   LEGALFLOW_AI_POLICY=str(config.parent / "offline-policy.json"))
    if not valid:
        row, = json.loads(config.read_text())
        if mode == "other":
            row["link"] = LINK.replace("first", "appeal")
        if mode == "mail":
            row["directory"] = str(mail)
        if mode == "secret":
            row["directory"] = str(config.parent)
        if mode == "missing":
            row["directory"] = str(root / "unknown")
        if mode == "db":
            row["directory"] = str(root)
        if mode == "redirect":
            (root / "redirect").symlink_to(archive, target_is_directory=True)
            row["directory"] = str(root / "redirect")
        cases = [row]
        if mode == "duplicate":
            cases.append(dict(row))
        if mode == "nested":
            inside = archive / "nested"
            inside.mkdir()
            cases.append(dict(link=LINK.replace("first", "appeal"), directory=str(inside)))
        config.write_text(json.dumps(cases))
    with chat.run(exe, root, env):
        first = start(chat)
        assert len(chat.files) == 1 and "20300128T080000Z" in chat.files[0]
        assert not chat.tick() and not chat.files
        if not valid:
            assert bound(root) is None and not (root / "unknown").exists()
            assert not list(archive.rglob("*.pdf"))
            return
        assert Path(bound(root)) == archive.resolve()
        other = root / "another"
        other.mkdir()
        config.write_text(json.dumps([dict(link=LINK, directory=str(other))]))
        assert not chat.tick() and not chat.files and Path(bound(root)) == archive.resolve()
        config.write_text(json.dumps([dict(link=LINK, directory=str(archive))]))
        shutil.copytree("examples/mail", mail, dirs_exist_ok=True)
        pdf = demo(deadlines=True)
        (mail / "2.pdf").write_bytes(pdf)
        linked = mail / "romashka11/a41/move.pdf"
        linked.parent.mkdir(parents=True)
        linked.write_bytes(pdf)
        move, = chat.tick(at="2030-01-15T10:01:00Z")
        assert "30.01.2030" in move["text"] and "22.01.2030" in move["text"]
        assert len(chat.files) == 2 and "20300130T080000Z" in chat.files[0]
        assert "20300122" in chat.files[1] and not list(other.rglob("*.pdf"))
        saved, = archive.rglob("*.pdf")
        assert saved.read_bytes() == pdf
    with chat.run(exe, root, env):
        assert not chat.tick(at="2030-01-15T10:02:00Z") and not chat.files
        assert not chat.tick(key(first, "В календарь"), at="2030-01-15T10:02:00Z")
        assert len(chat.files) == 1 and "20300130T080000Z" in chat.files[0]
        assert list(archive.rglob("*.pdf")) == [saved]


if __name__ == "__main__":
    for mode in ("valid", "offline", "other", "mail", "secret", "missing", "db", "redirect", "duplicate", "nested"):
        with tempfile.TemporaryDirectory() as tmp, telegram() as chat:
            test(sys.argv[1], Path(tmp), chat, mode)

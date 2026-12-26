"""От пустой базы и команды владельца до сохранённого определения и календаря."""
import hashlib
import json
import os
from pathlib import Path
import shutil
import sqlite3
import subprocess
import sys
import time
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


def case_row(root):
    with sqlite3.connect(root / "db") as db:
        return json.loads(db.execute("SELECT payload FROM cases").fetchone()[0])


def old_case(root):
    return case_row(root)["archive"]["entries"][0]


def wait_for(ready):
    for _ in range(250):
        if ready():
            return
        time.sleep(0.02)
    raise AssertionError("Не выполнено фоновое задание по оригиналу")


def recovery(exe, root, chat, mode):
    env = fresh(root)
    with chat.run(exe, root, env):
        party, = chat.tick("/lf40 Д-011/2030")
        choice, = chat.tick(key(party, "Ромашка"))
        chat.reject = "Первая сводка"
        assert not chat.tick(key(choice, "Взять на контроль")) and not chat.files
        assert chat.reject is None
    # Прерывание после получения карточки с описью, до доставки сводки.
    row = case_row(root)
    assert len(row["kad"]["entries"]) == 40 and row["archive"]["directory"]
    doc = dict(event="a38", original_name="old.pdf", folder="01 Первая инстанция",
               title="2029-12-19 Определение", published="2029-12-20",
               source="https://kad.arbitr.ru/PdfDocument/romashka11/a38/old.pdf")
    data = demo(hearing=False)
    if mode != "new":
        # Файл опубликован. Зафиксировать результат чтения ещё не успели.
        folder = root / "case" / "03 Суд" / doc["folder"]
        folder.mkdir(parents=True)
        path = folder / doc["original_name"]
        path.write_bytes(data)
        doc.update(file=dict(path=str(path.relative_to(root / "case")), size=len(data),
                             sha256=hashlib.sha256(data).hexdigest()),
                   error=None, received_at="2030-01-15T10:00:00Z")
    row["archive"]["entries"] = [doc]
    with sqlite3.connect(root / "db") as db:
        db.execute("UPDATE cases SET payload=?", (json.dumps(row),))
    source = root / "pages" / "romashka11" / "a38" / "old.pdf"
    source.parent.mkdir(parents=True)
    source.write_bytes(data)
    (root / "exchange").mkdir()
    paths = dict(env, LEGALFLOW_KAD_PAGES=str(root / "pages"),
                 LEGALFLOW_KAD_SOCKET=str(root / "exchange" / "render.sock"))
    # Смена путей при перезапуске не должна превратить архив в ящик.
    run = subprocess.run([str(Path(exe).resolve()), "service", "source", "--db", "db",
                          "--mail-dir", "case", "--clock-stdin", "--telegram-mock",
                          "rights", str(chat.server_port)], cwd=root, text=True,
                         env=paths, input="2030-01-15T10:01:00Z\nstop\n", capture_output=True, timeout=12)
    assert run.returncode and not run.stdout
    assert len(list((root / "case").rglob("*.pdf"))) == int(mode != "new")
    assert Path(bound(root)) == root / "case"
    # Удерживаем старый акт после публикации. До освобождения обязаны пройти
    # первая отправка и ещё одна проверка почты.
    helper = root / "slow"
    helper.write_text("""#!/usr/bin/python3
import os
from pathlib import Path
import sys
import time
root = Path(__file__).parent
if (root / "busy").exists():
    os.execv("/usr/bin/pdftotext", ["pdftotext", *sys.argv[1:]])
(root / "busy").touch()
for _ in range(600):
    if (root / "release").exists():
        break
    time.sleep(0.02)
else:
    (root / "timed-out").touch()
os.execv("/usr/bin/pdftotext", ["pdftotext", *sys.argv[1:]])
""")
    helper.chmod(0o700)
    manifest = root / "mail" / "inbox.json"
    if mode == "offline":
        manifest.rename(root / "receipt")
    with chat.run(exe, root, dict(paths, LEGALFLOW_PDFTOTEXT=str(helper))):
        try:
            first, = chat.tick(at="2030-01-15T10:01:00Z")
            assert "Первая сводка" in first["text"]
            assert len(chat.files) == 1 and "20300128T080000Z" in chat.files[0]
            wait_for((root / "busy").exists)
            if mode == "new":
                assert not chat.tick(at="2030-01-15T10:02:00Z") and not chat.files
            else:
                mail = root / "mail"
                shutil.copytree("examples/mail", mail, dirs_exist_ok=True)
                linked = mail / "romashka11/a41/move.pdf"
                linked.parent.mkdir(parents=True)
                linked.write_bytes(demo(deadlines=True))
                (mail / "2.pdf").write_bytes(linked.read_bytes())
                moved, = chat.tick(at="2030-01-15T10:02:00Z")
                assert "30.01.2030" in moved["text"] and "22.01.2030" in moved["text"]
                assert len(chat.files) == 2 and "20300130T080000Z" in chat.files[0]
            assert case_row(root)["mail"]["progress"]["success"] == "2030-01-15T10:02:00Z"
            assert not (root / "timed-out").exists() and not old_case(root).get("pdf")
            if mode == "changed":
                # Подмена между получением байтов и записью результата разбора.
                path.write_bytes(b"changed during reading")
                source.rename(root / "blocked")
        finally:
            (root / "release").touch()
        if mode == "changed":
            wait_for(lambda: old_case(root)["error"])
            assert not old_case(root).get("pdf") and path.read_bytes() == b"changed during reading"
        else:
            wait_for(lambda: old_case(root).get("pdf"))
        if mode != "new":
            after = "2030-01-15T10:03:00Z"
            assert not chat.tick(at=after) and not chat.files
            assert not chat.tick(key(first, "В календарь"), at=after)
            assert len(chat.files) == 1 and "20300130T080000Z" in chat.files[0]
            assert not chat.tick(key(moved, "В календарь · 22.01"), at=after)
            assert len(chat.files) == 1 and "20300122" in chat.files[0]
    if mode != "new":
        assert len(list((root / "case").rglob("*.pdf"))) == 2
        return
    saved, = (root / "case").rglob("*.pdf")
    assert saved.read_bytes() == data
    renamed = saved.with_name("Прочитано.pdf")
    saved.rename(renamed)
    source.rename(root / "offline.pdf")
    # Перезапуск даже без браузера. Сначала находим пользовательское имя.
    with chat.run(exe, root, env):
        assert not chat.tick(at="2030-01-15T10:03:00Z")
        wait_for(lambda: old_case(root)["file"]["path"].endswith(renamed.name))
    assert old_case(root)["error"] is None
    renamed.rename(root / "missing.pdf")
    source.write_bytes(demo())
    with chat.run(exe, root, paths):
        assert not chat.tick(at="2030-01-15T10:04:00Z")
        wait_for(lambda: "другой файл" in (old_case(root)["error"] or ""))
    assert not list((root / "case").rglob("*.pdf"))
    source.write_bytes(data)
    with chat.run(exe, root, paths):
        assert not chat.tick(at="2030-01-15T10:05:00Z")
        wait_for(lambda: old_case(root)["error"] is None)
    restored, = (root / "case").rglob("*.pdf")
    assert restored.read_bytes() == data
    row = case_row(root)
    first = row["archive"]["entries"][0]
    first.pop("pdf")
    first["error"] = "Запись оригинала не подтверждена. Требуется сверка файла."
    with sqlite3.connect(root / "db") as db:
        db.execute("UPDATE cases SET payload=?", (json.dumps(row),))
        db.execute("INSERT INTO kad_pauses(started,text,pending) VALUES(?, ?, 0)",
                   ("2030-01-15T10:05:20Z", "Учебная пауза"))
    with chat.run(exe, root, paths):
        assert not chat.tick(at="2030-01-15T10:06:00Z")
        wait_for(lambda: old_case(root).get("pdf") and old_case(root)["error"] is None)
    assert list((root / "case").rglob("*.pdf")) == [restored]


if __name__ == "__main__":
    for mode in ("new", "published", "offline", "changed"):
        with tempfile.TemporaryDirectory() as tmp, telegram() as chat:
            recovery(sys.argv[1], Path(tmp), chat, mode)
    for mode in ("valid", "offline", "other", "mail", "secret", "missing", "db", "redirect", "duplicate", "nested"):
        with tempfile.TemporaryDirectory() as tmp, telegram() as chat:
            test(sys.argv[1], Path(tmp), chat, mode)

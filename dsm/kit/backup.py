"""Холодная копия изолированной учебной установки и проверка без отправки."""
from contextlib import closing, nullcontext
from datetime import datetime, timezone
import fcntl
from hashlib import file_digest, sha256
import json
import os
from pathlib import Path
import re
import shutil
import sqlite3
from stat import S_ISDIR, S_ISREG
import subprocess
import sys
import tempfile

DB = Path("/state/db")
ARCHIVE = Path("/archive")
SETTINGS = Path("/settings")
COPIES = Path("/copies")
INPUTS = ("source.json", "folders.json")
CLOSED = (*INPUTS, "rights")
VERSION = 24


def require(test):
    if not test:
        raise ValueError


def regular(path):
    status = path.lstat()
    require(S_ISREG(status.st_mode) and status.st_nlink == 1)
    return status.st_size


def open_file(path):
    regular(path)
    return open(path, "rb", opener=lambda name, flags: os.open(name, flags | os.O_NOFOLLOW))


def reading(path, held):
    if held is None:
        return open_file(path)
    # Закрытие другого дескриптора той же базы в этом процессе снимает
    # блокировку SQLite в Linux. Одно открытие до конца транзакции.
    require(path == DB and os.path.samestat(path.lstat(), os.fstat(held.fileno())))
    held.seek(0)
    return nullcontext(held)


def digest(path, held=None):
    size = regular(path)
    with reading(path, held) as stream:
        return dict(size=size, sha256=file_digest(stream, "sha256").hexdigest())


def directory(path):
    info = path.lstat()
    require(S_ISDIR(info.st_mode))
    return info.st_dev


def visit(root, relative=Path(".")):
    base = root / relative
    require(directory(root) == directory(base))
    for path in sorted(base.iterdir()):
        name = relative / path.name
        if S_ISDIR(path.lstat().st_mode):
            yield name, None
            yield from visit(root, name)
        else:
            yield name, digest(path)


def inventory(db, settings, archive, held=None, *, inputs=CLOSED):
    items = {"state/db": digest(db, held)}
    for name in inputs:
        items["settings/" + name] = digest(settings / name)
    for path, info in visit(archive):
        items["archive/" + str(path)] = info
    return items


def restrict(db):
    db.execute("PRAGMA query_only=ON")
    db.setconfig(sqlite3.SQLITE_DBCONFIG_DEFENSIVE, True)
    db.setconfig(sqlite3.SQLITE_DBCONFIG_ENABLE_TRIGGER, False)
    db.setconfig(sqlite3.SQLITE_DBCONFIG_ENABLE_VIEW, False)
    # В проверках целостности используются CHECK с json_valid. Некоторые
    # сборки SQLite ещё не отмечают эту встроенную функцию как INNOCUOUS.
    flags, = [row[5] for row in db.execute("PRAGMA function_list")
              if row[0] == "json_valid" and row[1] == 1 and row[4] == 1]
    if flags & 0x200000:
        db.execute("PRAGMA trusted_schema=OFF")
    require(not db.execute("SELECT 1 FROM sqlite_schema WHERE type IN ('trigger','view') "
                           "OR upper(sql) LIKE 'CREATE VIRTUAL TABLE%' LIMIT 1").fetchone())


def inspect(db, items, archive=ARCHIVE, *, waiting=False):
    require(db.execute("PRAGMA application_id").fetchone() == (0x4C464853,))
    require(db.execute("PRAGMA user_version").fetchone() == (VERSION,))
    require(db.execute("PRAGMA integrity_check").fetchall() == [("ok",)])
    require(db.execute("PRAGMA foreign_key_check").fetchone() is None)
    # Наличие карточки и прав, привязку к папке, размер и отпечаток каждого
    # оригинала проверяет приложение в переданной папке, без обращения к источникам.
    path = db.execute("PRAGMA database_list").fetchone()[2]
    count = json.loads(subprocess.check_output(["/legalflow", "trial-originals", "--db", path,
                                                "--case-dir", archive], stderr=subprocess.DEVNULL))
    if count is None and waiting:
        return False
    included = {name for name, info in items.items() if info is not None and name.startswith("archive/")}
    require(type(count) is int and count == len(included))
    return True


def sync(path):
    fd = os.open(path, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
    try:
        os.fsync(fd)
    finally:
        os.close(fd)


def transfer(items, source, target, held=None):
    for name, info in items.items():
        group, relative = name.split("/", 1)
        output = target[group] / relative
        if info is None:
            output.mkdir()
        else:
            source_file = reading(source[group] / relative, held if name == "state/db" else None)
            with source_file as stream, output.open("xb") as out:
                shutil.copyfileobj(stream, out)
                out.flush()
                os.fsync(out.fileno())
            require(digest(output) == info)
    for path in target.values():
        for directory_name, _, _ in os.walk(path, topdown=False):
            sync(directory_name)


def source_tree():
    return dict(state=DB.parent, settings=SETTINGS, archive=ARCHIVE)


def snapshot():
    directory(COPIES)
    with open_file(DB.with_name("db.service-lock")) as lock:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        # Служба остановлена. Отклоняем незавершённую запись и режим WAL.
        for suffix in ("-journal", "-wal", "-shm"):
            require(not os.path.lexists(str(DB) + suffix))
        with open_file(DB) as held, closing(sqlite3.connect("file:/state/db?mode=ro", uri=True)) as db:
            restrict(db)
            db.execute("BEGIN")
            require(db.execute("PRAGMA journal_mode").fetchone() == ("delete",))
            require(db.execute("SELECT 1 FROM sqlite_schema LIMIT 1").fetchone())
            items = inventory(DB, SETTINGS, ARCHIVE, held)
            inspect(db, items)
            staging = Path(tempfile.mkdtemp(prefix=".pending-", dir=COPIES))
            target = {key: staging / key for key in source_tree()}
            for folder in target.values():
                folder.mkdir()
            transfer(items, source_tree(), target, held)
            require(inventory(DB, SETTINGS, ARCHIVE, held) == items)
    with closing(sqlite3.connect(staging / "state/db")) as db:
        restrict(db)
        inspect(db, items, staging / "archive")
    print(publish(staging, items, datetime.now(timezone.utc), "closed"))


def publish(staging, items, now, kind):
    manifest = staging / "index.json"
    with manifest.open("x") as out:
        json.dump(dict(created=now.isoformat(), schema=VERSION, kind=kind,
                       external=False, files=items), out, ensure_ascii=False, sort_keys=True)
        out.flush()
        os.fsync(out.fileno())
    require(regular(manifest) <= 1024 * 1024)
    stamp = digest(manifest)["sha256"]
    sync(staging)
    require(not os.path.lexists(COPIES / stamp))
    staging.rename(COPIES / stamp)
    sync(COPIES)
    return stamp


def verified(stamp):
    require(re.fullmatch("[0-9a-f]{64}", stamp))
    source = COPIES / stamp
    directory(source)
    tree = {key: source / key for key in source_tree()}
    require(set(p.name for p in source.iterdir()) == {*tree, "index.json"})
    for path in tree.values():
        directory(path)
    require(set(p.name for p in tree["state"].iterdir()) == {"db"})
    with open_file(source / "index.json") as stream:
        raw = stream.read(1024 * 1024 + 1)
        require(len(raw) <= 1024 * 1024)
    require(sha256(raw).hexdigest() == stamp)
    meta = json.loads(raw)
    require(meta["schema"] == VERSION and meta["kind"] in ("closed", "daily"))
    inputs = CLOSED if meta["kind"] == "closed" else INPUTS
    require(set(p.name for p in tree["settings"].iterdir()) == set(inputs))
    items = inventory(tree["state"] / "db", tree["settings"], tree["archive"], inputs=inputs)
    require(items == meta["files"])
    return tree, meta, items


def restore(stamp):
    tree, meta, items = verified(stamp)
    for path in source_tree().values():
        directory(path)
        require(not any(path.iterdir()))
    transfer(items, tree, source_tree())
    inputs = CLOSED if meta["kind"] == "closed" else INPUTS
    require(inventory(DB, SETTINGS, ARCHIVE, inputs=inputs) == items)
    with closing(sqlite3.connect("file:/state/db?mode=ro", uri=True)) as db:
        restrict(db)
        inspect(db, items)
    print("Копия от", meta["created"], "восстановлена и проверена", datetime.now(timezone.utc).isoformat())
    print("Внешняя копия не подтверждена. Сверьте отдельно доступы, ящик и внешние папки.")


if __name__ == "__main__":
    os.umask(0o077)
    try:
        if sys.argv[1:] == ["snapshot"]:
            snapshot()
        elif len(sys.argv) == 3 and sys.argv[1] == "restore":
            restore(sys.argv[2])
        else:
            raise ValueError
    except (OSError, sqlite3.Error, TypeError, KeyError, ValueError, subprocess.SubprocessError):
        sys.exit("Копия не подтверждена. Проверьте остановку службы, опись, базу, папки и оригиналы.")

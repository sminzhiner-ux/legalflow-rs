"""Ежедневная копия одной изолированной установки без сети и права записи в базу."""
from contextlib import closing
from datetime import datetime, timedelta, timezone
import fcntl
import json
import os
from pathlib import Path
import re
import sqlite3
import subprocess
import sys
import tempfile
import time

# Каталог этой же поставки, подключён только для чтения.
sys.path.insert(0, "/control")
from backup import (ARCHIVE, COPIES, DB, INPUTS, SETTINGS, digest, directory, inspect, inventory,
                    open_file, publish, regular, require, restrict, source_tree, sync, transfer,
                    verified, visit)

MSK = timezone(timedelta(hours=3))
STATUS = Path("/notice/last.json")


def copy_sqlite(path):
    regular(DB)
    start = time.monotonic()

    def progress(*_):
        if time.monotonic() - start > 12:
            raise TimeoutError

    # SQLite управляет блокировкой снимка. Запрет на запись и короткое
    # ожидание нужны и при открытии на фоне текущей транзакции службы.
    with closing(sqlite3.connect("file:/state/db?mode=ro", uri=True, timeout=2)) as source:
        restrict(source)
        require(source.execute("PRAGMA journal_mode").fetchone() == ("delete",))
        with closing(sqlite3.connect(path)) as target:
            source.backup(target, pages=256, progress=progress, sleep=0.1)


def stage(work, now):
    target = {name: work / name for name in source_tree()}
    for path in target.values():
        path.mkdir()
    db = target["state"] / "db"
    copy_sqlite(db)
    with closing(sqlite3.connect(db)) as saved:
        restrict(saved)
        # Последние подтверждённые права хранятся внутри снимка базы.
        # Пароли, действующий файл привязки и файлы модели сюда не подключены.
        files = {"settings/" + name: digest(SETTINGS / name) for name in INPUTS}
        for path, info in visit(ARCHIVE):
            files["archive/" + str(path)] = info
        if not inspect(saved, files, waiting=True):
            return None
        transfer(files, source_tree(), target)
    items = inventory(db, target["settings"], target["archive"], inputs=INPUTS)
    with closing(sqlite3.connect(db)) as saved:
        restrict(saved)
        inspect(saved, items, target["archive"])
    return publish(work, items, now, "daily")


def previous(now):
    results = []
    damaged = False
    for path in COPIES.iterdir():
        if not re.fullmatch("[a-f0-9]{64}", path.name):
            continue
        try:
            tree, meta, items = verified(path.name)
            require(meta["kind"] == "daily" and not meta["external"])
            stamp = datetime.fromisoformat(meta["created"])
            require(stamp <= now)
            with closing(sqlite3.connect(f"file:{tree['state']}/db?mode=ro", uri=True)) as db:
                restrict(db)
                inspect(db, items, tree["archive"])
            results.append((stamp, path.name))
        except (sqlite3.Error, KeyError, ValueError, TypeError, OSError, subprocess.SubprocessError):
            damaged = True
    return *max(results, default=(None, None)), damaged


def write(data):
    with tempfile.NamedTemporaryFile(mode="w", dir=STATUS.parent, delete=False) as stream:
        json.dump(data, stream)
        stream.flush()
        os.fsync(stream.fileno())
    Path(stream.name).replace(STATUS)
    sync(STATUS.parent)


def run_once(now):
    directory(COPIES)
    with open(COPIES / ".lock", "a", opener=lambda name, flags: os.open(name, flags | os.O_NOFOLLOW)) as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        stamp = key = None
        state = "error"
        try:
            stamp, key, damaged = previous(now)
            if not stamp or stamp.astimezone(MSK).date() < now.astimezone(MSK).date():
                if not stamp and not os.path.lexists(DB):
                    state = "damaged" if damaged else "waiting"
                    return
                with tempfile.TemporaryDirectory(prefix=".pending-", dir=COPIES) as work:
                    result = stage(Path(work), now)
                if result is None and not stamp:
                    state = "damaged" if damaged else "waiting"
                    return
                require(result)
                stamp, key, damaged = previous(now)
                require(key == result)
            state = "damaged" if damaged else "ok"
        finally:
            write(dict(checked=now.isoformat(), latest=stamp.isoformat() if stamp else None,
                       id=key, state=state, external=False))


def show():
    with open_file(STATUS) as stream:
        status = json.load(stream)
    print("Внешняя копия не подтверждена.")
    if status["latest"]:
        date = datetime.fromisoformat(status["latest"]).astimezone(MSK)
        require(re.fullmatch("[a-f0-9]{64}", status["id"]))
        print("Проверенная местная копия от", date.strftime("%d.%m.%Y %H:%M МСК"), status["id"])
    checked = datetime.fromisoformat(status["checked"])
    print("Последняя проверка", checked.astimezone(MSK).strftime("%d.%m.%Y %H:%M МСК"))
    if status["state"] == "damaged":
        print("Есть повреждённая копия. Сверьте все даты и носитель.")
    require(0 <= (datetime.now(timezone.utc) - checked).total_seconds() < 300)
    require(status["state"] == "ok" and status["latest"])
    require(date <= checked and date.date() == checked.astimezone(MSK).date())


def main(action):
    os.umask(0o077)
    if action == "show":
        show()
        return
    require(action == "watch")
    while True:
        try:
            run_once(datetime.now(timezone.utc))
        except Exception:
            print("Не подтверждена местная копия. Сверьте состояние и предыдущую версию.", flush=True)
        time.sleep(60)


if __name__ == "__main__":
    try:
        main(*sys.argv[1:])
    except Exception:
        sys.exit("Нет подтверждения текущей ежедневной копии. Сверьте доступность и журнал.")

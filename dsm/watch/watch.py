"""Координатор установленного пилота. Один процесс владеет обходом и доставкой."""
import collections
import os
from pathlib import Path
import stat
import subprocess
import sys
import time

RETRY = {"network", "history", "missing", "script"}


def compare(m, uid, number, data, previous):
    events = data["events"]
    ids = {event["id"] for event in events}
    if not ids or len(ids) != len(events) or data["number"] != number:
        return "identity", []
    if not previous:
        missing, _ = m.baseline(m.control()["portfolio"][uid]["before"], events)
        return ("baseline" if missing else "verified"), []
    if data["link"] != previous["link"] or data["sections"] < previous["sections"]:
        return "section", []
    old = {e["id"]: e for e in previous["events"]}
    if not ids.issuperset(old):
        return "missing", []
    for event in events:
        was = old.get(event["id"], {}).get("hearing")
        now = event.get("hearing") or {}
        if was and any(was.get(key) != now.get(key) for key in ("id", "order", "fingerprint")):
            return "hearing", []
    known = {m.ekey(e) for e in old.values()}
    return "verified", [e for e in events if m.ekey(e) not in known]


def event_notice(m, uid, number, event):
    note = f"КАД · {number}\n{m.title(event)}\n"
    hearing = event.get("hearing")
    if hearing and hearing["decision"]["kind"] == "unclear":
        note += "Дату нужно сверить с актом. Календарь не изменён.\n"
    if hearing and hearing["decision"]["kind"] == "cancelled":
        note += "Заседание отменено. Проверьте прежнюю запись календаря.\n"
    m.emit("kad/" + uid + "/" + repr(m.ekey(event)), note + m.url(uid))


def accept(m, folder, progress, uid, number):
    path = folder / (uid + ".json")
    if not path.is_file():
        return "skipped"
    data = m.read(path)
    row = progress.setdefault(uid, {})
    if row.get("attempt", 0) >= data["checked"]:
        return row["status"]
    status = data["status"]
    if status == "ok":
        last = row.get("last")
        before = m.read(m.W / "rounds" / last / path.name) if last else None
        status, events = compare(m, uid, number, data, before)
        if status == "verified":
            for event in events:
                event_notice(m, uid, number, event)
            row.update(last=folder.name, success=data["checked"], count=len(data["events"]),
                       sections=data["sections"])
    if status == "pause":
        m.emit("pause/" + folder.name,
               f"КАД приостановил проверку. Требуется подтверждение владельца по делу {number}. "
               "Проверка почты продолжится.")
    row.update(status=status, attempt=data["checked"])
    return status


def begin(m, hist, slot, now, retry):
    if not retry:
        cfg = m.control()
        hist["digest"] = dict(start=now, owner=cfg["owner"], since=cfg["since"],
                              cases={uid: c["number"] for uid, c in cfg["portfolio"].items()})
    hist["digest"].pop("due", None)
    hist.pop("gap_due", None)
    hist.update(done=slot, start=now, returncode=None, retrying=retry, active=True)
    m.save(m.W / "monitor.json", hist)


def collect(m, hist, folder):
    turn = hist["digest"]
    scope = m.control()["portfolio"]
    path = m.W / "progress.json"
    progress = m.read(path)
    rows = collections.Counter()
    plan = m.read(folder / "plan.json")
    changed = False
    for uid, number, _ in plan:
        if uid in scope and number == scope[uid]["number"] == turn["cases"].get(uid):
            attempt = progress.get(uid, {}).get("attempt")
            rows[accept(m, folder, progress, uid, number)] += 1
            changed |= attempt != progress.get(uid, {}).get("attempt")
    if changed:
        m.save(path, progress)
    return rows


def review(m, hist, folder):
    turn = hist["digest"]
    rows = collect(m, hist, folder)
    paused = (m.W / "pause.json").exists() or rows["pause"]
    gaps = sum(rows.values()) - rows["verified"]
    if not paused and not hist["retrying"] and RETRY.intersection(rows):
        turn["due"] = hist["gap_due"] = m.stamp() + 900
    turn["had_gaps"] = turn.get("had_gaps", False) or bool(gaps)
    turn["pending"] = turn["had_gaps"] and not paused
    # Записываем связь с повтором раньше отметки о завершении. Повторное
    # чтение того же каталога после сбоя не создаст вторую сводку.
    hist["active"] = False
    m.save(m.W / "monitor.json", hist)
    m.save(folder / "reviewed", dict(at=m.stamp(), summary=rows, retry=hist["retrying"],
                                      elapsed=m.stamp() - hist["start"]))


def current_folder(m, hist):
    folders = [p for p in (m.W / "rounds").iterdir()
               if p.name.isdigit() and int(p.name) >= hist["start"] and (p / "plan.json").exists()]
    return folders[0] if len(folders) == 1 else None


def finish(m, hist, code):
    hist["returncode"] = code
    folder = current_folder(m, hist)
    if folder:
        if (folder / "end.json").exists():
            hist["returncode"] = 0
        review(m, hist, folder)
    else:
        hist["active"] = False
        hist["returncode"] = -1
    if hist["returncode"] and not (m.W / "pause.json").exists():
        m.emit("aborted/" + str(hist["start"]),
               "КАД · обход прерван. Сверьте непроверенные дела. Предыдущая история сохранена.")


def start_process(script, *options):
    return subprocess.Popen(["/usr/bin/python3", "-I", "-B", str(script), *options],
                            stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                            stderr=subprocess.DEVNULL)


def run(m, digest):
    lease = m.lock("coordinator")
    m.checksvc()
    state = m.W / "monitor.json"
    hist = m.read(state)
    checked_day = child = mail = None
    mail_due = 0

    def issue(tag, condition):
        problems = hist["problems"]
        if condition:
            since = problems.setdefault(tag, m.stamp())
            if m.stamp() - since >= 180:
                m.emit(f"trouble/{tag}/{since}",
                       f"{tag} · проверка не завершена с {m.ts(since)} МСК. Нужна сверка.")
        elif tag in problems:
            since = problems.pop(tag)
            if m.stamp() - since >= 180:
                m.emit(f"normal/{tag}/{since}", f"{tag} · подключение восстановлено.")

    while lease:
        m.checksvc()
        now = m.stamp()
        current, due = m.slot(now)
        if mail and mail.poll() is not None:
            hist["mail_result"] = mail.returncode
            issue("Почта", mail.returncode != 0)
            mail = None
        if mail and now - hist["mail_start"] > 180:
            mail.kill()
        if not mail and now >= mail_due:
            mail_due = now + 60
            hist["mail_start"] = now
            mail = start_process(m.__file__, "inbox")
        if hist.get("active"):
            try:
                if child is None or child.poll() is not None:
                    finish(m, hist, child.returncode if child else -1)
                    issue("КАД", hist["returncode"] != 0)
                    child = None
                else:
                    # Новые события и пауза не ждут проверки остальных дел.
                    folder = current_folder(m, hist)
                    if folder:
                        collect(m, hist, folder)
                issue("Сверка", False)
            except Exception:
                hist["active"] = True
                issue("Сверка", True)
        paused = (m.W / "pause.json").exists()
        request = m.W / "verify-once"
        full = current > hist["done"] or request.is_file()
        retry = not full and hist.get("gap_due", now + 1) <= now
        if not hist.get("active") and not paused and (full or retry):
            if request.is_file():
                request.unlink()
            begin(m, hist, current, now, retry)
            child = start_process(m.collector, *(["gaps"] if retry else []))
        try:
            m.flush()
            issue("Доставка", any(m.read(p)["state"] == "uncertain"
                                  for p in (m.W / "outbox").glob("*.json")))
        except Exception:
            issue("Доставка", True)
        if not hist.get("active") and not paused:
            if (m.W / "calendar-enabled").is_file() and now >= hist.get("next_file", 0):
                try:
                    m.process_files()
                    issue("Календарь", any(m.read(p)["state"] == "uncertain"
                                           for p in (m.W / "notices").glob("*.json")))
                except Exception:
                    hist["next_file"] = now + 120
                    issue("Календарь", True)
            try:
                digest.deliver(m, hist)
                issue("Сводка КАД", False)
            except Exception:
                issue("Сводка КАД", True)
        hist.update(heartbeat=m.stamp(), due=due, paused=paused)
        m.save(state, hist)
        day = m.msk().strftime("%Y-%m-%d")
        if not child and not mail and day != checked_day:
            try:
                m.snap(day)
                checked_day = day
                issue("Копия", False)
            except Exception:
                issue("Копия", True)
        time.sleep(12)


if __name__ == "__main__":
    # Единственный обработчик запускается с -I в закрытом каталоге пилота.
    root = Path(__file__).resolve().parent
    for p in (root, root / "monitor.py", root / "digest.py", Path(__file__)):
        if (p.is_symlink() or p.stat().st_uid or p.stat().st_mode & 0o077 or os.listxattr(p)
                or (p != root and not stat.S_ISREG(p.stat().st_mode))):
            raise SystemExit("Проверьте права каталога наблюдения")
    sys.path.insert(0, str(root))
    import monitor
    import digest
    if monitor.W != root:
        raise SystemExit("Проверьте каталог пилота")
    run(monitor, digest)

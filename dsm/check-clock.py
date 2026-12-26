"""Часы системы, остановка по сигналу и продолжение через локальный чат."""
from contextlib import contextmanager
from datetime import datetime, timedelta, timezone
import fcntl
import json
import os
from pathlib import Path
import sqlite3
import subprocess
import sys
import time

from check import ready, same_event
from demo_ai import calendar, model
from demo_ai_service import report, settings
from demo_scenario import answer, event, until
from demo_telegram import key, telegram

EXE = "/legalflow"
ROOT = Path("/state")


def wait_for(child, test, what):
    for _ in range(300):
        if child.poll() is not None:
            raise AssertionError("Служба завершилась до проверки " + what)
        if test():
            return
        time.sleep(0.1)
    raise AssertionError("Истекло время ожидания " + what)


@contextmanager
def running(chat, env):
    env.pop("LEGALFLOW_BOT_TOKEN_FILE")
    cmd = [sys.executable, "-I", "-B", "/control/run.py", "exercise", str(chat.server_port)]
    with subprocess.Popen(cmd, text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE, env=env) as child:
        try:
            yield child
        finally:
            child.terminate()
            try:
                data, errors = child.communicate(timeout=32)
            except subprocess.TimeoutExpired:
                child.kill()
                child.wait()
                raise
            assert not child.returncode and "Служба завершила обработку" in data
            for word in ("botExample", "Д-011", "PRIVATE-MARKER", "/sendDocument", "fictional-key"):
                assert word not in data + errors
    with (ROOT / "db.service-lock").open("r+b") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
    with sqlite3.connect("file:/state/db?mode=ro", uri=True) as db:
        assert db.execute("PRAGMA integrity_check").fetchone() == ("ok",)


def sweep(chat, env, ai):
    # Системный перезапуск мог попасть в тот же интервал. Проверяем
    # именно приём КАД в следующем обходе, без смены часов устройства.
    at = (datetime.now(timezone.utc) + timedelta(days=1)).replace(hour=9, minute=0, second=0, microsecond=0)
    at = at.strftime("%Y-%m-%dT%H:%M:%SZ")
    env.pop("LEGALFLOW_BOT_TOKEN_FILE")
    chat.last_id = chat.base = 500
    with chat.run(EXE, ROOT, env, source="/input/source.json", mail="/mail", policy="/input/rights"):
        assert not chat.tick(at=at) and not chat.files
        until(ready)
        assert not chat.tick(at=at) and not chat.files
        card, = chat.tick("/lf40 Д-011/2030", at=at)
        assert all(part in card["text"] for part in ("30.01.2030 11:00", "По данным КАД", "Почта ·"))
        assert not chat.files and not ai.calls
        same_event()
    print("Проверен следующий обход КАД. Письмо и публикация относятся к одному переносу.")


def committed(position):
    info = json.loads(subprocess.check_output([EXE, "service-info", "--db", ROOT / "db"]))
    return not info["неизвестная_доставка"] and info["чат"] == {
        "имитация": True, "позиция": position, "обработка": False,
        "ожидают": 0, "без_подтверждения": False}


def busy(chat, env):
    env.pop("LEGALFLOW_BOT_TOKEN_FILE")
    cmd = [sys.executable, "-I", "-B", "/control/run.py", "exercise", str(chat.server_port)]
    with (ROOT / "db.service-lock").open("r+b") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        result = subprocess.run(cmd, env=env, capture_output=True, timeout=12)
        assert result.returncode and b"botExample" not in result.stderr
        assert not chat.offsets and not Path("/tmp/ready").exists()


def test(phase, together):
    def generate(task):
        return answer(task, "empty") if "pages" in task else calendar(task)

    with telegram() as chat, model(port=16432) as ai:
        ai.produce = generate
        env = settings(EXE, Path("/tmp"), ai, document=True, timeout=8000) if together else dict(os.environ)
        if together and phase in ("open", "copies", "damaged", "outage"):
            env["LEGALFLOW_DAILY_COPY"] = "1"
        chat.files, chat.messages = [], []
        if phase == "sweep":
            return sweep(chat, env, ai)
        if phase == "busy":
            return busy(chat, env)
        if phase in ("receipt", "repeat"):
            # В том же чате снова предложены три прежние команды.
            chat.submit("/lf40 Д-011/2030")
            chat.submit("Проверки")
            chat.submit("/lf40 Д-011/2030")
        chat.last_id = chat.base = dict(open=0, receipt=100, repeat=200, copies=300, damaged=400, outage=450)[phase]

        def request(text):
            index = len(chat.messages)
            chat.submit(text)
            wait_for(child, lambda: len(chat.messages) > index, "ответа")
            return chat.messages[index]

        prior = "11:00" if together else "10:00"
        with running(chat, env) as child:
            if phase == "open":
                wait_for(child, lambda: Path("/tmp/ready").is_file(), "первого цикла")
                party = request("/lf40 Д-011/2030")
                choice = request(key(party, "Ромашка"))
                if together:
                    wait_for(child, lambda: committed(3), "выбора стороны")
                    (ROOT / "selected").touch(exist_ok=False)
                    wait_for(child, lambda: (ROOT / "accept").exists(), "проверки до включения")
                    assert len(chat.messages) == 2
                summary = request(key(choice, "Взять на контроль"))
                assert "Первая сводка" in summary["text"] and "28.01.2030 " + prior in summary["text"]
                wait_for(child, lambda: chat.files, "первой даты")
                item = event(chat.files[0], together)
                assert item["DTSTART"] == ("20300128T080000Z" if together else "20300128T070000Z")
                (ROOT / "ticket").write_text(json.dumps([item["UID"], int(item["SEQUENCE"])]))
            elif phase == "receipt":
                wait_for(child, lambda: chat.files, "переноса")
                notice, = chat.messages
                assert "28.01.2030 " + prior in notice["text"] and "30.01.2030 11:00" in notice["text"]
                part, = chat.files
                item = event(part, together)
                uid, version = json.loads((ROOT / "ticket").read_text())
                assert item["UID"] == uid and version < int(item["SEQUENCE"])
                assert item["DTSTART"] == "20300130T080000Z"
            elif phase == "copies":
                wait_for(child, lambda: chat.messages, "предупреждения о копии")
                note, = chat.messages
                assert "Проверьте ежедневное копирование" in note["text"]
                assert "Д-011" not in note["text"] and "/archive" not in note["text"]
                first = request("Проверки")
                assert "Проверьте ежедневное копирование" in first["text"]
                wait_for(child, lambda: committed(302), "завершения первой команды")
                (ROOT / "observed").touch(exist_ok=False)
                status = Path("/notice/last.json")
                wait_for(child, lambda: json.loads(status.read_text())["state"] == "ok", "новой копии")
                latest = request("Проверки")
                assert "Последняя проверенная местная копия" in latest["text"]
                assert "Внешняя копия не подтверждена" in latest["text"]
                assert "Проверьте ежедневное" not in latest["text"] and len(chat.messages) == 3
            elif phase in ("damaged", "outage"):
                wait_for(child, lambda: chat.messages, "изменения состояния копий")
                warning, = chat.messages
                assert "Проверьте ежедневное копирование" in warning["text"]
                assert ("за текущие сутки не подтверждена" in warning["text"]) == (phase == "outage")
                if phase == "damaged":
                    assert "повреждённая копия" in warning["text"]
                assert "Внешняя копия не подтверждена" in request("Проверки")["text"]
                wait_for(child, lambda: committed(chat.base + 2), "ответа о копиях")
                assert len(chat.messages) == 2
            else:
                card = request("/lf40 Д-011/2030")
                assert "30.01.2030 11:00" in card["text"]
                state = request("Проверки")
                assert "Почта не проверена" not in state["text"]
                assert not chat.files and len(chat.messages) == 2
        if phase in ("open", "receipt", "repeat"):
            assert chat.offsets[0] == (0 if phase == "open" else 4)
        assert len(chat.files) == (1 if phase in ("open", "receipt") else 0)
        if phase == "repeat":
            assert not ai.calls and len(chat.messages) == 2
            assert len(list(Path("/archive").rglob("*.pdf"))) == 1
        calls = 1 if phase == "open" else 3
        assert report(EXE, ROOT)["обращений"] == (calls if together else 0)
        print("Проверены команда, позиция чата и обычная остановка", phase)


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError
    test(sys.argv[1], sys.argv[2] == "together")

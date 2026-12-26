"""Завершить одну службу командой stop при остановке контейнера."""
import json
import os
from pathlib import Path
import re
import signal
import selectors
import stat
import subprocess
import sys
import time

PRIVATE = Path("/access")
RIGHTS = PRIVATE / "rights.json"
TOKEN = PRIVATE / "bot-token"
LINK = "https://kad.arbitr.ru/Card/romashka11.first.demo"
PIPE = Path("/tmp/command")


def require(ok):
    if not ok:
        raise ValueError


def secret(path):
    info = path.lstat()
    require(stat.S_ISREG(info.st_mode) and info.st_uid == os.getuid() and
            info.st_nlink == 1 and info.st_mode & 0o077 == 0 and 0 < info.st_size <= 65536)
    return path.read_text()


def keys():
    folder = Path("/private")
    for member in folder.iterdir():
        secret(member)
    for record in json.loads(secret(folder / "ai.json")).values():
        if record is not None and record.get("key_file") is not None:
            path = Path(record["key_file"])
            require(path.parent == folder and path.name not in ("ai.json", "permissions.json"))
            secret(path)


def probe(value):
    config = "/private/ai.json"
    info = ["/legalflow", "ai-info", config]
    if value == "info":
        subprocess.run(info, check=True)
        return
    require(re.fullmatch("[a-f0-9]{64}", value))
    keys()
    require(json.loads(subprocess.check_output(info))["календарь"]["код"] == value)
    subprocess.run(["/legalflow", "ai-test", config, value], check=True)


def check(mode):
    require(mode in ("chat", "together"))
    values = json.loads(secret(RIGHTS))
    user, start = values["owner"], values["since"]
    require(set(values) == {"owner", "private_chat", "since", "cases"})
    require(type(user) is int and 0 < user < 2**63)
    require(type(values["private_chat"]) is int and values["private_chat"] == user)
    require(type(start) is int and 100 < start <= time.time())
    grant = values["cases"][LINK]
    require(set(values["cases"]) == {LINK} and set(grant) == {"since", "subscribed"})
    require(type(grant["since"]) is int and start <= grant["since"] <= time.time())
    require(grant["subscribed"] is True)
    token = secret(TOKEN).strip()
    require(re.fullmatch(r"[1-9]\d*:[A-Za-z0-9_-]+", token, flags=re.ASCII))
    require(int(token.split(":", 1)[0]) < 2**64)
    if mode == "together":
        require(os.environ["LEGALFLOW_IMAP_CONFIG"] == "/config/imap.json")
        config = json.loads(secret(Path("/config/imap.json")))
        require(config["host"] == "inbox" and config["port"] == 10993 and config["user"] == "study")
        require(config["authserv_id"] == "mx.study.invalid" and config["strips_inbound_results"] is True)
        keys()
        # Поставщиков, адреса и разрешения проверяет только само приложение.
        digest = Path("/input/move.sha256").read_text().strip()
        command = ["/legalflow", "ai-access", "romashka11.first.demo"]
        require(json.loads(subprocess.check_output(command))["календарь"]["выбор"] == "ИИ")
        raw = subprocess.check_output([*command, digest])
        access = json.loads(raw)
        require(access["обращений"] == 0)
        require(all(access[task]["выбор"] == "ИИ" for task in ("календарь", "разбор")))
    else:
        require(not any(key in os.environ for key in (
            "LEGALFLOW_IMAP_CONFIG", "LEGALFLOW_AI_CONFIG", "LEGALFLOW_AI_POLICY")))


def current():
    return json.loads(subprocess.check_output(["/legalflow", "service-info", "--db", "/state/db"]))["пауза_кад"]


def restore(since):
    require(since == current())
    require(stat.S_ISFIFO(PIPE.lstat().st_mode))
    with os.fdopen(os.open(PIPE, os.O_WRONLY | os.O_NONBLOCK | os.O_NOFOLLOW), "w") as out:
        out.write("restore " + since + "\n")


def serve(arguments):
    stopping = False

    def shutdown(*_):
        nonlocal stopping
        stopping = True

    signal.signal(signal.SIGTERM, shutdown)
    signal.signal(signal.SIGINT, shutdown)
    os.mkfifo(PIPE, 0o600)
    cmd = ["/legalflow", "service", "/input/source.json", "--db", "/state/db", "--mail-dir", "/mail"]
    ready = Path("/tmp/ready")
    try:
        with os.fdopen(os.open(PIPE, os.O_RDWR | os.O_NOFOLLOW), "wb", buffering=0) as pipe:
            with subprocess.Popen(cmd + arguments, stdin=pipe, stdout=subprocess.PIPE) as service:
                with selectors.DefaultSelector() as monitor:
                    monitor.register(service.stdout, selectors.EVENT_READ)
                    while service.poll() is None and not stopping:
                        if not monitor.select(0.2):
                            continue
                        line = service.stdout.readline()
                        if not line:
                            break
                        report = json.loads(line)
                        if "warnings" in report:
                            # Блокировка получена, первый цикл обработки состоялся.
                            ready.touch()
                        if report.get("warning") or report.get("warnings") or report.get("mail_warning"):
                            print("Сверьте состояние источников в чате.", file=sys.stderr, flush=True)
                if service.poll() is None:
                    pipe.write(b"stop\n")
                code = service.wait()
    finally:
        ready.unlink(missing_ok=True)
        PIPE.unlink(missing_ok=True)
    require(code == 0 and stopping)
    print("Служба завершила обработку.")


def main(action, mode):
    os.umask(0o077)
    if action == "probe":
        probe(mode)
    elif action == "pause":
        print(current() or "Нет паузы КАД.")
    elif action == "restore":
        restore(mode)
    elif action == "exercise":
        # Только локальный учебный чат, отдельная база имитации.
        require("LEGALFLOW_BOT_TOKEN_FILE" not in os.environ)
        serve(["--telegram-mock", "/input/rights", str(int(mode))])
    else:
        check(mode)
        if action == "check":
            print("Настройки проверены без обращения к получателям.")
        elif action == "start":
            serve(["--telegram", str(RIGHTS)])
        else:
            raise ValueError


if __name__ == "__main__":
    try:
        main(*sys.argv[1:])
    except Exception:
        sys.exit("Сверьте настройки, полномочия, компоненты и состояние учебной службы.")

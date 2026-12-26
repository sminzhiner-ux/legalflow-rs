"""Закрытый учебный ящик. Без приёма SMTP, свободного текста и внешних адресов."""
import imaplib
from datetime import datetime, timezone
import json
import os
from pathlib import Path
import secrets
import ssl
import subprocess
import sys
import time

DATA = Path("/data")
CONFIG = Path("/config/imap.json")
BOX = DATA / "Maildir"
STUDY_CLOCK = os.environ.get("STUDY_CLOCK") == "1"
RECEIPT = datetime(2030, 1, 15, 10, 0, 30, tzinfo=timezone.utc).timestamp()


def initialize():
    # Пустые отдельные тома, запуск один раз. При обрыве создать новые.
    if any(DATA.iterdir()) or any(CONFIG.parent.iterdir()):
        raise ValueError
    for folder in ("cur", "tmp", "new"):
        (BOX / folder).mkdir(parents=True)
    (DATA / "state").mkdir()
    (BOX / "dovecot-acl").write_text("owner lr\n")
    subprocess.run(["openssl", "req", "-newkey", "rsa:2048", "-nodes", "-x509", "-days", "14",
                    "-subj", "/CN=inbox", "-addext", "subjectAltName=DNS:inbox",
                    "-addext", "basicConstraints=critical,CA:TRUE",
                    "-addext", "keyUsage=critical,digitalSignature,keyCertSign,keyEncipherment",
                    "-keyout", DATA / "key.pem", "-out", DATA / "cert.pem"],
                   check=True, stderr=subprocess.DEVNULL)
    password = secrets.token_hex(32)
    with (DATA / "users").open("x") as users:
        users.write("study:{PLAIN}" + password + "\n")
    with CONFIG.open("x") as client:
        json.dump(dict(host="inbox", port=10993, user="study", password=password,
                       authserv_id="mx.study.invalid", strips_inbound_results=True,
                       ca_pem=(DATA / "cert.pem").read_text()), client)


def deliver(name):
    if name not in ("ordinary", "move", "copy", "orders"):
        raise ValueError
    # Только встроенные примеры. Результат принадлежит вымышленному
    # приёмнику в изолированной сети. Внешней проверки DKIM здесь нет.
    source = "move" if name == "copy" else name
    data = Path("/control", source + ".eml").read_bytes()
    filename = f"{time.time_ns()}.{secrets.token_hex(12)}.inbox"
    tmp = BOX / "tmp" / filename
    with tmp.open("xb") as stream:
        stream.write(data)
        stream.flush()
        os.fsync(stream.fileno())
    if STUDY_CLOCK:
        os.utime(tmp, (RECEIPT, RECEIPT))
    flags = "S" if name == "ordinary" else "F" if name == "move" else ""
    tmp.rename(BOX / "cur" / (filename + ":2," + flags))


def inspect():
    cfg = json.loads(CONFIG.read_text())
    context = ssl.create_default_context(cadata=cfg["ca_pem"])
    with imaplib.IMAP4_SSL("inbox", 10993, ssl_context=context, timeout=5) as server:
        if server.login("study", cfg["password"])[0] != "OK":
            raise ValueError
        status, rights = server.myrights("INBOX")
        if status != "OK" or len(rights) != 1 or set(rights[0].split()[-1].strip(b'"')) != set(b"lr"):
            raise ValueError
        status, counts = server.select("INBOX", readonly=True)
        if status != "OK":
            raise ValueError
        validity = int(server.response("UIDVALIDITY")[1][0])
        status, ids = server.uid("SEARCH", None, "ALL")
        uids = ids[0].split()
        if status != "OK" or int(counts[0]) != len(uids):
            raise ValueError
        records = {}
        for uid in uids:
            status, reply = server.uid("FETCH", uid, "(UID FLAGS RFC822.SIZE INTERNALDATE)")
            if status != "OK" or len(reply) != 1:
                raise ValueError
            if STUDY_CLOCK and time.mktime(imaplib.Internaldate2tuple(reply[0])) != RECEIPT:
                raise ValueError
            flags = sorted(x.decode() for x in imaplib.ParseFlags(reply[0]) if x != b"\\Recent")
            records[int(uid)] = flags
        print(json.dumps(dict(validity=validity, messages=records), sort_keys=True))


def main(action):
    os.umask(0o077)
    if action == "init":
        initialize()
    elif action == "serve":
        os.execv("/usr/sbin/dovecot", ["dovecot", "-F"])
    elif action == "status":
        inspect()
    else:
        deliver(action)


if __name__ == "__main__":
    try:
        main(*sys.argv[1:])
    except Exception as error:
        frame = error.__traceback__
        step = frame.tb_next.tb_lineno if frame.tb_next else frame.tb_lineno
        sys.exit(f"Проверьте состояние отдельного учебного ящика. Строка {step}.")

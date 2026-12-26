"""Один опрос отдельного ящика. Только EXAMINE, UID SEARCH и UID FETCH BODY.PEEK."""
import hashlib
import imaplib
import json
import os
import re
import ssl
import sys
import threading


def check(value):
    if not value:
        raise ValueError
    return value


def send(value, data=b""):
    out = sys.stdout.buffer
    out.write(json.dumps(value, ensure_ascii=True).encode() + b"\n")
    out.write(data)
    out.flush()


class Reader(imaplib.IMAP4_SSL):
    # Ограничиваем размер до выделения памяти для литерала.
    limit = 0
    left = 96 * 1024 * 1024

    def read(self, size):
        check(0 < size <= min(self.left, self.limit))
        self.left -= size
        data = super().read(size)
        check(len(data) == size)
        return data

    def readline(self):
        data = super().readline()
        self.left -= len(data)
        check(self.left >= 0)
        return data


def ok(reply):
    status, result = reply
    check(status == "OK")
    return result


def fetch(server, uid, header):
    section = "[HEADER]<0.65537>" if header else "[]"
    server.limit = 65537 if header else 64 * 1024 * 1024
    reply = ok(server.uid("FETCH", uid, f"(UID INTERNALDATE RFC822.SIZE BODY.PEEK{section})"))
    server.limit = 0
    check(server.response("UIDVALIDITY")[1] == [None])
    check(len(reply) == 2 and isinstance(reply[0], tuple))
    (before, data), after = reply
    label = "BODY[HEADER]<0>" if header else "BODY[]"
    marker = f"{label} {{{len(data)}}}".encode()
    check(before.endswith(marker))
    line = before[:-len(marker)] + after
    check(re.fullmatch(rb'[1-9][0-9]* \((?: *(?:UID [0-9]+|RFC822\.SIZE [0-9]+|INTERNALDATE "[^"]+")){3} *\)', line))
    check(re.findall(rb"UID ([0-9]+)", line) == [uid])
    dates = re.findall(rb'INTERNALDATE "([^"]+)"', line)
    sizes = re.findall(rb'RFC822\.SIZE ([0-9]+)', line)
    check(len(dates) == 1 and len(sizes) == 1)
    send([int(uid), header, len(data), dates[0].decode("ascii"), int(sizes[0])], data)


def main():
    config = json.loads(sys.stdin.buffer.readline())
    host, port = config["host"], config["port"]
    user, password = config["user"], config["password"]
    check(re.fullmatch(r"[a-zA-Z0-9._@%+-]{1,254}", user))
    check(password and password.isascii() and password.isprintable())
    context = ssl.create_default_context(cadata=config.get("ca_pem"))
    context.minimum_version = ssl.TLSVersion.TLSv1_2
    with Reader(host, port, ssl_context=context, timeout=8) as server:
        ok(server.login(user, password))
        ok(server.select("INBOX", readonly=True))
        validity = server.response("UIDVALIDITY")[1]
        check(len(validity) == 1 and re.fullmatch(rb"[1-9][0-9]{0,9}", validity[0]))
        identity = [host, port, user, "INBOX", config["authserv_id"], int(validity[0])]
        check(identity[-1] <= 4294967295)
        stamp = hashlib.sha256(json.dumps(identity).encode()).hexdigest()
        found = ok(server.uid("SEARCH", None, "FROM", '"guard@arbitr.ru"'))
        check(len(found) == 1 and server.response("UIDVALIDITY")[1] == [None])
        ids = found[0].split()
        check(len(ids) <= 10000 and len(set(ids)) == len(ids))
        check(all(re.fullmatch(rb"[1-9][0-9]{0,9}", uid) for uid in ids))
        send([stamp, sorted(map(int, ids))])
        for command in sys.stdin.buffer:
            mode, uid = command.split()
            check(uid in ids and mode in (b"HEADER", b"ALL"))
            fetch(server, uid, mode == b"HEADER")


timer = threading.Timer(50, os._exit, (1,))
timer.daemon = True
timer.start()
try:
    main()
finally:
    timer.cancel()

"""Вымышленный сервер TLS на стандартном сервере GitHub. Внешних подключений нет."""
import json
import os
from pathlib import Path
import re
import secrets
import socketserver
import ssl
import subprocess
import sys
import tempfile
import threading


class Inbox(socketserver.StreamRequestHandler):
    def handle(self):
        server = self.server
        send = self.wfile.write
        send(b"* OK demo\r\n")
        for line in self.rfile:
            tag, command = line.strip().split(b" ", 1)
            if command == b"CAPABILITY":
                send(b"* CAPABILITY IMAP4rev1\r\n")
            elif command.startswith(b"LOGIN "):
                assert command == b'LOGIN study "' + server.password.encode() + b'"'
            elif command == b"EXAMINE INBOX":
                send(b"* 5 EXISTS\r\n* OK [UIDVALIDITY %d] Id\r\n" % server.validity)
            elif command == b'UID SEARCH FROM "guard@arbitr.ru"':
                send(b"* SEARCH " + b" ".join(str(i).encode() for i in server.messages) + b"\r\n")
            elif command == b"LOGOUT":
                send(b"* BYE demo\r\n")
                return
            else:
                match = re.fullmatch(rb"UID FETCH (\d+) \(UID INTERNALDATE BODY\.PEEK\[(HEADER)?\]\)", command)
                if not match:
                    server.violations.append("write or unsupported command")
                    return
                uid = int(match[1])
                header = bool(match[2])
                server.calls.append((uid, header))
                if not header and uid < 17:
                    server.violations.append("unexpected body")
                    return
                data = server.messages[uid]
                if header:
                    data = data.split(b"\r\n\r\n")[0] + b"\r\n\r\n"
                elif server.interrupt:
                    return
                elif server.mismatch:
                    data = data.replace(b"dkim=pass", b"dkim=fail")
                section = b"HEADER" if header else b""
                send(b'* %d FETCH (UID %d INTERNALDATE "15-Jan-2030 08:00:00 +0000" BODY[%s] {%d}\r\n'
                     % (uid - 13, uid, section, len(data)))
                send(data + b")\r\n")
            send(tag + b" OK done\r\n")


class Server(socketserver.TCPServer):
    allow_reuse_address = True

    def handle_error(self, request, address):
        if not isinstance(sys.exc_info()[1], (ConnectionResetError, BrokenPipeError)):
            self.violations.append("server exception")


def fixture(root):
    cert, key = root / "ca.pem", root / "key.pem"
    subprocess.run(["openssl", "req", "-newkey", "rsa:2048", "-nodes", "-x509", "-days", "1",
                    "-subj", "/CN=localhost", "-addext", "subjectAltName=IP:127.0.0.1",
                    "-addext", "basicConstraints=critical,CA:TRUE",
                    "-addext", "keyUsage=critical,digitalSignature,keyCertSign,keyEncipherment",
                    "-keyout", key, "-out", cert], check=True, stderr=subprocess.DEVNULL)
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.load_cert_chain(cert, key)
    server = Server(("127.0.0.1", 0), Inbox)
    server.socket = context.wrap_socket(server.socket, server_side=True)
    server.validity = 41
    server.password = secrets.token_hex(18)
    server.calls, server.violations = [], []
    server.interrupt = server.mismatch = False
    proof = b"Authentication-Results: mx.demo; dkim=pass header.d=arbitr.ru\r\n"
    valid = proof + Path("examples/eml/17.eml").read_text(encoding="utf-8").replace("\n", "\r\n").encode()
    ordinary = b"From: guard@arbitr.ru\r\nSubject: Other\r\nContent-Type: text/plain\r\n\r\nPRIVATE-MARKER"
    server.messages = {14: proof + ordinary, 15: valid.replace(b"dkim=pass", b"dkim=fail"),
                       16: proof + valid, 17: valid, 18: valid}
    config = {"host": "127.0.0.1", "port": server.server_address[1], "user": "study",
              "password": server.password, "authserv_id": "mx.demo", "strips_inbound_results": True,
              "ca_pem": cert.read_text()}
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return server, config


def test(exe, root):
    server, settings = fixture(root)
    mail, db, config = root / "mail", root / "db", root / "imap.json"
    mail.mkdir()
    source = Path("examples/case.json")
    subprocess.run([exe, "case", source, "--db", db], stdout=subprocess.DEVNULL, check=True)

    def tick(minute, connection):
        server.calls.clear()
        env = os.environ.copy()
        if connection is not None:
            config.write_text(json.dumps(connection))
            env["LEGALFLOW_IMAP_CONFIG"] = str(config)
        result = subprocess.run([exe, "service", source, "--db", db, "--mail-dir", mail, "--clock-stdin"],
                                input=f"2030-01-15T09:{minute:02}:00Z\nstop\n", env=env,
                                text=True, capture_output=True, check=True, timeout=65)
        for marker in ("PRIVATE-MARKER", server.password, "Authentication-Results:", "-----BEGIN"):
            assert marker not in result.stdout + result.stderr
        assert not server.violations
        return json.loads(result.stdout)

    assert tick(0, {**settings, "ca_pem": None})["warning"] and not server.calls
    assert tick(1, {**settings, "strips_inbound_results": False})["warning"] and not server.calls
    server.interrupt = True
    one = tick(2, settings)
    assert not one["received"] and one["cases"][0]["mail_count"] == 0
    assert server.calls == [(14, True), (15, True), (16, True), (17, True), (17, False)]
    server.interrupt = False
    done = tick(3, settings)
    assert server.calls == [(17, True), (17, False), (18, True), (18, False)]
    assert done["cases"][0]["mail_count"] == 1
    assert len(done["received"]) == 1
    files = done["received"][0]["files"]
    assert len(files) == 1 and "DTSTART:20300130T080000Z" in files[0]
    assert not tick(4, settings)["received"] and not server.calls
    server.validity += 1
    changed = tick(5, settings)
    assert changed["warning"] and not server.calls
    assert changed["cases"][0]["mail_success"] == "2030-01-15T09:04:00Z"
    (mail / "inbox.json").write_text("[]")
    assert tick(6, None)["warning"]
    server.validity -= 1
    server.messages[19] = server.messages[17]
    server.mismatch = True
    report = tick(7, settings)
    assert server.calls == [(19, True), (19, False)] and not report["received"]
    assert report["cases"][0]["mail_success"] == "2030-01-15T09:04:00Z"
    server.mismatch = False
    assert not tick(8, settings)["received"] and server.calls == [(19, True), (19, False)]
    assert not tick(9, settings)["received"] and not server.calls
    server.messages[20] = server.messages[17]
    assert tick(10, {**settings, "authserv_id": "other.demo"})["warning"] and not server.calls
    assert not tick(11, settings)["received"] and server.calls == [(20, True), (20, False)]
    assert server.password.encode() not in db.read_bytes()
    server.shutdown()
    server.server_close()


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as tmp:
        test(sys.argv[1], Path(tmp))

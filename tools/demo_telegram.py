"""Личный чат вымышленного владельца. Сервис видит только локальный HTTP."""
from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, HTTPServer
import json
from pathlib import Path
import subprocess
import threading

LINK = "https://kad.arbitr.ru/Card/romashka11.first.demo"
NOW = "2030-01-15T10:00:00Z"


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        assert self.path.startswith("/botExample/")
        method = self.path.rsplit("/", 1)[1]
        data = self.rfile.read(int(self.headers["Content-Length"])).decode()
        if method == "getUpdates":
            if self.server.on_poll:
                change, self.server.on_poll = self.server.on_poll, None
                change()
            pos = json.loads(data)["offset"]
            self.server.offsets.append(pos)
            result = [item for item in self.server.updates if item["update_id"] >= pos]
        elif method == "answerCallbackQuery":
            result = True
        else:
            if method == "sendMessage":
                msg = json.loads(data)
                assert msg["chat_id"] == 17
                if self.server.reject and self.server.reject in msg["text"]:
                    self.server.reject = None
                    self.send_response(400)
                    self.end_headers()
                    self.wfile.write(b'{"ok":false,"error_code":400}')
                    return
                self.server.last_id += 1
                msg["test_id"] = self.server.last_id
                self.server.messages.append(msg)
                if self.server.on_text:
                    self.server.on_text(msg["text"])
                if self.server.unknown and self.server.unknown in msg["text"]:
                    self.server.unknown = None
                    self.server.uncertain = True
                    self.send_response(200)
                    self.end_headers()
                    self.wfile.write(b'{"ok":true,"result":null}')
                    return
            else:
                assert method == "sendDocument" and 'name="chat_id"\r\n\r\n17\r\n' in data
                if self.server.reject and self.server.reject in data:
                    self.server.reject = None
                    self.send_response(400)
                    self.end_headers()
                    self.wfile.write(b'{"ok":false,"error_code":400}')
                    return
                self.server.last_id += 1
                self.server.files.append(data.replace("\r\n ", ""))
            result = {"chat": {"id": 17}, "message_id": self.server.last_id}
        reply = json.dumps({"ok": True, "result": result}).encode()
        self.send_response(200)
        self.send_header("Content-Length", str(len(reply)))
        self.end_headers()
        self.wfile.write(reply)


def rights(root, cases=None):
    if cases is None:
        cases = {LINK: dict(since=100, subscribed=True)}
    data = dict(owner=17, private_chat=17, since=100, cases=cases)
    (root / "rights").write_text(json.dumps(data))


def key(message, label):
    keyboard = message["reply_markup"]["inline_keyboard"]
    return next(b["callback_data"] for row in keyboard for b in row if label in b["text"])


class Chat(HTTPServer):
    base = 0

    def submit(self, action, *, user=17, reply=None):
        if action:
            who = {"id": user, "is_bot": False}
            message = {"date": 101, "chat": {"id": user, "type": "private"}}
            if reply is not None:
                message["reply_to_message"] = {"message_id": reply["test_id"], "from": {"is_bot": True},
                                               "chat": {"id": 17, "type": "private"}}
            if action.startswith("lf40:"):
                change = {"callback_query": {"message": message, "from": who, "id": "callback", "data": action}}
            else:
                change = {"message": {**message, "from": who, "text": action}}
            self.updates.append(dict(change, update_id=self.base + len(self.updates) + 1))

    def tick(self, action=None, *, at=NOW, user=17, reply=None, restore=None):
        self.messages, self.files = [], []
        self.submit(action, user=user, reply=reply)
        self.service.stdin.write(at + (" restore " + restore if restore else "") + "\n")
        self.service.stdin.flush()
        report = self.service.stdout.readline()
        assert "Д-011" not in report and json.loads(report)["as_of"] == at
        assert json.loads(self.service.stdout.readline()) == {"telegram": self.uncertain}
        return self.messages

    @contextmanager
    def run(self, exe, root, env=None, *, source="source", mail="mail", policy="rights"):
        cmd = [str(Path(exe).resolve()), "service", source, "--db", "db", "--mail-dir", mail,
               "--clock-stdin", "--telegram-mock", policy, str(self.server_port)]
        with subprocess.Popen(cmd, cwd=root, text=True, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                              stderr=subprocess.PIPE, env=env) as self.service:
            try:
                yield self
            finally:
                _, err = self.service.communicate("stop\n", timeout=15)
                assert not self.service.returncode
                assert not any(s in err for s in ("Д-011", "истец", "botExample", "/sendDocument"))


@contextmanager
def telegram():
    with Chat(("127.0.0.1", 0), Handler) as chat:
        chat.last_id = 0
        chat.updates = []
        chat.offsets = []
        chat.reject = None
        chat.unknown = None
        chat.uncertain = False
        chat.on_poll = chat.on_text = None
        worker = threading.Thread(target=chat.serve_forever, daemon=True)
        worker.start()
        try:
            yield chat
        finally:
            chat.shutdown()
            worker.join()

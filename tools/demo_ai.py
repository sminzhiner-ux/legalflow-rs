"""Ответы имитаций на встроенное задание, без доступа к моделям."""
from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import threading
import time


def calendar(data):
    assert "BEGIN:VCALENDAR" not in str(data)
    lines = ["BEGIN:VCALENDAR", "VERSION:2.0", "PRODID:" + data["PRODID"], "BEGIN:VEVENT"]
    # Порядок отличается от программной запасной записи.
    lines.extend(f"{k}:{v}" for k, v in reversed(data["VEVENT"]))
    return "\n".join(lines + ["END:VEVENT", "END:VCALENDAR"])


def reply(path, text):
    usage = {"input_tokens": 42, "output_tokens": 21}
    if path.endswith("/responses"):
        return dict(status="completed", usage=usage, output=[
            dict(type="message", content=[dict(type="output_text", text=text)])])
    if path.endswith("/chat/completions"):
        return dict(usage=dict(prompt_tokens=42, completion_tokens=21),
                    choices=[dict(message=dict(content=text), finish_reason="stop")])
    if path.endswith("/messages"):
        return dict(usage=usage, content=[dict(type="text", text=text)], stop_reason="end_turn")
    if path.endswith(":generateContent"):
        return dict(usageMetadata=dict(promptTokenCount=42, candidatesTokenCount=21),
                    candidates=[dict(content=dict(parts=[dict(text=text)]), finishReason="STOP")])
    assert path.endswith("/api/chat")
    return dict(message=dict(content=text), prompt_eval_count=42, eval_count=21, done=True)


class Model(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        data = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        if "messages" in data:
            prompt = data["messages"][0]["content"]
        elif "contents" in data:
            prompt = data["contents"][0]["parts"][0]["text"]
        else:
            prompt = data["input"]
        task = json.loads(prompt.rsplit("\n", 1)[-1])
        self.server.calls.append((self.path, dict(self.headers), data))
        mode = self.server.mode
        if mode == "delay":
            time.sleep(0.6)
        if mode in ("error", "redirect"):
            self.send_response(503 if mode == "error" else 307)
            self.send_header("Location", "/another")
            self.end_headers()
            return
        text = self.server.produce(task)
        if mode == "wrong":
            text = text.replace("20300130", "20300131")
        if mode == "private":
            text = "private-reply"
        if mode == "large":
            text = "private-reply" * 22000
        if mode == "extra":
            text = text.replace("END:VEVENT", "BEGIN:VALARM\nACTION:DISPLAY\nEND:VALARM\nEND:VEVENT")
        body = json.dumps(reply(self.path, text)).encode()
        self.send_response(200)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        try:
            self.wfile.write(body)
        except (ConnectionResetError, BrokenPipeError):
            pass


@contextmanager
def model(*, port=0):
    with ThreadingHTTPServer(("127.0.0.1", port), Model) as server:
        server.calls = []
        server.mode = "ok"
        server.produce = calendar
        server.base = f"http://127.0.0.1:{server.server_port}"
        worker = threading.Thread(target=server.serve_forever, daemon=True)
        worker.start()
        try:
            yield server
        finally:
            server.shutdown()
            worker.join()

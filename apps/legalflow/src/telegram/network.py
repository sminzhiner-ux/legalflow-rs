"""Транспорт Bot API. Токен и тело поступают только через stdin."""
import json
import secrets
import sys
import urllib.error
import urllib.request


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None


def request(data):
    method = data["method"]
    if method not in ("getUpdates", "sendMessage", "sendDocument", "answerCallbackQuery"):
        raise ValueError("method")
    url = data["base"] + "/bot" + data["token"] + "/" + method
    fields = data["fields"]
    if method == "sendDocument":
        boundary = "legalflow" + secrets.token_hex(16)
        parts = []
        for key, value in fields.items():
            if key == "document":
                parts.extend([
                    ("--" + boundary + "\r\n").encode(),
                    b'Content-Disposition: form-data; name="document"; filename="hearing.ics"\r\n',
                    b"Content-Type: text/calendar; charset=utf-8\r\n\r\n",
                    value.encode("utf-8"), b"\r\n",
                ])
            else:
                parts.extend([
                    ("--" + boundary + "\r\n").encode(),
                    ('Content-Disposition: form-data; name="' + key + '"\r\n\r\n').encode(),
                    str(value).encode("utf-8"), b"\r\n",
                ])
        parts.append(("--" + boundary + "--\r\n").encode())
        body = b"".join(parts)
        content_type = "multipart/form-data; boundary=" + boundary
    else:
        body = json.dumps(fields, ensure_ascii=False).encode("utf-8")
        content_type = "application/json"
    req = urllib.request.Request(url, body, {"Content-Type": content_type}, method="POST")
    try:
        opener = urllib.request.build_opener(urllib.request.ProxyHandler({}), NoRedirect())
        with opener.open(req, timeout=15) as response:
            raw = response.read(1048577)
            status = response.status
    except urllib.error.HTTPError as error:
        status = error.code
        raw = error.read(1048577)
    if len(raw) > 1048576:
        return {"state": "unknown"}
    try:
        result = json.loads(raw)
    except (ValueError, UnicodeError):
        return {"state": "unknown"}
    if result.get("ok") is True and 200 <= status < 300:
        return {"state": "accepted", "result": result.get("result")}
    if result.get("ok") is False and 400 <= status < 500 and status != 408:
        return {"state": "rejected"}
    return {"state": "unknown"}


try:
    result = request(json.load(sys.stdin))
except Exception:
    # Сообщение исключения может содержать полный адрес с токеном.
    result = {"state": "unknown"}
json.dump(result, sys.stdout, ensure_ascii=False)

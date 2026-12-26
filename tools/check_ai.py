"""Встроенное заседание и варианты ответа без обращения к поставщикам."""
import json
from pathlib import Path
import subprocess
import sys
import tempfile

from demo_ai import model


def call(args, success=True):
    p = subprocess.run(args, capture_output=True, text=True, timeout=10)
    assert (p.returncode == 0) == success, p.stderr
    for private in ("fictional-key", "private-reply", "/secret-file"):
        assert private not in p.stderr + p.stdout
    if success:
        return json.loads(p.stdout)


def main(exe, server, root):
    file = root / "ai.json"
    key = root / "secret-file"
    key.write_text("fictional-key\n")
    default = dict(isolated=True, model="example", timeout_ms=250, key_file=str(key))

    def inspect(route, valid=True):
        file.write_text(json.dumps({"calendar": route}))
        result = call([exe, "ai-info", file], valid)
        if valid:
            assert result["обращений"] == 0
            return result["календарь"]

    for provider, name, suffix in [
        ("openai_chat", "OpenAI", "https://api.openai.com/v1/chat/completions"),
        ("openai_responses", "OpenAI", "https://api.openai.com/v1/responses"),
        ("anthropic", "Anthropic", "https://api.anthropic.com/v1/messages"),
        ("gemini", "Google", "https://generativelanguage.googleapis.com/v1beta/models/example:generateContent"),
    ]:
        route = dict(default, provider=provider, recipients=[name])
        assert inspect(route)["адрес"] == suffix
        inspect(dict(route, base=server.base), False)
        inspect(dict(route, recipients=["unknown"]), False)

    gateway = dict(default, provider="gateway", base=server.base, recipients=["Gateway", "Provider"])
    hermes = dict(default, provider="hermes", base=server.base, recipients=["Hermes", "Provider"])
    local = dict(default, provider="ollama", base=server.base, recipients=["Ollama"], offline=True)
    inspect(dict(hermes, recipients=["Hermes"]), False)
    inspect(dict(hermes, recipients=["Hermes", "Hermes"]), False)
    inspect(dict(hermes, base=server.base + "/p/other"), False)
    inspect(dict(local, offline=False), False)
    inspect(dict(local, model="demo:ClOud"), False)
    inspect(dict(hermes, isolated=False), False)
    inspect(dict(hermes, offline=True), False)
    for bad in ["http://outside.invalid", "http://key@127.0.0.1", server.base + "?secret"]:
        inspect(dict(local, base=bad), False)
    previous = inspect(hermes)["код"]
    inspect(dict(hermes, model="changed"))
    call([exe, "ai-test", file, previous], False)
    assert not server.calls
    token = inspect(hermes)["код"]
    key.unlink()
    for bad in (None, "", "bad key", "a" * 8193):
        if bad is not None:
            key.write_text(bad)
        report = call([exe, "ai-test", file, token])
        assert report["обращений"] == 0 and not server.calls
        assert report["источник"] == "Программа" and "20300130T080000Z" in report["файл"]
    key.write_text("fictional-key\n")

    for route, path in [
        (hermes, "/p/legalflow/v1/chat/completions"),
        (local, "/api/chat"),
        (dict(gateway, protocol="chat"), "/v1/chat/completions"),
        (dict(gateway, protocol="responses"), "/v1/responses"),
        (dict(gateway, protocol="anthropic"), "/v1/messages"),
        (dict(gateway, protocol="gemini"), "/v1beta/models/example:generateContent"),
    ]:
        token = inspect(route)["код"]
        for mode in ("ok", "error", "wrong", "extra", "redirect", "private", "large", "delay"):
            server.mode = mode
            before = len(server.calls)
            info = call([exe, "ai-test", file, token])
            assert info["обращений"] == 1 and len(server.calls) == before + 1
            link, headers, body = server.calls[-1]
            assert link == path and not body.get("tools")
            if path.startswith("/p/"):
                assert body["tools"] == [] and body["tool_choice"] == "none"
            fields = {k.lower(): v for k, v in headers.items()}
            if path == "/v1/messages":
                assert fields["x-api-key"] == "fictional-key" and "anthropic-version" in fields
            elif path.endswith(":generateContent"):
                assert fields["x-goog-api-key"] == "fictional-key"
            else:
                assert fields["authorization"] == "Bearer fictional-key"
            result = info["файл"].replace("\r\n ", "")
            assert "20300130T080000Z" in result and "VALARM" not in result
            assert result.count("BEGIN:VEVENT") == 1
            if mode == "ok":
                assert info["источник"] == "ИИ"
                assert info["вход"] == 42 and info["выход"] == 21
                assert result.index("DESCRIPTION:") < result.index("UID:")
            else:
                assert info["источник"] == "Программа"
                assert result.index("UID:") < result.index("DESCRIPTION:")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as tmp, model() as server:
        main(sys.argv[1], server, Path(tmp))

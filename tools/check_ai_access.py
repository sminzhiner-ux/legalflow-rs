"""Выбор между ИИ и программой до передачи данных."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

from demo_ai import model

FIRST = "romashka11.first.demo"
SECOND = "romashka11.other.demo"


def check(exe, path, server):
    folder = path / "private"
    folder.mkdir()
    config, policy, key = (folder / name for name in ("models", "access", "private-key"))
    key.write_text("fictional-secret")
    env = dict(os.environ, LEGALFLOW_AI_CONFIG=str(config), LEGALFLOW_AI_POLICY=str(policy))
    route = dict(isolated=True, model="legalflow", timeout_ms=500, base=server.base)
    cloud = dict(route, provider="hermes", recipients=["Hermes", "OpenAI"], key_file=str(key))
    offline = dict(route, provider="ollama", offline=True, recipients=["Ollama"])
    saved = dict(calendar=cloud, document=offline)
    config.write_text(json.dumps(saved))

    def info():
        return json.loads(subprocess.check_output([exe, "ai-info", config]))

    data = info()
    first = dict(proceeding=FIRST, no_cloud=False, notices=True,
                 originals={"except": ["b" * 64]},
                 calendar=data["календарь"]["код"], document=data["разбор"]["код"])
    second = dict(first, proceeding=SECOND, no_cloud=True)

    def authorize(*records):
        policy.write_text(json.dumps(records))

    def preview(name, *documents, ok=True):
        cmd = [exe, "ai-access", name, *documents]
        p = subprocess.run(cmd, text=True, capture_output=True, env=env, timeout=5)
        assert (p.returncode == 0) == ok, p.stderr
        for private in ("fictional-secret", "private-key", "a" * 64, "b" * 64, name):
            assert private not in p.stdout + p.stderr
        if ok:
            report = json.loads(p.stdout)
            assert report["обращений"] == 0 and not server.calls
            return tuple(report[k]["выбор"] for k in ("календарь", "разбор"))

    a, b = "a" * 64, "b" * 64
    deny = ("Программа", "Программа")
    both = ("ИИ", "ИИ")
    preview(FIRST, a, ok=False)
    authorize(first, second)
    assert preview(FIRST) == ("ИИ", "Программа")
    assert preview(FIRST, a) == both
    assert preview(FIRST, a, b) == deny
    assert preview(SECOND, a) == ("Программа", "ИИ")
    assert preview("romashka11.third.demo", a) == deny
    preview("Д-011/2030", a, ok=False)
    preview(FIRST, b.upper(), ok=False)
    authorize(first, dict(first, no_cloud=True))
    preview(FIRST, a, ok=False)
    authorize([SECOND, False, True, first["calendar"], None, {"except": []}])
    preview(SECOND, a, ok=False)
    policy.write_text(json.dumps([first]).replace('"no_cloud":', '"no_cloud": true, "no_cloud":'))
    preview(FIRST, a, ok=False)
    authorize(first)
    positional = ["hermes", "legalflow", str(key), server.base, None,
                  ["Hermes", "OpenAI"], True, False, 500]
    for invalid in [[cloud, offline], dict(saved, calendar=positional)]:
        config.write_text(json.dumps(invalid))
        preview(FIRST, a, ok=False)
    config.write_text(json.dumps(saved))
    authorize(dict(first, originals={"only": [a]}, notices=False))
    assert preview(FIRST) == deny
    assert preview(FIRST, a) == both
    assert preview(FIRST, b) == deny
    for change in [dict(base="https://changed.invalid"), dict(model="new"),
                   dict(recipients=["Hermes", "Other"])]:
        config.write_text(json.dumps(dict(saved, calendar=dict(cloud, **change))))
        assert preview(FIRST, a) == ("Программа", "ИИ")
    config.write_text(json.dumps(saved))
    authorize(dict(first, calendar=data["разбор"]["код"], document=None))
    assert preview(FIRST, a) == deny
    authorize(first)
    key.write_text("")
    assert preview(FIRST, a) == ("Программа", "ИИ")
    key.write_text("fictional-secret")
    outside = path / "separate"
    key.rename(outside)
    key.symlink_to(outside)
    assert preview(FIRST, a) == ("Программа", "ИИ")
    key.unlink()
    os.link(outside, key)
    assert preview(FIRST, a) == ("Программа", "ИИ")
    policy.rename(path / "elsewhere")
    policy.symlink_to(path / "elsewhere")
    preview(FIRST, a, ok=False)
    assert not server.calls


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as tmp, model() as server:
        check(sys.argv[1], Path(tmp), server)

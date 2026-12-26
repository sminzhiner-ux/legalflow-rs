"""Испытание службы с отдельным разрешением на вымышленное производство."""
import json
import os
from pathlib import Path
import subprocess

from demo_telegram import LINK


def settings(exe, root, server, *, timeout=3500, no_cloud=False, originals=None, document=False,
             document_timeout=None, connection="hermes"):
    private = root / "private"
    private.mkdir(exist_ok=True)
    config = private / "ai.json"
    policy = private / "permissions.json"
    key = private / "ai-key"
    key.write_text("fictional-key")
    route = dict(provider="hermes", recipients=["Hermes", "OpenAI"], model="legalflow",
                 isolated=True, timeout_ms=timeout, key_file=str(key), base=server.base)
    if connection == "ollama":
        route.update(provider="ollama", recipients=["Ollama"], offline=True)
    elif connection != "hermes":
        route.update(provider="gateway", recipients=["Gateway", "Provider"], protocol=connection)
    routes = {"calendar": route}
    if document:
        routes["document"] = dict(route, timeout_ms=document_timeout or timeout)
    config.write_text(json.dumps(routes))
    info = json.loads(subprocess.check_output([exe, "ai-info", config]))
    allowed = dict(proceeding=LINK.rsplit("/", 1)[1], calendar=info["календарь"]["код"],
                   no_cloud=no_cloud, notices=True, originals=originals or {"except": []})
    if document:
        allowed["document"] = info["разбор"]["код"]
    policy.write_text(json.dumps([allowed]))
    return dict(os.environ, LEGALFLOW_AI_CONFIG=str(config), LEGALFLOW_AI_POLICY=str(policy))


def report(exe, root):
    raw = subprocess.check_output([exe, "ai-report", "--db", root / "db"]).decode()
    for secret in ("Д-011", "Ромашка", "истец", "Учебный", "private-reply",
                   "fictional-key", "DTSTART", "VEVENT", "romashka11"):
        assert secret not in raw
    return json.loads(raw)

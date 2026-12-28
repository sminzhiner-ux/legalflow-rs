"""Договор с установленной службой NAS. Только временные файлы и имитация Telegram."""
import json
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "dsm" / "watch"))
import digest
import watch


class Pilot:
    def __init__(self, root):
        self.W = root
        (root / "rounds").mkdir()
        self.now = 1000
        self.scope = {str(i): {"number": f"Д-{i:03d}/2030"} for i in range(10, 15)}
        self.texts = []
        self.queue = {}
        self.owner = 123
        prior = root / "rounds" / "500"
        prior.mkdir()
        for uid in self.scope:
            self.save(prior / (uid + ".json"), self.data(uid, "ok"))
        self.save(root / "progress.json", {k: dict(last="500", success=500, attempt=500,
                                                   status="verified") for k in self.scope})

    def stamp(self):
        return self.now

    def ts(self, stamp):
        return str(stamp)

    def control(self):
        return dict(owner=self.owner, since=1, portfolio=self.scope)

    def read(self, path):
        return json.loads(path.read_text())

    def save(self, path, obj):
        path.write_text(json.dumps(obj))

    def verifybot(self):
        return self.owner

    def credentials(self):
        return "demo", self.owner

    def api(self, method, args):
        assert method == "sendMessage" and args["chat_id"] == 123 and args["protect_content"]
        self.texts.append(args["text"])
        return dict(chat=dict(type="private", id=123), message_id=len(self.texts))

    def emit(self, key, text):
        self.queue.setdefault(key, text)

    def ekey(self, e):
        return e["id"]

    def title(self, e):
        return e["title"]

    def url(self, uid):
        return "demo-" + uid

    def data(self, uid, status):
        return dict(status=status, number=self.scope[uid]["number"], link=self.url(uid),
                    checked=self.now, events=[dict(id="a", title="Назначение")], sections=1)


class Watch(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.m = Pilot(Path(tmp.name))
        self.hist = {"problems": {}}

    def folder(self, gaps, retry=False):
        m = self.m
        watch.begin(m, self.hist, 1000, m.now, retry)
        folder = m.W / "rounds" / str(m.now)
        folder.mkdir()
        plan = ["12", "14"] if retry else list(m.scope)
        m.save(folder / "plan.json", [[k, m.scope[k]["number"], ""] for k in plan])
        for uid in plan:
            record = m.data(uid, gaps.get(uid, "ok"))
            if uid == "11":
                record["events"].append(dict(id="b", title="Перенос"))
            m.save(folder / (uid + ".json"), record)
        return folder

    def complete(self, gaps, retry=False):
        folder = self.folder(gaps, retry)
        self.m.save(folder / "end.json", {"done": True})
        watch.finish(self.m, self.hist, 0)
        digest.deliver(self.m, self.hist)

    def restart(self):
        self.hist = self.m.read(self.m.W / "monitor.json")

    def first(self):
        self.complete({"12": "network", "14": "history"})
        self.restart()
        self.m.now = self.hist["gap_due"]

    def test_one_message_restart_and_recovery(self):
        self.first()
        m = self.m
        self.assertEqual(self.hist["gap_due"], 1900)
        self.assertEqual(len(m.texts), 1)
        self.assertIn("3 из 5", m.texts[0])
        self.assertIn("1900", m.texts[0])
        self.assertIn("Д-012/2030", m.texts[0])
        self.assertIn("Д-014/2030", m.texts[0])
        self.assertEqual(m.read(m.W / "progress.json")["12"]["success"], 500)
        digest.deliver(m, self.hist)
        with patch.object(digest, "edit", return_value=True) as edit:
            self.complete({}, retry=True)
            self.restart()
            digest.deliver(m, self.hist)
        edit.assert_called_once()
        self.assertEqual(edit.call_args.args[1:3], (123, 1))
        self.assertIn("5 из 5", edit.call_args.args[-1])
        self.assertNotIn("gap_due", self.hist)
        self.assertEqual(len(m.texts), 1)
        self.assertEqual(len(m.queue), 1)
        self.assertIn("Перенос", next(iter(m.queue.values())))

    def test_partial_and_missing_message(self):
        self.first()
        with patch.object(digest, "edit", return_value=False):
            self.complete({"12": "script"}, retry=True)
        self.restart()
        digest.deliver(self.m, self.hist)
        self.assertEqual(len(self.m.texts), 2)
        self.assertIn("Д-012/2030", self.m.texts[1])
        self.assertNotIn("Д-014/2030", self.m.texts[1])
        self.assertNotIn("gap_due", self.hist)

    def test_interrupted_before_review(self):
        folder = self.folder({"12": "history"})
        self.m.save(folder / "end.json", {"done": True})
        watch.collect(self.m, self.hist, folder)
        self.assertEqual(len(self.m.queue), 1)
        self.assertEqual(self.m.texts, [])
        self.restart()
        watch.finish(self.m, self.hist, -1)
        digest.deliver(self.m, self.hist)
        self.assertEqual(self.hist["returncode"], 0)
        self.assertEqual(len(self.m.texts), 1)
        self.assertEqual(len(self.m.queue), 1)

    def test_success_and_lost_page(self):
        self.complete({})
        self.assertFalse(self.m.texts)
        self.m.now += 10
        data = self.m.data("11", "ok")
        previous = self.m.read(self.m.W / "rounds/1000/11.json")
        self.assertEqual(watch.compare(self.m, "11", data["number"], data, previous),
                         ("missing", []))

    def test_manual_pause(self):
        self.m.save(self.m.W / "pause.json", {"manual": True})
        self.complete({"12": "network", "14": "pause"})
        self.assertNotIn("gap_due", self.hist)
        self.assertFalse(self.m.texts)
        self.assertEqual(sum(k.startswith("pause/") for k in self.m.queue), 1)

    def test_lost_send_receipt(self):
        with patch.object(self.m, "api", side_effect=TimeoutError) as send:
            with self.assertRaises(TimeoutError):
                self.first()
            self.restart()
            with self.assertRaises(RuntimeError):
                digest.deliver(self.m, self.hist)
            send.assert_called_once()

    def test_edit_timeout_cannot_create_duplicate(self):
        self.first()
        with patch.object(digest, "edit", side_effect=TimeoutError):
            with self.assertRaises(TimeoutError):
                self.complete({}, retry=True)
        self.restart()
        self.m.owner = 456
        with self.assertRaises(ValueError):
            digest.deliver(self.m, self.hist)
        self.assertEqual(len(self.m.texts), 1)

    def test_filter_before_sending(self):
        self.folder({"12": "network", "14": "script"})
        watch.finish(self.m, self.hist, 0)
        del self.m.scope["12"]
        digest.deliver(self.m, self.hist)
        self.assertNotIn("Д-012", self.m.texts[0])
        self.assertIn("Д-014", self.m.texts[0])

    def test_verified_edit_result(self):
        with patch.object(digest.http.client, "HTTPSConnection") as conn:
            res = conn.return_value.getresponse.return_value
            res.status = 400
            def error(reason):
                res.read.return_value = json.dumps(dict(ok=False, error_code=400,
                    description="Bad Request: " + reason)).encode()
                return digest.edit(self.m, 123, 1, "Учебный итог")
            self.assertTrue(error("message is not modified"))
            self.assertFalse(error("message to edit not found"))
            with self.assertRaises(RuntimeError):
                error("chat not found")
            res.status = 200
            res.read.return_value = b'{"ok":true,"result":{"chat":{"id":123,"type":"group"},"message_id":1}}'
            with self.assertRaises(ValueError):
                digest.edit(self.m, 123, 1, "Учебный итог")


if __name__ == "__main__":
    unittest.main()

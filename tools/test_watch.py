"""Договор с установленной службой NAS. Только временные файлы и имитация Telegram."""
import json
import datetime
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import Mock, patch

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
        return dict(owner=self.owner, since=1, portfolio=self.scope, bot_sha="demo")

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
        progress = m.read(m.W / "progress.json")
        plan = [k for k in m.scope if not retry or progress[k]["status"] != "verified"]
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
            with self.assertRaises(RuntimeError):
                self.first()
            self.restart()
            with self.assertRaises(RuntimeError):
                digest.deliver(self.m, self.hist)
            send.assert_called_once()

    def test_edit_timeout_cannot_create_duplicate(self):
        self.first()
        with patch.object(digest, "edit", side_effect=TimeoutError):
            with self.assertRaises(RuntimeError):
                self.complete({}, retry=True)
        self.restart()
        self.m.owner = 456
        with self.assertRaises(RuntimeError):
            digest.deliver(self.m, self.hist)
        self.assertEqual(len(self.m.texts), 1)

    def test_filter_before_sending(self):
        self.folder({"12": "network", "14": "script"})
        watch.finish(self.m, self.hist, 0)
        del self.m.scope["12"]
        digest.deliver(self.m, self.hist)
        self.assertNotIn("Д-012", self.m.texts[0])
        self.assertIn("Д-014", self.m.texts[0])

    def test_revocation_during_edit(self):
        self.first()
        def revoke(*args):
            del self.m.scope["12"]
            return False
        with patch.object(digest, "edit", side_effect=revoke):
            self.complete({"12": "network", "14": "history"}, retry=True)
        self.assertNotIn("Д-012", self.m.texts[-1])
        self.assertIn("Д-014", self.m.texts[-1])

    def test_owner_changed_during_edit(self):
        self.first()
        def rebind(*args):
            self.m.owner = 456
            return False
        with patch.object(digest, "edit", side_effect=rebind), self.assertRaises(RuntimeError):
            self.complete({}, retry=True)
        self.assertEqual(len(self.m.texts), 1)

    def test_interrupted_retry_with_pause(self):
        self.first()
        self.m.save(self.m.W / "pause.json", {"manual": True})
        with patch.object(digest, "edit", return_value=True) as edit:
            self.complete({"14": "pause"}, retry=True)
        body = edit.call_args.args[-1]
        self.assertIn("Подтвердите", body)
        self.assertIn("команду продолжить", body)
        self.assertNotIn("Д-012", body)
        self.assertIn("Д-014", body)
        self.assertNotIn("gap_due", self.hist)

    def test_uncertain_send_persists_across_full_rounds(self):
        with patch.object(self.m, "api", side_effect=TimeoutError), self.assertRaises(RuntimeError):
            self.first()
        self.restart()
        self.m.now += 2000
        with self.assertRaises(RuntimeError):
            self.complete({})
        self.restart()
        self.assertTrue(self.hist["unfinished"][0]["uncertain"])
        self.assertEqual(self.m.texts, [])

    def test_new_summary_first_then_one_old_per_tick(self):
        turns = [dict(pending=True, start=i) for i in range(3)]
        hist = dict(digest=turns[2], unfinished=turns[:2])
        with patch.object(digest, "transmit", side_effect=lambda m, h, t: t.update(pending=False)) as send:
            for expected in (2, 0, 1):
                digest.deliver(self.m, hist)
                send.assert_called_once_with(self.m, hist, turns[expected])
                send.reset_mock()

    def test_previous_edit_after_new_full_round(self):
        self.first()
        with patch.object(digest, "edit", side_effect=TimeoutError), self.assertRaises(RuntimeError):
            self.complete({"14": "history"}, retry=True)
        self.restart()
        self.m.now += 1000
        with patch.object(digest, "edit", return_value=True) as edit:
            self.complete({})
        self.assertEqual(edit.call_args.args[2], 1)
        self.assertIn("Д-014", edit.call_args.args[-1])
        self.assertNotIn("Д-012", edit.call_args.args[-1])
        self.assertEqual(self.hist["unfinished"], [])
        self.restart()
        self.assertEqual(self.hist["unfinished"], [])

    def test_move_and_changed_hearing(self):
        m = self.m
        def slot(order, day):
            return dict(id="first", order=order, fingerprint=str(order),
                        decision=dict(kind="scheduled", local=f"2030-01-{day}T11:00:00",
                                      room="зал 7", zone="Europe/Moscow"))
        folder = self.folder({"12": "network"})
        for uid in ("11", "14"):
            old = m.data(uid, "ok")
            old["events"][0]["hearing"] = slot(1, 28)
            m.save(m.W / "rounds/500" / (uid + ".json"), old)
            if uid == "11":
                old["events"].append(dict(id="b", title="Определение о переносе", hearing=slot(2, 30)))
            else:
                old["events"][0]["hearing"] = slot(2, 30)
            m.save(folder / (uid + ".json"), old)
        watch.collect(m, self.hist, folder)
        self.assertEqual(len(m.queue), 2)
        move = next(t for t in m.queue.values() if "Д-011" in t)
        for detail in ("28.01.2030", "30.01.2030", "11:00", "зал 7", "Определение"):
            self.assertIn(detail, move)
        self.assertTrue(any("Д-014" in t and "Сверьте дату" in t for t in m.queue.values()))
        self.assertEqual(m.read(m.W / "progress.json")["14"]["last"], "500")

    def resume_tick(self):
        m = self.m
        m.lock = lambda name: True
        m.slot = lambda now: (1000, 5000)
        m.checksvc = m.flush = lambda: None
        m.msk = lambda: datetime.datetime(2030, 1, 15)
        m.__file__, m.collector = "demo.py", "reader.py"
        with patch.object(watch, "start_process", return_value=Mock()) as start, \
                patch.object(watch.time, "sleep", side_effect=StopIteration), \
                self.assertRaises(StopIteration):
            watch.run(m, digest)
        self.restart()
        return [c.args for c in start.call_args_list if c.args[0] == m.collector]

    def test_restart_after_intent_before_plan(self):
        self.first()
        watch.begin(self.m, self.hist, 1000, self.m.now, True)
        self.assertEqual(self.resume_tick(), [("reader.py", "gaps")])
        self.assertEqual(self.hist["digest"]["message"], 1)

    def test_immediate_retry_after_late_restart(self):
        folder = self.folder({"12": "network", "14": "script"})
        self.m.save(folder / "end.json", {"when": self.m.now})
        self.m.now += 1200
        self.assertEqual(self.resume_tick(), [("reader.py", "gaps")])

    def test_missing_results_after_crash(self):
        folder = self.folder({})
        for uid in ("12", "14"):
            (folder / (uid + ".json")).unlink()
        self.assertEqual(self.resume_tick(), [])
        self.m.now = self.hist["gap_due"]
        plan = self.m.read(self.folder({}, retry=True) / "plan.json")
        self.assertEqual([uid for uid, _, _ in plan], ["12", "14"])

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

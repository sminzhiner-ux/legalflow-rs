"""Искусственные примеры в формате cargo metadata. Рабочие манифесты не меняются."""

import unittest
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch

import check_architecture as check


class Boundaries(unittest.TestCase):
    def setUp(self):
        self.root = Path.cwd()
        self.policy = {
            "hearings": dict(path="rules", layer="domain", local=[], external=[]),
            "telegram": dict(path="bot", layer="adapter", local=["hearings"], external=[]),
        }
        self.rules = self.package("hearings")
        self.bot = self.package("telegram")
        self.bot["dependencies"].append(self.link("hearings"))
        self.meta = dict(workspace_root=str(self.root), workspace_members=["hearings", "telegram"],
                         packages=[self.rules, self.bot])

    def package(self, name):
        manifest = self.root / self.policy[name]["path"] / "Cargo.toml"
        return dict(id=name, name=name, manifest_path=str(manifest), dependencies=[])

    def link(self, name):
        return dict(name=name, path=str(self.root / self.policy[name]["path"]), source=None)

    def errors(self):
        return "\n".join(check.dependency_errors(self.meta, self.policy))

    def test_allowed(self):
        self.assertEqual(self.errors(), "")

    def test_domain_cannot_use_adapter_even_if_listed(self):
        self.bot["dependencies"].clear()
        self.policy["telegram"]["local"].clear()
        self.rules["dependencies"].append(self.link("telegram"))
        self.policy["hearings"]["local"].append("telegram")
        self.assertIn("hearings -> telegram нарушает направление", self.errors())

    def test_cycle_even_inside_one_layer(self):
        self.policy["telegram"]["layer"] = "domain"
        self.rules["dependencies"].append(self.link("telegram"))
        self.policy["hearings"]["local"].append("telegram")
        self.assertIn("Циклическая зависимость", self.errors())

    def test_new_external_by_real_name(self):
        for kind in (None, "build", "dev"):
            with self.subTest(kind=kind):
                self.rules["dependencies"] = [
                    dict(name="teloxide", rename="utils", kind=kind, optional=True,
                         target="cfg(windows)", source=check.CRATES_IO)
                ]
                self.assertIn("hearings -> teloxide отсутствует", self.errors())

    def test_other_source_and_outside_path(self):
        self.policy["hearings"]["external"] = ["chrono"]
        self.rules["dependencies"] = [dict(name="chrono", source="git+file:///example")]
        self.assertIn("недопустимый источник", self.errors())
        self.bot["dependencies"][0]["path"] = str(self.root / "other")
        self.assertIn("за пределы", self.errors())

    def test_missing_registration_and_stale_permission(self):
        del self.policy["telegram"]
        self.policy["hearings"]["external"].append("chrono")
        self.assertIn("telegram не зарегистрирован", self.errors())
        self.assertIn("chrono больше не используется", self.errors())

    def test_moved_package(self):
        self.policy["hearings"]["path"] = "other"
        self.assertIn("hearings должен располагаться", self.errors())


class Size(unittest.TestCase):
    def test_thresholds(self):
        self.assertIsNone(check.size_advice(300))
        levels = [check.size_advice(n) for n in (301, 501, 801)]
        self.assertTrue(all(levels))
        self.assertEqual(len(set(levels)), 3)
        self.assertEqual(check.size_advice(500), levels[0])
        self.assertEqual(check.size_advice(800), levels[1])

    def test_src_only_and_generated_excluded(self):
        with TemporaryDirectory() as directory, patch.object(check, "ROOT", Path(directory)):
            for name in ("src/lib.rs", "src/generated.rs", "tests/example.rs"):
                path = Path(directory) / "module" / name
                path.parent.mkdir(exist_ok=True, parents=True)
                marker = "// @generated\n" if name == "src/generated.rs" else ""
                path.write_text(marker + "fn f() {}\n" * 801, encoding="utf-8")
            warnings = list(check.size_warnings({"demo": {"path": "module"}}))
            self.assertEqual(len(warnings), 1)
            self.assertIn("src/lib.rs", warnings[0])

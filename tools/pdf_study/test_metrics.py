from datetime import date, time
import unittest

from extract import Finding
from metrics import count, summarize
from reference import Audit, Target
from corpus import Copy


class Scoring(unittest.TestCase):
    day = date(2030, 1, 30)
    expected = Target("set", 1, day, time(11))
    good = Finding("set", 1, "Дата", day, time(11))
    check = Finding("set", 1, "Дата", reason="Сверка")
    pages = ("Дата", "Уточнение")

    def test_exact_first_and_no_double_credit(self):
        other = Target("set", 1, self.day, time(10))
        row = count([other, self.expected], [self.good, self.good], self.pages)["set"]
        self.assertEqual((row["correct"], row["missed"], row["extra"], row["wrong_time"]),
                         (1, 1, 1, 1))

    def test_one_check_cannot_cover_two_missing_events(self):
        row = count([self.expected] * 2, [self.check], self.pages)["set"]
        self.assertEqual((row["referred"], row["missed"], row["correct"]), (1, 1, 0))

    def test_date_and_page_errors_are_also_misses(self):
        shifted = Finding("set", 2, "Уточнение", date(2030, 1, 31), time(11))
        row = count([self.expected], [shifted], self.pages)["set"]
        self.assertEqual((row["wrong_day"], row["wrong_page"], row["wrong_time"]), (1, 1, 0))
        self.assertEqual((row["correct"], row["missed"], row["extra"]), (0, 1, 1))
        with self.assertRaises(ValueError):
            count([], [self.good], ("Другой текст",))

    def test_wrong_kind_counts_on_both_sides(self):
        move = Finding("move", 1, "Дата", self.day, time(11))
        result = count([self.expected], [move], self.pages)
        self.assertEqual((result["set"]["missed"], result["move"]["extra"]), (1, 1))

    def test_partial_adds_known_targets_only_to_extended_recall(self):
        doc = Copy("a", "x", "a", 2, self.pages, ())
        audit = {"a": Audit((self.expected,), 1, 1, "partial")}
        report, totals = summarize([[doc]], audit, {"a": [self.good, self.good]})
        row = report["set"]
        self.assertEqual((row["partial_correct"], row["partial_expected"]), (1, 1))
        self.assertEqual((row["correct"], row["extra"], row["expected"]), (0, 0, 0))
        self.assertEqual(totals["outside_automatic_set"], 2)

    def test_negative_exclusion_and_repeat(self):
        docs = [Copy(k, "x", k, 2, self.pages, ()) for k in "abcd"]
        audited = {k: Audit((self.expected,), 1, 1, None) for k in "ab"}
        audited.update(c=Audit((), 0, 0, "uncertain"), d=Audit((), 0, 0, None))
        answers = {k: [self.good] for k in "abcd"}
        report, totals = summarize([docs[:2], [docs[2]], [docs[3]]], audited, answers)
        self.assertEqual((report["set"]["correct"], report["set"]["extra"]), (1, 1))
        self.assertEqual((totals["copies"], totals["outside_automatic_set"], totals["negative"]),
                         (1, 1, 1))

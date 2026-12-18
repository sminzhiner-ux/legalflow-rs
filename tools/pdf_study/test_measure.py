"""Подсчёт по размеченным распоряжениям, включая контроль места сверки."""

from contextlib import redirect_stderr, redirect_stdout
from datetime import date, time
from io import StringIO
import json
import sys
import unittest
from unittest.mock import patch

import compare

from extract import Finding
from measure import CONDITION, assess, summarize


DAY = date(2030, 1, 30)
AT = time(16)
ONE = "Назначить заседание на 30 января 2030 года в 16:00."
TWO = "Назначить второе заседание на 31 января 2030 года в 16:00."
IF = "Если дело готово, заседание состоится в 16:10."
FLAG = "Несколько указаний времени"
PAGES = (ONE + " " + TWO + " " + IF,)
LABEL = dict(action="set", day="2030-01-30", at="16:00", anchor=ONE, page=1,
             room="3.02", previous="", zone="МСК+1")
OTHER = dict(LABEL, anchor=TWO, day="2030-01-31")
POSSIBLE = dict(LABEL, action="conditional", kind="set", at="16:10", anchor=IF)
YES = Finding("set", 1, ONE, DAY, AT, zone="МСК+1", room="3.02")
DOUBT = Finding("set", 1, ONE, reason=FLAG)


def document(*labels, case=1):
    return dict(case=case, pages=1, labels=labels)


class Measure(unittest.TestCase):
    def test_same_page_wrong_order_and_no_reuse(self):
        self.assertEqual(assess([OTHER], [DOUBT], PAGES)["outcome"], ["missed"])
        result = assess([OTHER, LABEL], [DOUBT, YES, YES], PAGES)
        self.assertEqual(result["outcome"], ["missed", "correct"])
        self.assertEqual([c["state"] for c in result["claims"]],
                         ["unrelated", "correct", "extra"])
        self.assertEqual(assess([LABEL, LABEL], [DOUBT], PAGES)["outcome"],
                         ["referred", "missed"])
        self.assertEqual(assess([LABEL], [DOUBT], (ONE + " " + ONE,))["outcome"], ["missed"])

    def test_condition_does_not_explain_a_silent_miss(self):
        signal = Finding("set", 1, IF, reason=CONDITION)
        result = assess([LABEL, POSSIBLE], [signal], PAGES)
        self.assertEqual(result["outcome"], ["missed", "conditional"])
        self.assertEqual(assess([LABEL], [Finding("set", 1, ONE, reason=CONDITION)],
                                PAGES)["outcome"], ["missed"])
        wrong = Finding("set", 1, IF, DAY, time(16, 10))
        claims = assess([POSSIBLE], [wrong], PAGES)
        self.assertEqual(claims["claims"][0]["state"], "extra")
        self.assertEqual(claims["outcome"], ["missed"])

    def test_wrong_time_and_cancel_without_time(self):
        wrong = Finding("set", 1, ONE, DAY, time(17))
        record = assess([LABEL], [wrong], PAGES)
        summary = summarize([document(LABEL)], [record])
        self.assertEqual((summary["totals"]["missed"], summary["totals"]["extra"]), (1, 1))
        note = "Отменить заседание 30 января 2030 года."
        cancelled = Finding("cancel", 1, note, DAY)
        label = dict(LABEL, action="cancel", at="", anchor=note)
        self.assertEqual(assess([label], [cancelled], (note,))["outcome"], ["correct"])

    def test_first_phrase_can_be_the_marked_warning(self):
        before = "Суд объявил перерыв."
        after = "Заседание будет продолжено 30.01.2030 в 16:00."
        label = dict(LABEL, action="break", anchor=before + " " + after, signal=before)
        check = Finding("break", 1, before, reason=FLAG)
        pages = (before + " " + after,)
        self.assertEqual(assess([label], [check], pages)["outcome"], ["referred"])
        wrong = Finding("break", 1, before, DAY, AT)
        self.assertEqual(assess([label], [wrong], pages)["outcome"], ["missed"])

    def test_other_break_on_the_same_page(self):
        past = "Объявлен перерыв до 12:00."
        new = "После перерыва заседание будет продолжено 30.01.2030 в 16:00."
        label = dict(LABEL, action="break", anchor=new, signal="Объявлен перерыв")
        check = Finding("break", 1, past, reason=FLAG)
        record = assess([label], [check], (past + " " + new,))
        self.assertEqual(record["outcome"], ["missed"])
        self.assertEqual(record["claims"][0]["state"], "unrelated")

    def test_incomplete_reference_does_not_abort_or_reward_a_guessed_time(self):
        no_minutes = dict(LABEL, at="")
        no_year = dict(LABEL, day="")
        for row in (no_minutes, no_year):
            result = assess([row], [YES], PAGES)
            self.assertEqual(result["outcome"], ["missed"])
            self.assertEqual(result["claims"][0]["state"], "extra")
            self.assertEqual(assess([row], [DOUBT], PAGES)["outcome"], ["referred"])

    def test_second_fragment_is_verified_and_kept_private(self):
        beginning = "Назначить заседание на 30 января 2030 года в"
        ending = "16:00 в зале № 301."
        label = dict(LABEL, anchor=beginning)
        pages = (beginning, "2\n" + ending)
        fact = Finding("set", 1, beginning, DAY, AT, continuation=ending)
        record = assess([label], [fact], pages)
        self.assertEqual(record["outcome"], ["correct"])
        self.assertEqual(record["claims"][0]["continuation"]["page"], 2)
        for value in ("16:00", "зале", "января"):
            self.assertNotIn(value, json.dumps(record, ensure_ascii=False))
        for bad in ((beginning,), (beginning, "Отзыв поступил.")):
            with self.assertRaises(ValueError):
                assess([label], [fact], bad)

    def test_secondary_reader_can_report_incomplete_manual_time(self):
        for label in (dict(LABEL, day=""), dict(LABEL, at="")):
            self.assertEqual(compare.reference_status(PAGES, PAGES, [label]), "incomplete")
        self.assertEqual(compare.reference_status((), (), [LABEL]), "read")

    def test_read_failure_load_and_fields(self):
        wrong = Finding("set", 1, ONE, DAY, AT, zone="Москва", previous=DAY)
        rows = [document(LABEL), document(LABEL), document(case=2), document(LABEL)]
        records = [assess([LABEL], [], ()), assess([LABEL], [wrong], PAGES),
                   assess([], [DOUBT, DOUBT], PAGES), assess([LABEL], [DOUBT], PAGES)]
        result = summarize(rows, records)
        totals = result["totals"]
        self.assertEqual((totals["acts"], totals["cases"], totals["positive_cases"]), (4, 2, 1))
        self.assertEqual((totals["expected"], totals["missed"], totals["correct"],
                          totals["referred"]), (3, 1, 1, 1))
        self.assertEqual((totals["open"], totals["needless"], totals["open_or_error"]), (3, 1, 4))
        self.assertEqual(result["reasons"], {FLAG: 3})
        self.assertEqual(result["fields"]["room"]["missing"], 1)
        self.assertEqual(result["fields"]["zone"]["wrong"], 1)
        self.assertEqual(result["fields"]["previous"]["wrong"], 1)
        self.assertEqual(result["fields"]["zone"]["not_matched"], 2)

    def test_comparison_failure_keeps_source_private(self):
        output = StringIO()
        with (patch.dict(sys.modules, original=compare), patch.object(sys, "argv", ["compare.py"]),
              patch.object(compare, "ZipFile", side_effect=ValueError(ONE)),
              redirect_stdout(output), redirect_stderr(output)):
            self.assertEqual(compare.run(), 1)
        self.assertNotIn(ONE, output.getvalue())
        self.assertIn("compare.py", output.getvalue())

    def test_quotes_do_not_leave_the_reader(self):
        with self.assertRaises(ValueError):
            assess([LABEL], [YES], ("Другой текст",))
        with self.assertRaises(ValueError):
            assess([LABEL], [Finding("set", 1, ONE, reason=ONE)], PAGES)
        record = assess([LABEL], [YES], PAGES)
        result = json.dumps([record, summarize([document(LABEL)], [record])], ensure_ascii=False)
        for value in (ONE, "января", "2030", "16:00", "МСК", "3.02"):
            self.assertNotIn(value, result)

    def test_fragmented_column_does_not_change_the_score(self):
        row = "Назначить заседание на 30 января 2030 года в\nД-011/2030 долг 16:00."
        for hour, expected in ((16, [0]), (17, [])):
            event = Finding("set", 1, row, DAY, time(hour))
            record = assess([LABEL], [event], (row,))
            self.assertEqual(record["outcome"], ["missed"])
            self.assertEqual(record["claims"][0]["state"], "extra")
            self.assertEqual(compare.unlinked([LABEL], [event], record), expected)
            self.assertNotIn("2030", str(record))
            self.assertNotIn("долг", str(record))

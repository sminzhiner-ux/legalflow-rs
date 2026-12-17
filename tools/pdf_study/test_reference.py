import unittest
from datetime import date, time

from corpus import Copy, groups, split
from reader import read_pdf
from reference import Target, read_again, verify
from test_example import ORDER, pdf, romashka


class AuditTest(unittest.TestCase):
    def test_romashka(self):
        data = romashka()
        result = verify(read_pdf(data), read_again(data), [])
        self.assertIsNone(result.exclusion)
        self.assertEqual(result.events, (Target("move", 2, date(2030, 1, 30), time(11)),))

    def test_unmarked_positive_and_negative(self):
        data = pdf("ООО «Ромашка» просит отложить заседание на 5 февраля 2030 г.",
                   "О П Р Е Д Е Л И Л:\n" + ORDER)
        record = verify(read_pdf(data), read_again(data), [])
        self.assertIsNone(record.exclusion)
        self.assertEqual(record.events, (Target("move", 2, date(2030, 1, 30), time(11)),))
        negative = pdf("РЕШИЛ:\nВзыскать 100 рублей.")
        record = verify(read_pdf(negative), read_again(negative), [])
        self.assertEqual((record.events, record.exclusion), ((), None))

    def test_label_alone_does_not_prove_a_directive(self):
        label = {"Страница": "1", "Местная дата и время": "2030-01-30T11:00"}
        text = ("Ответчик просит 30.01.2030 в 11:00.\nОПРЕДЕЛИЛ:\nОтказать.",)
        result = verify(text, text, [label])
        self.assertEqual((result.checked, result.supported, result.exclusion),
                         (1, 0, "label_context"))
        self.assertEqual(verify(text, ("Нет даты.",), [label]).exclusion, "label_evidence")
        self.assertEqual(verify((), text, [label]).exclusion, "read")
        self.assertEqual(verify(text, (), [label]).exclusion, "second_reader")

    def test_same_case_and_transitive_copies(self):
        a = Copy("a", "one", "1", 1, ("Первый",), ({"Группа акта": "g"},))
        b = Copy("b", "one", "2", 1, ("Второй",), ())
        c = Copy("c", "one", "3", 1, ("Вто рой",), ({"Группа акта": "g"},))
        d = Copy("d", "two", "4", 1, ("Четвёртый",), ())
        self.assertEqual(groups([a, b, c]), [[a, b, c]])
        self.assertEqual(split([a, b, c, d]), {"control": [a, b, c], "dev": [d]})
        with self.assertRaises(ValueError):
            groups([a, Copy("e", "two", "5", 1, ("Первый",), ())])

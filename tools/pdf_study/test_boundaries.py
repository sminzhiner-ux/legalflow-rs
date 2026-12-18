"""Не переносить реквизиты между разными заседаниями или условиями."""

from datetime import date, time
import unittest

from extract import recognize
from reader import read_pdf
from test_example import pdf


ORDER = "ОПРЕДЕЛИЛ:\n"
SET = "Назначить судебное заседание на 30.01.2030 в 16:00"
BREAK = "Объявить перерыв в судебном заседании"
OLD = date(2030, 1, 28)
NEW = date(2030, 1, 30)


class Boundaries(unittest.TestCase):
    def results(self, *pages):
        texts = read_pdf(pdf(*pages))
        self.assertEqual(len(texts), len(pages))
        for dictionary in (False, True):
            with self.subTest(dictionary=dictionary):
                answers = recognize(texts, dictionary=dictionary)
                for a in answers:
                    self.assertIn(a.quote, texts[a.page - 1])
                    if a.continuation:
                        self.assertIn(a.continuation, texts[a.page])
                    if a.reason:
                        self.assertEqual((a.day, a.at, a.previous, a.zone, a.room), (None,) * 5)
                yield answers

    def test_original_time_before_date_is_not_a_new_hearing(self):
        for phrase in ("назначенное на 12:00 28.01.2030", "с 12 часов 00 минут 28.01.2030"):
            left = ORDER + "Перенести заседание, " + phrase
            for events in self.results(left + "."):
                e, = events
                self.assertEqual(e.kind, "move")
                self.assertTrue(e.reason)
            for events in self.results(left + ", на 30.01.2030 в 16:00."):
                e, = events
                self.assertEqual((e.previous, e.day, e.at), (OLD, NEW, time(16)))

    def test_not_a_continuation_of_the_same_dispute(self):
        for subject in ("по жалобе № 2", "по иному спору", "по делу № Д-012/2030",
                        "по заявлению ответчика"):
            for events in self.results(ORDER + BREAK + " по заявлению № 1.\n"
                                       "Заседание " + subject + " будет продолжено 30.01.2030 в 16:00."):
                self.assertTrue(events[0].reason)
                self.assertNotIn("16:00", events[0].quote)
                self.assertFalse(any(e.day for e in events))

    def test_different_claimants_without_identifiers(self):
        for events in self.results("По заявлению истца в судебном заседании 28.01.2030 заслушаны свидетели.",
                                   ORDER + "По заявлению ответчика объявить перерыв в заседании\n"
                                   "до 30.01.2030 в 16:00."):
            e, = events
            self.assertEqual((e.previous, e.day, e.at), (None, NEW, time(16)))

    def test_no_time_from_a_different_document_or_debate(self):
        for following in ("Д-012/2030\n16:00 в зале 5.", "16:00 по жалобе № 2."):
            for events in self.results("Дело № Д-011/2030\n" + ORDER +
                                       "Назначить заседание по заявлению № 1 на 30.01.2030 в",
                                       following):
                e, = events
                self.assertTrue(e.reason)
                self.assertIsNone(e.continuation)

    def test_source_is_not_the_date_of_a_different_order(self):
        for events in self.results(ORDER + BREAK + " в связи с определением\n"
                                   "от 20.01.2030 до 30.01.2030 в 16:00."):
            e, = events
            self.assertEqual((e.previous, e.day, e.at), (None, NEW, time(16)))

    def test_no_postponement_of_the_written_decision(self):
        for events in self.results("Изготовление полного текста решения отложено\n"
                                   "на 30.01.2030 в 16:00, протокольно."):
            self.assertEqual(events, [])

    def test_break_after_moscow_before_offset(self):
        for first, last in (("МСК", "+1"), ("МСК +", "1"), ("МСК", "плюс 1 час")):
            for events in self.results(ORDER + SET + " (" + first, last + ") в зале 3.02."):
                e, = events
                self.assertEqual((e.day, e.at, e.zone, e.room), (NEW, time(16), "МСК+1", "3.02"))
                self.assertTrue(e.continuation)
        for events in self.results(ORDER + SET + " (МСК", "3. Отзыв направить истцу."):
            e, = events
            self.assertTrue(e.reason)

    def test_condition_over_page_break(self):
        for events in self.results(ORDER + SET + ",", "если стороны не представят мировое соглашение."):
            e, = events
            self.assertIn("услови", e.reason)
            self.assertIn("если", e.continuation)
        for events in self.results(ORDER + SET + ".", "3. Если стороны не явятся, сообщить об этом."):
            e, = events
            self.assertEqual((e.day, e.at), (NEW, time(16)))
            self.assertIsNone(e.continuation)

    def test_correction_context_until_first_substitution(self):
        for sep in ("Вместо ", "Вместо: "):
            for events in self.results("УСТАНОВИЛ:\nДопущена опечатка в дате судебного заседания.\n"
                                       + ORDER + "Исправить опечатку в определении от 27.01.2030.\n"
                                       + sep + "«28.01.2030 в 10:00» следует читать «30.01.2030 в 16:00»."):
                e, = events
                self.assertEqual((e.kind, e.previous, e.day, e.at), ("move", OLD, NEW, time(16)))
                self.assertIn("Вместо", e.quote)

    def test_no_date_from_a_different_correction(self):
        text = ("УСТАНОВИЛ:\nДопущена опечатка в дате судебного заседания.\n"
                + ORDER + "Исправить ошибку в дате договора.\n"
                "Вместо «28.01.2030 в 10:00» читать «30.01.2030 в 16:00».")
        for events in self.results(text):
            self.assertEqual(events, [])

"""Приёмочные ситуации. Оба варианта получают страницы одних и тех же PDF."""

from datetime import date, time
import unittest

from extract import recognize
from reader import read_pdf
from test_example import pdf


def hearing(kind, day, hour, minute=0):
    return (kind, date(2030, 1, day), time(hour, minute))


class Orders(unittest.TestCase):
    def check(self, body, *expected, cause=None, heading="ОПРЕДЕЛИЛ:"):
        pages = read_pdf(pdf(heading + "\n" + body))
        self.assertEqual(len(pages), 1)
        for dictionary in (False, True):
            with self.subTest(dictionary=dictionary):
                events = recognize(pages, dictionary=dictionary)
                for e in events:
                    self.assertEqual(e.page, 1)
                    self.assertIn(e.quote, pages[0])
                if cause:
                    event, = events
                    self.assertIn(cause, event.reason)
                    self.assertEqual((event.day, event.at, event.previous), (None, None, None))
                else:
                    self.assertEqual([(e.kind, e.day, e.at) for e in events], list(expected))
                    self.assertFalse(any(e.reason for e in events))

    def test_refusal(self):
        self.check("В просьбе отложить заседание на 05.02.2030 в 15:00 отказать.")
        self.check("Ходатайство перенести заседание на 05.02.2030 в 15:00\n"
                   "оставить без удовлетворения.")

    def test_past(self):
        self.check("Ранее заседание было назначено на 28.01.2030 в 11:00.\n"
                   "Ответчик просит перенести заседание на 5 февраля 2030 года в 15:00.",
                   heading="УСТАНОВИЛ:")

    def test_two(self):
        self.check("1. Назначить предварительное судебное заседание на 28.01.2030 в 09:45.\n"
                   "2. Назначить судебное разбирательство на «30» января 2030 г. в 11 час. 00 мин.",
                   hearing("set", 28, 9, 45), hearing("set", 30, 11), heading="О П Р Е Д Е Л И Л :")

    def test_cancel(self):
        self.check("Отменить ранее назначенное на 28.01.2030 в 10:00 судебное заседание.",
                   hearing("cancel", 28, 10))
        self.check("Судебное заседание 28.01.2030 отменить.",
                   ("cancel", date(2030, 1, 28), None))

    def test_cancel_another_act(self):
        self.check("Отменить определение о назначении заседания на 28.01.2030 в 11:00.")

    def test_break(self):
        self.check("Объявить в судебном заседании перерыв до 29 января 2030 года\n"
                   "до 14 часов 30 минут.", hearing("break", 29, 14, 30))

    def test_time_conflict(self):
        self.check("Назначить заседание на 28.01.2030 в 11:00 или 12:00.",
                   cause="Несколько указаний времени")

    def test_date_conflict(self):
        self.check("Отложить судебное заседание на 29.01.2030 или 30.01.2030 в 10:00.",
                   cause="Несколько возможных дат")

    def test_no_midnight_or_fictitious_day(self):
        self.check("Назначить заседание на 28 января 2030 года.", cause="время")
        self.check("Назначить заседание на 31 февраля 2030 г. в 12:00.", cause="Невозможная")
        self.check("Назначить заседание на 28.01.2030 в 25:00.", cause="Невозможная")
        self.check("Отменить судебное заседание.", cause="полная дата")

    def test_break_does_not_invent_day(self):
        self.check("Объявить перерыв до 15:00.", cause="полная дата")

    def test_current_day_is_unknown(self):
        self.check("Перенести судебное заседание с 28.01.2030 в 10:00.",
                   cause="новая дата")

    def test_dictionary_adds_word_forms_without_inventing_a_zone(self):
        pages = read_pdf(pdf("ОПРЕДЕЛИЛ:\nСлушание перенесено на 30 января 2030 года в 11:00."))
        self.assertEqual(recognize(pages, dictionary=False), [])
        event, = recognize(pages, dictionary=True)
        self.assertEqual((event.kind, event.day, event.at), hearing("move", 30, 11))
        self.assertIsNone(event.previous)
        self.assertIsNone(event.zone)

    def test_read_error_is_not_an_empty_result(self):
        self.assertEqual(read_pdf(b"broken"), ())
        self.assertEqual(read_pdf(pdf("Текст.", "")), ())

"""Распоряжения для № 25. Обе версии словаря видят только страницы вымышленного акта."""

from datetime import date, time
from pathlib import Path
import unittest

from demo import demo
from extract import recognize
from reader import read_pdf
from test_example import pdf


DAY = date(2030, 1, 30)
OLD = date(2030, 1, 28)
CLOCK = time(16)
ORDER = "ОПРЕДЕЛИЛ:\n"
FIRST = "Объявить перерыв в судебном заседании."
SECOND = "Судебное заседание будет продолжено 30 января 2030 года в 16:00 (МСК+1) в зале 3.02."


class Continuation(unittest.TestCase):
    def answers(self, *texts):
        pages = read_pdf(pdf(*texts))
        self.assertEqual(len(pages), len(texts))
        for dictionary in (False, True):
            events = recognize(pages, dictionary=dictionary)
            for f in events:
                self.assertIn(f.quote, pages[f.page - 1])
                if f.reason:
                    self.assertEqual((f.day, f.at, f.previous), (None, None, None))
            yield events

    def fact(self, body, kind, *, heading=ORDER, at=CLOCK, **fields):
        for events in self.answers(heading + body):
            self.assertEqual(len(events), 1)
            e = events[0]
            self.assertEqual((e.kind, e.page, e.day, e.at, e.reason), (kind, 1, DAY, at, None))
            for field, value in fields.items():
                self.assertEqual(getattr(e, field), value, field)

    def warning(self, body, kind, clue):
        for events in self.answers(ORDER + body):
            self.assertEqual(len(events), 1)
            self.assertEqual(events[0].kind, kind)
            self.assertTrue(events[0].reason)
            self.assertIn(clue, " ".join(events[0].quote.split()))

    def test_romashka(self):
        for events in self.answers("Д-011/2030. ООО «Ромашка».", ORDER + FIRST + "\n" + SECOND):
            self.assertEqual(len(events), 1)
            e = events[0]
            self.assertEqual((e.kind, e.page, e.day, e.at, e.reason), ("break", 2, DAY, CLOCK, None))
            self.assertEqual((e.zone, e.room), ("МСК+1", "3.02"))
            self.assertEqual(" ".join(e.quote.split()), FIRST + " " + SECOND)

    def test_published_example(self):
        pages = read_pdf(Path("/recess.pdf").read_bytes())
        self.assertEqual(len(pages), 2)
        self.assertEqual(pages, read_pdf(demo(recess=True)))
        self.assertIn("Д-011/2030", pages[0])
        for dictionary in (False, True):
            event, = recognize(pages, dictionary=dictionary)
            self.assertEqual((event.kind, event.page, event.day, event.at, event.zone, event.room),
                             ("break", 2, DAY, CLOCK, "МСК+1", "3.02"))
            self.assertIn(event.quote, pages[1])
            self.assertEqual(" ".join(event.quote.split()), FIRST + " " + SECOND)

    def test_no_guess_between_continuations(self):
        self.warning(FIRST + "\nЗаседание будет продолжено 30.01.2030 в 16:00 или 17:00.",
                     "break", "или 17:00")

    def test_other_scheduling_is_not_the_end_of_the_break(self):
        for events in self.answers(ORDER + FIRST + "\nНазначить иное заседание на 30.01.2030 в 16:00."):
            self.assertEqual([e.kind for e in events], ["break", "set"])
            self.assertTrue(events[0].reason)
            self.assertNotIn("30.01.2030", events[0].quote)
            self.assertEqual((events[1].day, events[1].at), (DAY, CLOCK))

    def test_protocol_forms(self):
        start = "В судебном заседании 28.01.2030 судом вынесено протокольное определение\n"
        self.fact(start + "о перерыве в судебном заседании до 16 часов 00 минут 30.01.2030.",
                  "break", heading="", previous=OLD)
        self.fact(start + "об отложении разбирательства на 30.01.2030 в 16:00.",
                  "move", heading="", previous=OLD)
        self.fact("Судом объявлено протокольное определение об отложении заседания\n"
                  "на 30 января 2030 года в 16 часов 00 минут, зал судебного заседания № 316.",
                  "move", heading="", room="316")

    def test_short_extracts(self):
        self.fact("Судебное заседание состоялось 28.01.2030.\n"
                  "Рассмотрение дела отложено на 16 час. 00 мин. «30» января 2030 года.",
                  "move", heading="Выписка из протокола судебного заседания\n", previous=OLD)
        self.fact("В судебном заседании объявляется перерыв до 30.01.2030г. 16:00 каб. 206.",
                  "break", heading="", room="206")
        self.fact("В судебном заседании объявлен перерыв до 16 час. 00 мин. 30.01.2030.",
                  "break", heading="Информация о перерыве\n")

    def test_compact_disposition(self):
        self.fact("Провести 30.01.2030 в 16:00 предварительное судебное заседание.", "set")
        self.fact("Окончить подготовку дела к судебному разбирательству.\n"
                  "Назначить дело «30» января 2030 года на 16 часов 00 минут.", "set")
        self.fact("Объявить перерыв в судебном заседании до 30.01.2030 до 16 час. 00 мин.",
                  "break")

    def test_move_is_not_from_the_date_of_an_appealed_decision(self):
        self.fact("Отложить судебное разбирательство по апелляционной жалобе\n"
                  "на решение суда от 28 января 2030 года по делу № Д-011/2030\n"
                  "на 30 января 2030 года на 16 часов 00 минут (время местное, МСК + 1 час).",
                  "move", previous=None, zone="МСК+1")

    def test_new_time_before_date_and_old_zone_do_not_mix(self):
        self.fact("Перенести заседание с 28.01.2030 в 12:10 (МСК), зал 7,\n"
                  "на 16:00 30.01.2030 (МСК+1), зал 3.02.",
                  "move", previous=OLD, zone="МСК+1", room="3.02")

    def test_explicit_correction(self):
        self.fact("Исправить опечатку в дате судебного заседания.\n"
                  "Вместо «28.01.2030 в 10:00» читать «30.01.2030 в 16:00».",
                  "move", previous=OLD)
        self.warning("Исправить опечатку во времени судебного заседания.\n"
                     "Вместо 15:00 читать 16:00.", "move", "16:00")

    def test_local_time_without_conversion(self):
        self.fact("Назначить заседание на 30.01.2030 в 16:00 (местное время, МСК+1).",
                  "set", zone="МСК+1")
        self.fact("Назначить заседание на 30.01.2030 в 16:00 (самарское время).",
                  "set", zone="Самара")
        self.fact("Объявить перерыв до 16:00 30.01.2030 (время в г. Иркутске).",
                  "break", zone="Иркутск")
        self.warning("Назначить заседание на 30.01.2030 в 16:00 по тюменскому времени\n"
                     "(в 15:00 по московскому времени).", "set", "15:00")
        self.warning("Назначить заседание на 30.01.2030 в 16:00 (МСК+).", "set", "МСК+")

    def test_room_number(self):
        self.fact("Назначить заседание на 30.01.2030 в 16:00 в зале 3.02.", "set", room="3.02")
        self.fact("Назначить заседание на 30.01.2030 в 16:00 в зале судебных заседаний № 5.06.",
                  "set", room="5.06")
        self.fact("Назначить заседание на 30.01.2030 в 16:00.\n"
                  "Заседание состоится в кабинете № 316.", "set", room="316")
        self.warning("Назначить заседание на 30.01.2030 в зале 3.02.", "set", "3.02")

    def test_conditional_dates(self):
        examples = (
            "В случае готовности дела судебное заседание будет открыто",
            "При наличии указанных обстоятельств судебное заседание может быть открыто",
            "В таком случае, судебное заседание состоится",
            "При отсутствии возражений судебное разбирательство провести на",
            "Если стороны не возражают, назначить судебное заседание на",
        )
        for phrase in examples:
            with self.subTest(condition=phrase):
                body = ("Назначить предварительное заседание на 30.01.2030 в 16:00.\n"
                        + phrase + "\n30.01.2030 в 16:10.")
                for events in self.answers(ORDER + body):
                    self.assertEqual(len(events), 2)
                    first, other = events
                    self.assertEqual((first.kind, first.day, first.at, first.reason),
                                     ("set", DAY, CLOCK, None))
                    self.assertEqual(other.kind, "set")
                    self.assertIn("услови", other.reason)
                    self.assertIn("16:10", other.quote)

    def test_cancellation(self):
        self.fact("Отменить назначенное на 30.01.2030 в 16:00 судебное заседание.", "cancel")
        self.fact("Судебное заседание, назначенное на 30.01.2030, отменить.", "cancel", at=None)

    def test_no_new_hearing(self):
        examples = (
            "В удовлетворении просьбы перенести заседание на 30.01.2030 в 16:00 отказать.",
            "Истец просит объявить перерыв в заседании до 30.01.2030 в 16:00.",
            "Отменить судебный приказ от 30.01.2030 без проведения судебного заседания.",
            "Исправить опечатку в наименовании стороны в протоколе заседания от 30.01.2030.",
            "Назначить дело к рассмотрению в порядке упрощенного производства без вызова сторон.",
            "Ранее в заседании был объявлен перерыв до 30.01.2030 в 16:00.",
            "В заседании был объявлен перерыв. После перерыва заседание продолжено 30.01.2030.",
        )
        for body in examples:
            with self.subTest(body=body):
                for events in self.answers(ORDER + body):
                    self.assertEqual(events, [])

    def test_no_retake_of_disposition_in_history(self):
        for events in self.answers("В заседании 28.01.2030 объявлен перерыв до 30.01.2030 в 16:00.\n"
                                   "После перерыва суд заслушал представителя и рассмотрел дело."):
            self.assertFalse(any(not f.reason for f in events))

    def test_first_hearing_with_condition_in_the_same_sentence(self):
        body = ("Назначить предварительное заседание на 30.01.2030 в 16:00, а в случае\n"
                "отсутствия возражений судебное заседание провести 30.01.2030 в 16:10.")
        for events in self.answers(ORDER + body):
            first, other = events
            self.assertEqual((first.kind, first.at, first.day), ("set", CLOCK, DAY))
            self.assertNotIn("16:10", first.quote)
            self.assertIn("услови", other.reason)
            self.assertIn("16:10", other.quote)
            self.assertNotIn("16:00", other.quote)

    def test_rejected_proposals_and_cancellations(self):
        for text in (
            "Ходатайство ответчика перенести заседание на 30.01.2030 в 16:00 не удовлетворять.",
            "Просьбу отложить заседание до 30.01.2030 оставить без удовлетворения.",
            "Судебный приказ от 30.01.2030, вынесенный без судебного заседания, отменить.",
            "Решение от 30.01.2030, вынесенное в судебном заседании, отменить.",
            "Назначить дело к рассмотрению в порядке упрощенного производства судьей суда.",
            "В порядке подготовки к судебному разбирательству предложить истцу\n"
            "провести сверку расчетов не позднее 30.01.2030 в 16:00 (при наличии долга).",
        ):
            with self.subTest(text=text):
                for events in self.answers(ORDER + text):
                    self.assertEqual(events, [])

    def test_negative_and_unrelated_continuation(self):
        self.warning(FIRST + "\nЗаседание не будет продолжено 30.01.2030 в 16:00.",
                     "break", "не будет продолжено")
        for events in self.answers(ORDER + "Объявить перерыв в заседании по заявлению № 1.\n"
                                   "Заседание по заявлению № 2 будет продолжено 30.01.2030 в 16:00."):
            self.assertTrue(events)
            self.assertFalse(any(not e.reason for e in events))
            self.assertNotIn("№ 2", events[0].quote)
        for events in self.answers("Ранее в судебном заседании по делу № Д-011/2030\n"
                                   "объявлен перерыв до 30.01.2030 в 16:00."):
            self.assertEqual(events, [])

    def test_relative_zone_words_and_incomplete_offset(self):
        self.fact("Назначить заседание на 30.01.2030 в 16:00 (МСК плюс 1 час).",
                  "set", zone="МСК+1")
        self.fact("Назначить заседание на 30.01.2030 в 16:00 (МСК минус 1 час).",
                  "set", zone="МСК-1")
        self.warning("Назначить заседание на 30.01.2030 в 16:00 (МСК плюс час).",
                     "set", "МСК плюс час")

    def test_addresses_and_next_duty(self):
        self.fact("В судебном заседании объявлен перерыв до 16 часов 00 минут 30.01.2030\n"
                  "(зал № 2). ООО «Ромашка» направить отзыв от 25.01.2030.",
                  "break", heading="ПРОТОКОЛЬНОЕ ОПРЕДЕЛЕНИЕ\n", room="2")
        for place, room in (("пр. Луговой, д. 5, каб.218", "218"), ("зал с/з № 405", "405"),
                            ("зал (каб.) № 204", "204"), ("зал №\n5", "5")):
            with self.subTest(place=place):
                self.fact(f"Назначить заседание на 30.01.2030 в 16:00, {place}.", "set", room=room)
        self.fact("Отложить заседание на 30.01.2030 в 16:00.\n"
                  "Судебное заседание состоится по адресу: 000000, пер. Луговой, д. 1,\n"
                  "зал № 7. Телефон (1111) 00-00-00.", "move", room="7")

    def test_distinguish_different_times_on_both_sides_of_break(self):
        self.warning("Объявить перерыв до 30.01.2030 в 16:00.\n"
                     "Заседание будет продолжено 30.01.2030 в 17:00.", "break", "17:00")

    def test_unrelated_deadline_does_not_supply_continuation(self):
        self.warning("Объявить перерыв в заседании, представить документы до 30.01.2030 в 16:00.",
                     "break", "представить документы")

    def test_conditional_second_time_without_repeated_date(self):
        for start in ("а при отсутствии возражений", "а в случае отсутствия возражений"):
            text = ("Назначить предварительное заседание на 30.01.2030 в 16:00,\n"
                    + start + " судебное заседание провести в тот же день в 16:10.")
            for events in self.answers(ORDER + text):
                first, second = events
                self.assertEqual((first.day, first.at, first.reason), (DAY, CLOCK, None))
                self.assertIn("услови", second.reason)
                self.assertIn("16:10", second.quote)

    def test_condition_with_deadline_does_not_make_a_firm_date(self):
        self.warning("Назначить заседание на 30.01.2030 в 16:00, если до 29.01.2030\n"
                     "стороны не представят мировое соглашение.", "set", "мировое соглашение")

    def test_cancellation_of_the_hearing_about_a_court_order(self):
        self.fact("Судебное заседание по жалобе на судебный приказ,\n"
                  "назначенное на 30.01.2030 в 16:00, отменить.", "cancel")
        self.fact("Заседание по жалобе на решение суда от 10.01.2030,\n"
                  "назначенное на 30.01.2030 в 16:00, отменить.", "cancel")

    def test_no_borrowing_the_date_of_the_disputed_act(self):
        self.warning("Отменить судебное заседание по жалобе на решение суда от 10.01.2030.",
                     "cancel", "решение суда")
        self.warning("Отложить заседание по жалобе на решение от 28.01.2030 на 16:00.",
                     "move", "16:00")

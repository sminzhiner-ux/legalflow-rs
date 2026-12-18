"""Новые вымышленные определения после первого контроля № 25."""

from datetime import date, time
import unittest

from extract import recognize
from reader import read_pdf
from test_example import pdf


DAY = date(2030, 1, 30)
OLD = date(2030, 1, 28)
AT = time(16)
ORDER = "ОПРЕДЕЛИЛ:\n"
SET = "Назначить судебное заседание на 30.01.2030 в 16:00"
MOVE = "Отложить судебное разбирательство"
RECESS = "Объявить перерыв в судебном заседании"
CORRECT = "Исправить опечатку в определении от 27.01.2030 по делу № Д-011/2030"
ERROR = "УСТАНОВИЛ:\nДопущена опечатка в дате судебного заседания.\n"
MERGE = "Рассмотрение объединённого дела состоится 30.01.2030 в 16-00 в каб. 318.\n"


class Fragments(unittest.TestCase):
    def answers(self, *texts):
        pages = read_pdf(pdf(*texts))
        self.assertEqual(len(pages), len(texts))
        for dictionary in (False, True):
            events = recognize(pages, dictionary=dictionary)
            for event in events:
                self.assertIn(event.quote, pages[event.page - 1])
                if event.reason:
                    self.assertEqual((event.day, event.at, event.previous), (None, None, None))
            yield events

    def one(self, kind, *texts, **fields):
        for events in self.answers(*texts):
            self.assertEqual(len(events), 1)
            event, = events
            self.assertEqual((event.kind, event.day, event.at, event.reason), (kind, DAY, AT, None))
            for field, value in fields.items():
                self.assertEqual(getattr(event, field), value, field)

    def test_correction_without_new_minutes_is_a_warning(self):
        text = ERROR + ORDER + CORRECT + ",\nвместо: «28 января 2030 года» следует читать: «30 января 2030 года»."
        for events in self.answers(text):
            event, = events
            self.assertEqual(event.kind, "move")
            self.assertIn("время", event.reason)
            self.assertIn("30 января", event.quote)
            self.assertIn("28 января", event.quote)

    def test_explicit_correction_after_long_reference(self):
        self.one("move", ORDER + "Исправить опечатку, допущенную в определении учебного суда\n"
                 "Северного округа от 20.01.2030 по делу № Д-011/2030, указав дату и время\n"
                 "проведения судебного заседания по рассмотрению жалобы вместо:\n"
                 "«на 28 января 2030 года на 14 ч 00 мин» на «на 30 января 2030 года на 16 ч 00 мин».",
                 previous=OLD)

    def test_corrections_outside_hearings_are_not_changes(self):
        for body in (
            CORRECT + ",\nвместо «28.01.2030» читать «30.01.2030».",
            "Исправить опечатку в дате выдачи копии протокола судебного заседания,\n"
            "вместо 28.01.2030 в 10:00 читать 30.01.2030 в 16:00.",
            "В удовлетворении заявления исправить опечатку в дате заседания отказать.",
        ):
            for events in self.answers(ORDER + body):
                self.assertEqual(events, [])

    def test_notice_in_present_tense(self):
        self.one("break", "Уведомление об объявлении перерыва\nК протоколу от 28.01.2030\n"
                 "Суд объявляет перерыв в судебном заседании по делу № Д-011/2030,\n"
                 "до 30.01.2030 на 16 часов 00 минут.", previous=OLD)

    def test_initials_do_not_end_the_disposition(self):
        self.one("set", ORDER + "Назначить дело к судебному разбирательству под\n"
                 "председательством судьи А.Б. Лесного на 30 января 2030 года в 16:00,\n"
                 "зал № 16 (кабинет 210).", room="16")

    def test_one_postponement_in_two_numbered_points(self):
        for text in ("3. " + MOVE + ".\n4. " + SET + ".", "3)" + MOVE + ". 4)" + SET + "."):
            for events in self.answers(ORDER + text):
                event, = events
                self.assertEqual((event.kind, event.day, event.at), ("move", DAY, AT))
                self.assertIn(MOVE, event.quote)
                self.assertIn("16:00", event.quote)

    def test_distinct_requests_are_not_connected_by_numbering(self):
        for a, b in (
            (" по заявлению № 1", " по заявлению № 2"),
            (" по иску ООО «Ромашка»", " по иску ООО «Лилия»"),
            ("", " по иному спору"),
        ):
            text = "3. " + MOVE + a + ".\n4. Назначить судебное заседание" + b + " на 30.01.2030 в 16:00."
            for events in self.answers(ORDER + text):
                first, other = events
                self.assertTrue(first.reason)
                self.assertNotIn("16:00", first.quote)
                self.assertEqual((other.kind, other.day, other.at), ("set", DAY, AT))

    def test_future_hearing_of_the_merged_case(self):
        self.one("set", "УСТАНОВИЛ:\n" + MERGE + ORDER +
                 "Объединить дела № Д-011/2030 и № Д-012/2030 в одно производство.",
                 room="318")
        for history in (MERGE, "Истец полагает, что\n" + MERGE.lower()):
            for events in self.answers(history + ORDER + "В объединении дел отказать."):
                self.assertEqual(events, [])

    def test_repeat_of_the_same_end_in_two_formats(self):
        self.one("break", ORDER + RECESS + " до 16 часов 00 минут 30.01.2030.\n"
                 "Судебное заседание будет продолжено 30 января 2030 года в 16:00, каб. 306.",
                 room="306")
        for tail in ("30 января 2030 года в 17:00", "31 января 2030 года в 16:00"):
            for events in self.answers(ORDER + RECESS + " до 30.01.2030 в 16:00.\n"
                                       "Заседание будет продолжено " + tail + "."):
                event, = events
                self.assertTrue(event.reason)
                self.assertIn(tail, event.quote)

    def test_order_to_continue_after_recess(self):
        self.one("break", "Выписка из протокола судебного заседания от 28.01.2030\n" +
                 ORDER + RECESS + ", продолжить судебное разбирательство\n"
                 "30.01.2030 в 16:00 в кабинете 205.", room="205", previous=OLD)

    def test_recess_with_start_and_end(self):
        self.one("break", ORDER + RECESS + " с 10 час. 20 мин. 28.01.2030\n"
                 "до 30.01.2030 16:00.", previous=OLD)

    def test_postponement_with_double_preposition(self):
        self.one("move", ORDER + MOVE + " до 30 января 2030 г. до 16 часов 00 минут.")
        for events in self.answers(ORDER + MOVE + " до 30.01.2030,\nпредставить отзыв до 16:00."):
            self.assertFalse(any(e.at for e in events))

    def test_short_protocol_postponement(self):
        self.one("move", "Судебное заседание по рассмотрению жалобы на определение\n"
                 "от 10.01.2030 отложено на 30.01.2030 на 16:00, зал № 2, протокольно\n"
                 "(без вынесения отдельного судебного акта).", room="2")

    def test_following_deadline_after_point_without_space(self):
        self.one("set", ORDER + "2." + SET + ", зал № 5.\n"
                 "3.В порядке подготовки к судебному заседанию в срок до 29.01.2030\n"
                 "ответчику представить отзыв.", room="5")

    def test_same_time_different_years(self):
        self.one("move", ORDER + "Перенести заседание, назначенное на 18 декабря 2029 года\n"
                 "на 16 час. 00 мин., на 30 января 2030 года 16 час. 00 мин., каб. 219.",
                 previous=date(2029, 12, 18), room="219")

    def test_split_time_and_spelling_of_room(self):
        for events in self.answers(ORDER + "1. Назначить заседание на 30 января 2030 г. в",
                                   "2\n16 час. 00 мин. в помещении суда, отдел № 10 кб. № 315.\n"
                                   "2. Ответчику представить отзыв до 28.01.2030."):
            e, = events
            self.assertEqual((e.page, e.day, e.at, e.room), (1, DAY, AT, "315"))
            self.assertIn("30 января", e.quote)
            self.assertIn("16 час.", e.continuation)
            self.assertNotIn("Ответчику", e.continuation)

    def test_split_zone_with_case_header(self):
        self.one("set", ORDER + SET + " (время",
                 "Д-011/2030\nв г. Иркутске) в помещении суда по адресу: г. Иркутск,\n"
                 "ул. Учебная, д. 1, зал № 530.", zone="Иркутск", room="530")

    def test_split_address_without_page_number(self):
        self.one("move", ORDER + MOVE + " на 30.01.2030 в 16:00 в помещении суда",
                 "Учебной области, по адресу: ул. Лесная, д. 3, кабинет № 219.", room="219")

    def test_new_page_cannot_supply_a_time_from_another_point(self):
        for next_page in ("2. В 16:00 представить документы.", "В 16:00 явиться для выдачи копии.",
                          "2. По заявлению № 2 в 16:00 объявить решение."):
            for events in self.answers(ORDER + "Назначить заседание на 30.01.2030 в", next_page):
                event, = events
                self.assertTrue(event.reason)
                self.assertNotIn("16:00", event.quote)

    def test_previous_date_belongs_to_a_different_request(self):
        for subject in ("по заявлению № 2", "по жалобе № 2", ""):
            self.one("break", "По заявлению № 1 в судебном заседании 28.01.2030 объявлен перерыв.",
                     ORDER + RECESS + " " + subject + " до 30.01.2030 в 16:00.", previous=None)

    def test_conditional_second_hearing(self):
        for sentence in (
            "В случае готовности дела оно может быть рассмотрено по существу\n"
            "в судебном заседании, которое назначается на 30.01.2030 на 16:20.",
            "Если стороны не заявят возражений, в 30.01.2030 в 16.20 начато\n"
            "рассмотрение дела в судебном заседании суда первой инстанции.",
            "При готовности дела к рассмотрению в судебном заседании оно будет\n"
            "рассмотрено судом по существу в судебном заседании 30.01.2030 в 16:20.",
        ):
            for events in self.answers(ORDER + SET + ".\n" + sentence):
                first, second = events
                self.assertEqual((first.day, first.at, first.reason), (DAY, AT, None))
                self.assertIn("услови", second.reason)
                self.assertIn("16", second.quote)

    def test_unreadable_year_never_becomes_a_different_day(self):
        for events in self.answers(ORDER + "Назначить заседание на 30.01.20330 в 16:00."):
            e, = events
            self.assertTrue(e.reason)
            self.assertIn("20330", e.quote)

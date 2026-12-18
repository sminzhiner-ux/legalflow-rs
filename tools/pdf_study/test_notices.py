"""Вымышленные акты для проверки после контроля на 183 документах."""

from datetime import date, time
from textwrap import fill
import unittest

from extract import recognize
from measure import assess
from reader import read_pdf
from test_example import pdf


ORDER = "ОПРЕДЕЛИЛ:\n"
OLD = date(2030, 1, 28)
NEW = date(2030, 1, 30)
AT = time(16)
SET = "Назначить судебное заседание на 30.01.2030 в 16:00"
FIRST = "Назначить предварительное заседание на 30.01.2030 в 15:30."
OLD_TEXT = "Назначить судебное заседание на 28.01.2030 в 14:15"
DEFER = "1. Судебное разбирательство отложить."
PROTOCOL = "П Р О Т О К О Л предварительного С У Д Е Б Н О Г О З А С Е Д А Н И Я\n"
NOTICE = "Судебное заседание, состоявшееся 28.01.2030 по делу № Д-011/2030, "
REGISTRY = ("Реестр перерывов, объявленных 28.01.2030\n"
            "Номер дела. Участники. Дата продолжения судебного заседания после перерыва\n")
CORRECTION = "Исправить опечатку в определении от 24.01.2030."
CASE = "Д-011/2030"
ERR = "Допущена опечатка в указании даты и времени назначения судебного заседания.\n"


class PageExamples:
    def results(self, *parts):
        pages = read_pdf(pdf(*("\n".join(fill(row, 65, break_long_words=False)
                                         for row in part.splitlines()) for part in parts)))
        self.assertEqual(len(pages), len(parts))
        for dictionary in (False, True):
            found = recognize(pages, dictionary=dictionary)
            for event in found:
                self.assertIn(event.quote, pages[event.page - 1])
                if event.continuation:
                    self.assertIn(event.continuation, pages[event.page])
                if getattr(event, "prefix", None):
                    self.assertGreater(event.page, 1)
                    self.assertIn(event.prefix, pages[event.page - 2])
                if event.reason:
                    self.assertEqual((event.day, event.at, event.previous), (None, None, None))
            yield found, pages

    def one(self, kind, *parts, **fields):
        for found, _ in self.results(*parts):
            self.assertEqual(len(found), 1, found)
            event, = found
            self.assertEqual((event.kind, event.day, event.at, event.reason),
                             (kind, NEW, AT, None), event)
            for k, v in fields.items():
                self.assertEqual(getattr(event, k), v, (k, event))


class PublishedForms(PageExamples, unittest.TestCase):
    def test_quoted_clock(self):
        for hour in ("«16» час. «00» мин.", '"16" ч. "00" мин.'):
            self.one("set", ORDER + "Назначить на «30» января 2030 г. на " + hour
                     + " предварительное судебное заседание, зал 3.02.", room="3.02")
        for text in ("16 часов", "«16» час. «1» мин.", "«16» час. «99» мин."):
            for found, _ in self.results(ORDER + "Назначить заседание на 30.01.2030 в " + text):
                self.assertTrue(found[0].reason)

    def test_application_is_the_subject_not_a_party_request(self):
        self.one("set", ORDER + "Назначить судебное заседание по ходатайству о замене "
                 "ответчика на 30.01.2030 в 16:00.")
        for line in ("Истец ходатайствует о том, чтобы назначить заседание",
                     "Стороны ходатайствуют отложить разбирательство",
                     "Отказать в удовлетворении просьбы назначить заседание"):
            for events, _ in self.results(ORDER + line + " на 30.01.2030 в 16:00."):
                self.assertEqual(events, [])

    def test_time_glued_to_verb_and_footnote(self):
        for text in ("В случае готовности дела судебное заседание будет открыто30.01.2030 в 16:00.",
                     SET + " в зале 5.*\n* Условием для завершения предварительного заседания "
                     "и открытия судебного заседания в вышеуказанное время является согласие сторон."):
            for events, _ in self.results(ORDER + FIRST + "\n2. " + text):
                fixed, maybe = events
                self.assertEqual((fixed.kind, fixed.at), ("set", time(15, 30)))
                self.assertIn("услови", maybe.reason)
                self.assertIn("16:00", maybe.quote)
                if "*" in text:
                    self.assertIn("Условием", maybe.quote)
        self.one("set", ORDER + SET + ".*\n* Условием для получения копии является заявление.")

    def test_adjacent_points_in_either_order(self):
        for head in ("Разбирательство отложить.", "Отложить судебное разбирательство по делу.",
                     "Судебное заседание отложить."):
            self.one("move", ORDER + "1. " + head + "\n2." + SET + ".")

    def test_postponement_with_date_on_next_page(self):
        for events, pages in self.results(CASE + "\n" + ORDER + "1. Отложить судебное "
                                         "разбирательство по делу.", "2 " + CASE + "\n2." + SET + "."):
            event, = events
            self.assertEqual((event.kind, event.page, event.day, event.at), ("move", 2, NEW, AT))
            self.assertIn("Отложить", event.prefix)
            self.assertIn("16:00", event.quote)
            label = dict(action="move", page=2, day=NEW.isoformat(), at="16:00", anchor=SET,
                         room="", zone="", previous="")
            rec = assess([label], events, pages)
            self.assertEqual(rec["outcome"], ["correct"])
            self.assertEqual(rec["claims"][0]["prefix"]["page"], 1)
            self.assertNotIn("Отложить", str(rec))
            with self.assertRaises(ValueError):
                assess([label], events, ("Другой текст", pages[1]))

    def test_no_link_between_different_requests_or_numbering(self):
        for other in ("Д-012/2030\n2. " + SET, "3. " + SET, "2. " + SET + " по иску истца",
                      "2. " + SET + " по другому спору"):
            for events, _ in self.results(CASE + "\n" + ORDER + DEFER, other):
                first, second = events
                self.assertTrue(first.reason)
                self.assertEqual((second.kind, second.page, second.day), ("set", 2, NEW))

    def test_docket_is_only_on_an_intermediate_page(self):
        for value in ("Д-012/2030", "Д-011/2030"):
            for events, _ in self.results("Судебный акт", "Дело № " + CASE,
                                          ORDER + SET + " (время", value + "\nв г. Иркутске) зал 8."):
                event, = events
                if value != CASE:
                    self.assertTrue(event.reason)
                    self.assertIsNone(event.continuation)
                    self.assertIsNone(event.zone)
                    self.assertIsNone(event.room)
                else:
                    self.assertEqual((event.zone, event.room), ("Иркутск", "8"))

    def test_notice_of_a_protocol_decision(self):
        self.one("set", "Извещение о назначении дела к судебному разбирательству\n"
                 "В заседании 28.01.2030 судом вынесено протокольное определение о назначении "
                 "дела к судебному разбирательству на 30.01.2030 в 16:00, кабинет 502.", room="502")
        for t in ("По делу ранее судом вынесено протокольное определение о назначении дела "
                  "к судебному разбирательству на 30.01.2030 в 16:00.",
                  "Истец просит вынести протокольное определение о назначении дела "
                  "к судебному разбирательству на 30.01.2030 в 16:00."):
            for events, _ in self.results(t):
                self.assertEqual(events, [])

    def test_protocol_heading_is_spaced(self):
        self.one("set", PROTOCOL + "г. Солнечный Дело № Д-011/2030 28.01.2030\n"
                 "Заседание открыто в 13:40. Назначить судебное разбирательство "
                 "на 30.01.2030 в 16-00 час. Заседание окончено в 13:45.")
        self.one("move", PROTOCOL + "г. Солнечный Дело № Д-011/2030 28.01.2030\n"
                 "Суд выносит протокольное определение об отложении судебного заседания "
                 "на 30.01.2030 на 16 часов 00 минут.", previous=OLD)

    def test_short_court_postponement_notice(self):
        for wording in ("отложено судом на", "отложено судом с учётом графика заседаний, на"):
            self.one("move", "28.01.2030\n" + NOTICE + wording + " 30.01.2030 в 16:00. "
                     "После отложения судебное заседание состоится в здании суда, зал 5.",
                     previous=OLD, room="5")
        self.one("move", "Протокольное определение\nЗаседание от 28.01.2030 "
                 "отложено протокольным определением на 16 час. 00 мин. 30 января 2030 года.")
        for events, _ in self.results("Суд установил, что ранее " + NOTICE.lower() +
                                      "было отложено судом на 30.01.2030 в 16:00."):
            self.assertFalse(any(e.day for e in events))

    def test_resumption_after_postponement_not_a_recess(self):
        self.one("move", "В судебном заседании от 28.01.2030 суд вынес протокольное "
                 "определение об отложении судебного разбирательства. "
                 "Судебное разбирательство по делу возобновится в судебном заседании "
                 "30 января 2030 года в 16час. 00мин. в зале 3.02.", previous=OLD, room="3.02")

    def test_single_row_recess_register(self):
        row = "№ Д-011/2030 ООО «Ромашка» О взыскании долга 30 января 2030 года в 16 часов 00 минут"
        self.one("break", REGISTRY + row, previous=OLD)
        for text in (row, REGISTRY + row + "\nД-012/2030 ООО «Лилия» 31.01.2030 в 11:00",
                     REGISTRY + row + " или 31 января 2030 года в 13:00"):
            for events, _ in self.results(text):
                self.assertFalse(any(e.day for e in events))

    def test_two_quoted_editions_are_one_correction(self):
        for text in (ERR + ORDER + CORRECTION + "\nВместо: «" + OLD_TEXT + "» читать «" + SET + "».",
                     ORDER + CORRECTION[:-1] + " вместо «" + OLD_TEXT + " в г. Солнечном, "
                     "зал 4» читать «" + SET + " в г. Солнечном, зал 5»."):
            self.one("move", text, previous=OLD)

    def test_revision_replaces_a_hearing_not_the_date_of_the_order(self):
        self.one("move", ORDER + "Внести исправления в определение от 23.01.2030, указав "
                 "дату и время судебного заседания в редакции: «Судебное разбирательство "
                 "назначено 30 января 2030 года на 16 часов 00 минут, зал 4».", room="4")
        self.one("move", ORDER + CORRECTION + " Определение о назначении судебного заседания "
                 "следует читать в следующей редакции: «Завершить предварительное заседание, "
                 + SET + ", зал 4».", room="4")

    def test_old_and_new_editions_after_page_break(self):
        self.one("move", ORDER + "В резолютивной части определения от 25.01.2030 вместо слов:",
                 CASE + "\n" + OLD_TEXT + " в зале 2. Следует читать: " + SET + " в зале 4.",
                 page=2, room="4", previous=OLD)

    def test_contradictory_description_requires_manual_review(self):
        for events, _ in self.results(ERR + ORDER + "В определении суда от 24.01.2030 "
                                     "дату определения о принятии иска следует читать верно: "
                                     "«на 30.01.2030»."):
            event, = events
            self.assertEqual(event.kind, "move")
            self.assertTrue(event.reason)
            self.assertIn("30.01.2030", event.quote)
        for field in ("дату договора", "номер дела", "дату выдачи судебного приказа"):
            for events, _ in self.results(ERR + ORDER + "Исправить опечатку в определении, "
                                         + field + " следует читать в редакции «30.01.2030»."):
                self.assertEqual(events, [])

    def test_actual_resumption_after_a_past_recess(self):
        for prefix in ("объявлен перерыв до 28.01.2030 до 12:30.",
                       "объявлялся перерыв до 12 часов 30 минут 28.01.2030."):
            self.one("move", "В судебном заседании 25.01.2030 " + prefix + "\n"
                     + ORDER + "Отложить судебное заседание на 30.01.2030 в 16:00.", previous=OLD)
        self.one("move", "В заседании по заявлению № 1 объявлен перерыв до 28.01.2030.\n"
                 + ORDER + "Отложить заседание по заявлению № 2 на 30.01.2030 в 16:00.",
                 previous=None)

    def test_venue_over_a_page_boundary(self):
        self.one("set", CASE + "\n" + ORDER + SET + ", которое",
                 "2\nсостоится в помещении арбитражного суда, кабинет 503.", room="503")
        for events, _ in self.results(ORDER + SET + ", которое",
                                      "2. Представить отзыв в кабинет 505."):
            event, = events
            self.assertIsNone(event.room)
            self.assertIsNone(event.continuation)

    def test_explicit_room_and_distinct_address(self):
        for venue in ("помещение № 402", "просп. Садовый, этаж 2, Зал 402",
                      "г. Н. Солнечный, дом 6, каб.402"):
            self.one("set", ORDER + SET + " в здании суда по адресу: " + venue + ".", room="402")
        self.one("set", ORDER + SET + " по адресу: г. Солнечный, ул. Майская, д. 402.", room=None)

    def test_condition_on_the_dated_point_cannot_disappear_between_pages(self):
        second = ("2. " + SET + ".*\n* Условием для завершения предварительного заседания "
                  "и открытия судебного заседания в вышеуказанное время является согласие сторон.")
        for parts in ((ORDER + DEFER, second), (ORDER + DEFER + "\n" + second,)):
            for events, _ in self.results(*parts):
                event, = events
                self.assertEqual(event.kind, "move")
                self.assertIn("услови", event.reason)
                self.assertIn("Условием", event.quote)

    def test_correction_cannot_change_the_case_or_subject(self):
        for former, latter in (("делу № Д-011/2030", "делу № Д-012/2030"),
                               ("заявлению № 1", "заявлению № 2"),
                               ("обособленному спору № 1", "обособленному спору № 2")):
            text = (ORDER + "Исправить опечатку в дате судебного заседания, "
                    "вместо «Назначить заседание по " + former + " на 28.01.2030 в 14:15» "
                    "читать «Назначить заседание по " + latter + " на 30.01.2030 в 16:00».")
            for events, _ in self.results(text):
                event, = events
                self.assertTrue(event.reason)
                self.assertIsNone(event.previous)

    def test_recess_register_with_denied_continuation(self):
        for text in ("Заседание не будет продолжено", "Заседание не возобновится"):
            for events, _ in self.results(REGISTRY + "Д-011/2030 ООО «Ромашка». " + text
                                          + " 30.01.2030 в 16:00."):
                self.assertFalse(any(e.day for e in events))

    def test_declined_correction_across_pages(self):
        for intro in ("Отклонить ходатайство ответчика", "Истец просит"):
            left = ORDER + intro + " исправить опечатку следующим образом: вместо слов:"
            right = "«" + OLD_TEXT + "» читать «" + SET + "»."
            for events, _ in self.results(left, right):
                self.assertEqual(events, [])

    def test_separate_footnote_qualifies_only_the_marked_appointment(self):
        body = ORDER + FIRST + "\n2. " + SET + " в зале 5.*"
        note = ("* Условием для завершения предварительного заседания и открытия судебного "
                "заседания в вышеуказанное время является согласие сторон.")
        for parts in ((body + "\n3. Направить копии сторонам.\n" + note,), (body, note)):
            for events, pages in self.results(*parts):
                first, second = events
                self.assertEqual((first.day, first.at), (NEW, time(15, 30)))
                self.assertIn("услови", second.reason)
                self.assertIn("16:00", second.quote)
                answer = assess([], events, pages)["claims"][1]
                self.assertEqual(answer["note"]["page"], len(parts))
                self.assertNotIn("Условием", str(answer))

    def test_different_separate_proceeding_after_postponement(self):
        for marker in ("в рамках другого обособленного спора", "по иному заявлению",
                       "в рамках обособленного спора о возмещении убытков"):
            second = "2. " + SET + " " + marker + "."
            for parts in ((ORDER + DEFER, second), (ORDER + DEFER + "\n" + second,)):
                for events, _ in self.results(*parts):
                    first, other = events
                    self.assertTrue(first.reason)
                    self.assertEqual((other.kind, other.day, other.at), ("set", NEW, AT))

    def test_withdrawal_motion_itself_is_to_be_heard(self):
        self.one("set", ORDER + "Назначить судебное заседание по ходатайству об отказе от иска "
                 "на 30.01.2030 в 16:00.")
        for events, _ in self.results(ORDER + "В удовлетворении ходатайства об отказе от иска "
                                     "и просьбы отложить заседание на 30.01.2030 в 16:00 отказать."):
            self.assertEqual(events, [])

    def test_register_with_a_cancellation(self):
        for text in ("Продолжение заседания отменено.", "Судебное заседание отменено."):
            for events, _ in self.results(REGISTRY + "№ Д-011/2030 ООО «Ромашка». "
                                          "30 января 2030 года в 16 часов 00 минут. " + text):
                self.assertFalse(any(e.day for e in events))

    def test_disputed_previous_date(self):
        for assertion in ("Истец ошибочно полагает, что", "По мнению ответчика,",
                          "Не подтверждается, что"):
            self.one("move", assertion + " судебное заседание назначено на 28.01.2030.\n"
                     + ORDER + "Отложить судебное заседание на 30.01.2030 в 16:00.", previous=None)

    def test_multiple_footnotes(self):
        first = ORDER + FIRST + "\n2. " + SET + " в зале 5.**"
        note = ("* Условием для получения копии является заявление.\n"
                "** Условием для завершения предварительного заседания и открытия судебного "
                "заседания в вышеуказанное время является согласие сторон.")
        for events, pages in self.results(first, note):
            fixed, maybe = events
            self.assertEqual((fixed.day, fixed.at), (NEW, time(15, 30)))
            self.assertIn("услови", maybe.reason)
            self.assertIn("завершения", maybe.note[1])
            self.assertNotIn("получения", maybe.note[1])
            self.assertEqual(assess([], events, pages)["claims"][1]["note"]["page"], 2)

    def test_irrelevant_footnote_uses_a_different_marker(self):
        body = ORDER + SET + " в зале 5.*"
        note = ("* Условием для получения копии является заявление.\n"
                "** Условием для завершения предварительного заседания и открытия судебного "
                "заседания в вышеуказанное время является согласие сторон.")
        self.one("set", body, note)

    def test_footnote_at_the_end_of_a_split_time(self):
        begin = ORDER + "Назначить судебное заседание на 30.01.2030 в"
        note = ("* Условием для завершения предварительного заседания и открытия судебного "
                "заседания в вышеуказанное время является согласие сторон.")
        end = "16:00 в зале 5.*"
        for parts in ((begin, end + "\n" + note), (begin, end, note)):
            for events, pages in self.results(*parts):
                event, = events
                self.assertIn("услови", event.reason)
                self.assertIn("16:00", event.continuation)
                result = assess([], events, pages)["claims"][0]
                self.assertEqual(result["continuation"]["page"], 2)
                if len(parts) == 3:
                    self.assertEqual(result["note"]["page"], 3)

    def test_footnote_docket_can_be_known_from_an_earlier_page(self):
        note = ("* Условием для завершения предварительного заседания и открытия судебного "
                "заседания является согласие сторон.")
        body = ORDER + SET + " в зале 5.*"
        for events, pages in self.results(CASE, body, CASE + "\n" + note):
            event, = events
            self.assertIn("услови", event.reason)
            self.assertEqual(assess([], events, pages)["claims"][0]["note"]["page"], 3)
        for foreign in ("Д-012/2030\n" + note, note[:-1] + " по делу № Д-012/2030."):
            for events, pages in self.results(CASE, body, foreign):
                event, = events
                self.assertTrue(event.reason)
                self.assertNotIn("зависит от условия", event.reason)
                self.assertIsNone(event.note)
                self.assertNotIn("012", str(assess([], events, pages)))

    def test_rejected_revision_does_not_restart_after_a_heading(self):
        for left in ("Отклонить ходатайство ответчика", "Истец просит"):
            heading = ORDER + left + " исправить опечатку следующим образом: вместо слов:"
            for head, dispute in ((CASE + "\n", ""), ("", " по заявлению № 1")):
                edits = "«" + OLD_TEXT + dispute + "» следует читать «" + SET + dispute + "»."
                for events, _ in self.results(heading, head + edits):
                    self.assertEqual(events, [])

    def test_postponed_drafting_is_not_a_hearing(self):
        for line in ("Изготовление полного текста решения отложено протокольным определением",
                     "Суд выносит протокольное определение об отложении изготовления решения"):
            for events, _ in self.results("Протокольное определение\n" + line +
                                          " на 30.01.2030 в 16:00."):
                self.assertEqual(events, [])

    def test_appeal_right_after_quoted_replacement(self):
        self.one("move", ORDER + CORRECTION + " Определения о назначении судебного заседания "
                 "следует читать в следующей редакции: «Завершить предварительное заседание, "
                 + SET + ", зал 4 в помещении суда г. Солнечного»\n"
                 "Определение может быть обжаловано в течение месяца.", room="4")

    def test_in_session_ruling_after_reference_to_authority(self):
        self.one("move", PROTOCOL + "г. Солнечный Дело № Д-011/2030 28 января 2030 года\n"
                 "С учётом графика суд, совещаясь на месте, на основании пункта 2 постановления "
                 "от 12 января 2025 года № 8 «О порядке рассмотрения дел» выносит протокольное "
                 "определение об отложении судебного заседания на 30 января 2030 года "
                 "на 16 часов 00 минут.", previous=OLD)

    def test_wrapped_register_columns(self):
        header = ("Реестр перерывов объявленных 28.01.2030\n"
                  "Номер Заявитель Должник Предмет спора Дата\n"
                  "судебного Лицо (кратко) продолжения\n"
                  "дела участвующее судебного\nв деле заседания\nпосле перерыва\n")
        row = ("№ Д- ООО «Ромашка» ООО «Лилия» О взыскании 30 января 2030 года в\n"
               "011/2030 долга 16 часов 00 минут")
        self.one("break", header + row, previous=OLD)
        for other in ("\nД-012/2030 Сведения уточняются", "\n№ Д- ООО «Ромашка»\n012/2030"):
            for events, _ in self.results(header + row + other):
                self.assertFalse(any(e.day for e in events))

    def test_a_header_date_does_not_prove_the_day_of_a_recess(self):
        message = "в судебном заседании по делу суд определил объявить перерыв до 30.01.2030 в 16:00."
        self.one("break", "Определение (протокольное)\nДело № Д-011/2030 28 января 2030 года\n"
                 "В" + message[1:], previous=None)
        self.one("break", "Объявление о перерыве\n28.01.2030 " + message, previous=OLD)

    def test_later_postponement_overrides_the_initial_schedule(self):
        message = "Судебное заседание назначено на 15.01.2030. "
        new = ORDER + "Отложить судебное заседание на 30.01.2030 в 16:00."
        self.one("move", message + "Определением суда от 15.01.2030 судебное разбирательство "
                 "отложено до 28.01.2030.\n" + new, previous=OLD)
        self.one("move", message + "Судебное разбирательство отложено до 28.01.2030.\n" +
                 new, previous=None)

    def test_recess_alone_does_not_identify_the_previous_hearing(self):
        for past in ("объявлялся перерыв до 28.01.2030 до 14:15",
                     "был объявлен перерыв до 13 часов 30 минут 28.01.2030"):
            self.one("move", "В судебном заседании " + past + ".\n"
                     + ORDER + "Отложить судебное заседание на 30.01.2030 в 16:00.", previous=None)

    def test_short_ruling_identifies_the_postponed_hearing_in_the_next_sentence(self):
        for subject in (" дела", "", " рассмотрения заявления"):
            self.one("move", "Суд выносит протокольное определение об отложении" + subject +
                     ". Судебное разбирательство по делу возобновится в судебном заседании "
                     "30.01.2030 в 16:00 МСК+1, зал 3.02.", room="3.02", zone="МСК+1")

    def test_two_different_note_markers_in_one_order(self):
        left = ORDER + "Назначить судебное заседание по иску ООО «Ромашка»* на 30.01.2030 в"
        right = "16:00 МСК+1, зал 3.02.**"
        notes = ("* Условием для получения копии является заявление.\n"
                 "** Условием для завершения предварительного заседания и открытия судебного "
                 "заседания в вышеуказанное время является согласие сторон.")
        for parts in ((left, right, notes), (left + " " + right, notes)):
            for events, pages in self.results(*parts):
                event, = events
                self.assertIn("услови", event.reason)
                self.assertIn("завершения", event.note[1])
                self.assertNotIn("получения", event.note[1])
                self.assertEqual(assess([], events, pages)["claims"][0]["note"]["page"], len(parts))

    def test_postponed_hearing_with_primary_and_counterclaims(self):
        self.one("move", "Протокольное определение об отложении разбирательства\n"
                 "г. Солнечный 28 января 2030 года " + CASE + "\n"
                 "Судебное разбирательство по рассмотрению искового заявления ООО «Ромашка», "
                 "по встречному исковому заявлению ООО «Лилия» отложено протокольным "
                 "определением на 16 час. 00 мин. на 30 января 2030 года.")
        for thing in ("изготовление полного текста решения", "исполнение решения"):
            for events, _ in self.results("Протокольное определение\n"
                    "В судебном заседании по иску ООО «Ромашка» " + thing +
                    " отложено протокольным определением на 30.01.2030 в 16:00."):
                self.assertFalse(any(f.day for f in events))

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

    def test_a_reference_in_the_preamble_cannot_authorize_another_case(self):
        body = ("УСТАНОВИЛ:\nВ материалах дела № Д-011/2030 упомянуто дело № Д-012/2030.\n"
                + ORDER + "Назначить заседание по делу № Д-011/2030 на 30.01.2030 в")
        for other in ("Д-012/2030\n16:00 в зале 3.02.", "16:00 в зале 3.02 по делу № Д-012/2030."):
            for events in self.results(body, other):
                e, = events
                self.assertTrue(e.reason)
                self.assertIsNone(e.continuation)
        for events in self.results(body, "Д-011/2030\n16:00 в зале 3.02."):
            e, = events
            self.assertEqual((e.day, e.at, e.room), (NEW, time(16), "3.02"))

    def test_ambiguous_case_on_page_one_cannot_supply_a_following_header(self):
        for intro in ("Сопоставлены дела Д-011/2030 и Д-012/2030.\n", ""):
            body = intro + ORDER + "Назначить заседание на 30.01.2030 в"
            for events in self.results(body, "Д-012/2030\n16:00 в зале 3.02."):
                e, = events
                self.assertTrue(e.reason)
                self.assertIsNone(e.continuation)

    def test_explicitly_conflicting_header_cannot_finish_a_time_zone(self):
        body = "Дело № Д-011/2030\n" + ORDER + SET + " (время"
        for events in self.results(body, "Д-012/2030\nв г. Иркутске) в зале № 8."):
            e, = events
            self.assertIsNone(e.continuation)
            self.assertIsNone(e.zone)
            self.assertIsNone(e.room)
            self.assertEqual(e.reason, "Оборвано указание часового пояса")

    def test_source_is_not_the_date_of_a_different_order(self):
        for events in self.results(ORDER + BREAK + " в связи с определением\n"
                                   "от 20.01.2030 до 30.01.2030 в 16:00."):
            e, = events
            self.assertEqual((e.previous, e.day, e.at), (None, NEW, time(16)))

    def test_no_postponement_of_the_written_decision(self):
        for events in self.results("Изготовление полного текста решения отложено\n"
                                   "на 30.01.2030 в 16:00, протокольно."):
            self.assertEqual(events, [])

    def test_other_case_after_the_date_in_a_separate_point(self):
        for subject in ("по делу № Д-012/2030", "по жалобе № 2", "по иску ответчика"):
            for events in self.results("Дело № Д-011/2030\n" + ORDER +
                                       "3. Отложить судебное разбирательство.\n"
                                       "4. " + SET + " " + subject + "."):
                first, other = events
                self.assertEqual(first.kind, "move")
                self.assertTrue(first.reason)
                self.assertNotIn("16:00", first.quote)
                self.assertEqual((other.kind, other.day, other.at), ("set", NEW, time(16)))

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
        for tail in ("если стороны не представят мировое соглашение.",
                     "если заявление истца не будет отозвано."):
            for events in self.results(ORDER + SET + ",", tail):
                e, = events
                self.assertIn("услови", e.reason)
                self.assertIn("если", e.continuation)
        for events in self.results(ORDER + SET + ".", "3. Если стороны не явятся, сообщить об этом."):
            e, = events
            self.assertEqual((e.day, e.at), (NEW, time(16)))
            self.assertIsNone(e.continuation)

    def test_independent_conditional_hearing_on_second_page(self):
        first = ORDER + "Назначить предварительное заседание на 30.01.2030 в 16:00,"
        second = "при отсутствии возражений судебное заседание провести в тот же день в 16:10."
        for events in self.results(first, second):
            fixed, maybe = events
            self.assertEqual((fixed.day, fixed.at, fixed.page), (NEW, time(16), 1))
            self.assertIsNone(fixed.continuation)
            self.assertEqual(maybe.page, 2)
            self.assertIn("услови", maybe.reason)
            self.assertIn("16:10", maybe.quote)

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

    def test_apartment_in_a_party_address_is_not_a_numbered_order(self):
        body = ("Протокольное определение об отложении судебного разбирательства\n"
                "Судебное заседание состоялось 28.01.2030.\n"
                "Протокольным определением судебное разбирательство по иску\n"
                "ООО «Ромашка» к ООО «Лилия» (адрес: г. Луговой, ул. Лесная, д. 1, кв. 19)\n"
                "о взыскании задолженности отложено на 16 час. 00 мин. «30» января 2030 года.\n"
                "Судебное заседание состоится в помещении суда, зал № 3.")
        for events in self.results(body):
            e, = events
            self.assertEqual((e.kind, e.previous, e.day, e.at, e.room),
                             ("move", OLD, NEW, time(16), "3"))

    def test_subject_described_only_at_explicit_resumption(self):
        body = ("В судебном заседании по делу № Д-011/2030 объявлен перерыв.\n"
                "Судебное заседание по рассмотрению заявления АО «Ромашка»\n"
                "о взыскании долга после перерыва будет продолжено\n"
                "30 января 2030 года в 16 час. 00 мин. в зале № 3.02.")
        for events in self.results(body):
            e, = events
            self.assertEqual((e.kind, e.day, e.at, e.room), ("break", NEW, time(16), "3.02"))

    def test_initials_after_surname_can_end_a_conditional_order(self):
        body = (ORDER + SET + ".\nВ случае готовности дела судебное заседание будет\n"
                "открыто 30 января 2030 года в 16 час. 10 мин., судья Лесной А.Б.\n"
                "Лицам, участвующим в деле, разъяснить, что они вправе заявить возражения.")
        for events in self.results(body):
            fixed, maybe = events
            self.assertEqual((fixed.day, fixed.at), (NEW, time(16)))
            self.assertIn("услови", maybe.reason)
            self.assertNotIn("вправе", maybe.quote)

    def test_page_number_and_docket_on_one_line(self):
        body = "Дело № Д-011/2030\n" + ORDER + SET
        for header in ("2  Д-011/2030", "Д-011/2030  2"):
            for events in self.results(body + " (время", header + "\nв г. Иркутске) в зале № 8."):
                e, = events
                self.assertEqual((e.zone, e.room), ("Иркутск", "8"))
                self.assertNotIn("Д-011", e.continuation)

    def test_address_followed_by_separate_duty_on_next_page(self):
        for events in self.results(ORDER + SET + " в помещении суда",
                                   "Учебной области, кабинет № 4, телефон 00-00-00\n"
                                   "Истцу: представить отзыв до 28 января 2030 года."):
            e, = events
            self.assertEqual((e.day, e.room), (NEW, "4"))
            self.assertNotIn("представить", e.continuation)

    def test_protocol_date_with_a_single_named_claimant(self):
        header = ("ПРОТОКОЛ СУДЕБНОГО ЗАСЕДАНИЯ (протокольное определение)\n"
                  "город Луговой 28 января 2030 года. Дело № Д-011/2030\n"
                  "Рассмотрено дело по заявлению ООО «Ромашка».\n")
        for events in self.results(header + ORDER + "Отложить заседание на 30.01.2030 в 16:00."):
            e, = events
            self.assertEqual((e.previous, e.day), (OLD, NEW))

    def test_previous_day_inside_the_disposition(self):
        body = ("Рассмотрено заявление ООО «Ромашка».\n" + ORDER +
                "В судебном заседании от 28.01.2030 объявить перерыв до 30.01.2030 в 16:00.")
        for events in self.results(body):
            e, = events
            self.assertEqual((e.previous, e.day), (OLD, NEW))

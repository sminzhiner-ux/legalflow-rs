"""Отдельные судебные распоряжения из вымышленного дела Д-011/2030."""

from datetime import time
import unittest

from extract import recognize
from measure import assess
from test_notices import AT, NEW, OLD, ORDER, SET, PageExamples


NOTICE = ("Районному суду г. Лугового известить лиц, участвующих в деле, о назначении "
          "судебного заседания по делу № Д-011/2030 на 30 января 2030 года "
          "на 16 часов 00 минут (время московское).")
PAIR = ("Перенести предварительное и судебное заседание на 30.01.2030 года "
        "в 16 час. 00 мин. и в 16 час. 10 мин. в помещении суда, кабинет 7.")
FIRST = "1. Назначить предварительное судебное заседание на 30.01.2030 в 16:00."
LATER = "дело может быть рассмотрено в судебном заседании в тот же день - 30.01.2030 в 16:10."
RIGHT = ("суд вправе завершить предварительное судебное заседание и открыть судебное "
         "заседание в первой инстанции в тот же день 30.01.2030 в 16:10.")
DEFER = "Отложить судебное заседание на 30.01.2030 в 16:00."


class ArchiveForms(PageExamples, unittest.TestCase):
    def test_service_of_dated_notice_in_video_order(self):
        text = ("1. Поручить районному суду организовать участие в заседании "
                "путём видеоконференц-связи.\n2. " + NOTICE.replace("деле,", "деле"))
        self.one("set", ORDER + text, zone="Москва")

    def test_service_does_not_repeat_an_existing_appointment(self):
        self.one("set", ORDER + "1. " + SET + " (время московское).\n2. " + NOTICE, zone="Москва")
        for line in ("Заявитель просит " + NOTICE, "Не " + NOTICE[NOTICE.index("известить"):],
                     "В просьбе известить лиц о назначении заседания на 30.01.2030 в 16:00 отказать.",
                     "Известить лиц, участвующих в деле, о назначении экспертизы на 30.01.2030 в 16:00.",
                     "Известить о времени рассмотрения. Представить документы до 30.01.2030 в 16:00."):
            for found, _ in self.results(ORDER + line):
                self.assertEqual(found, [])

    def test_incomplete_service_repeats_the_same_appointment(self):
        order = ORDER + "1. " + SET + " (время московское) в зале 7.\n2. "
        short = NOTICE.removesuffix(" (время московское).")
        for notice in (NOTICE, short + " в зале 7.", short + "."):
            found = recognize((order + notice,))
            self.assertEqual(len(found), 1)
            event = found[0]
            self.assertEqual((event.kind, event.day, event.at, event.zone, event.room),
                             ("set", NEW, AT, "Москва", "7"))
            self.assertIn(SET, event.quote)

    def test_same_clock_does_not_identify_an_appointment(self):
        direct = "1. " + SET + " (время московское)."
        preliminary = FIRST[:-1] + " (время московское)."
        for other in (preliminary, DEFER, direct.replace("время московское", "МСК+1"),
                      direct.replace("30.01.2030", "28.01.2030")):
            found = recognize((ORDER + other + "\n2. " + NOTICE,))
            self.assertEqual(len(found), 2)
        separate = recognize((ORDER + direct + "\n2. " + SET + ".",))
        self.assertEqual(len(separate), 2)

    def test_service_cannot_resolve_competing_orders_or_conflicting_rooms(self):
        direct = "1. " + SET + " (время московское) в зале 7."
        other = direct.replace("1. ", "2. ").replace("зале 7", "зале 8")
        room = NOTICE[:-1] + " в зале 8."
        self.assertEqual(len(recognize((ORDER + direct + "\n2. " + room,))), 2)
        competing = ORDER + direct + "\n" + other + "\n3. " + NOTICE
        self.assertEqual(len(recognize((competing,))), 3)
        self.assertEqual(len(recognize((ORDER + SET + ".\n2. " + NOTICE,))), 2)

    def test_preliminary_hearing_is_not_an_ordinary_appointment(self):
        both = NOTICE.replace("назначении судебного", "назначении предварительного судебного")
        first = FIRST[:-1] + " (время московское) в зале 7.\n2. "
        appointment, = recognize((ORDER + first + both,))
        self.assertIn("Назначить предварительное", appointment.quote)
        self.assertEqual((appointment.zone, appointment.room), ("Москва", "7"))
        for wording in ("судебное заседание (предварительное)", "предварительное слушание",
                        "предварительное разбирательство", "предварительное рассмотрение"):
            with self.subTest(wording=wording):
                first = SET.replace("судебное заседание", wording)
                order = ORDER + "1. " + first + " (время московское) в зале 7.\n2. "
                found = recognize((order + NOTICE,))
                self.assertEqual(len(found), 2)
                self.assertIn(wording, found[0].quote)
                self.assertIn("известить", found[1].quote)
        late = ORDER + "1. " + SET + " (время московское) в зале 7 (предварительное).\n2. "
        self.assertEqual(len(recognize((late + NOTICE,))), 2)

    def test_service_is_not_a_new_date_without_an_order(self):
        for found, _ in self.results("Ранее суд поручил " + NOTICE):
            self.assertFalse(any(not f.reason for f in found))

    def test_two_named_hearings_one_new_day(self):
        for found, pages in self.results(ORDER + PAIR):
            self.assertEqual([(f.kind, f.day, f.at, f.room, f.reason) for f in found], [
                ("move", NEW, AT, "7", None), ("move", NEW, time(16, 10), "7", None)])
            rows = [dict(action="move", kind="move", page=1, day=NEW.isoformat(), at=t,
                         room="7", zone="", previous="", anchor=PAIR) for t in ("16:00", "16:10")]
            self.assertEqual(assess(rows, found, pages)["outcome"], ["correct", "correct"])

    def test_no_pair_for_alternatives_or_an_unrelated_time(self):
        for body in (PAIR.replace("и в 16", "или в 16"), PAIR.replace("и в 16", "и явку обеспечить в 16"),
                     PAIR.replace("предварительное и судебное", "судебное"),
                     PAIR.replace("и в 16", "и в 15"), PAIR.replace("10 мин.", "00 мин."),
                     PAIR.replace("и в 16", "и по заявлению № 2 в 16"),
                     PAIR.replace("и в 16", "и, если нет возражений, в 16")):
            for found, _ in self.results(ORDER + body):
                self.assertTrue(found)
                self.assertTrue(all(f.reason for f in found))

    def test_day_in_spaced_printer_quotes(self):
        for day in ("“ 30 “", "“30”", "« 30 »", "„30“"):
            self.one("set", ORDER + "Назначить предварительное судебное заседание на "
                     + day + " января 2030 г. на 16 час. 00 мин. в помещении суда, каб. 7.", room="7")

    def test_concrete_second_time_after_permission(self):
        for line in ("Если участвующие лица не возражают, " + RIGHT,
                     "При наличии оснований, предусмотренных законом, " + LATER,
                     "В случае признания дела подготовленным, " + LATER):
            for found, _ in self.results(ORDER + FIRST, "2. " + line):
                first, other = found
                self.assertEqual((first.page, first.day, first.at), (1, NEW, AT))
                self.assertEqual((other.kind, other.page, other.reason),
                                 ("set", 2, "Распоряжение зависит от условия"))
                self.assertIn("16:10", other.quote)

    def test_generic_explanation_and_date_of_statute(self):
        for line in ("Если участвующие лица не возражают, суд вправе завершить "
                     "предварительное судебное заседание и открыть судебное заседание.",
                     "При наличии возражений требование кредитора будет рассмотрено в порядке "
                     "статьи 5 Федерального закона от 01.01.2029 № 1-ФЗ в судебном заседании.",
                     "Истец просит указать, что в случае неявки " + LATER,
                     "Суд не вправе завершить предварительное судебное заседание и открыть "
                     "судебное заседание в тот же день 30.01.2030 в 16:10."):
            for found, _ in self.results(ORDER + line):
                self.assertEqual(found, [])

    def test_short_announcement_with_authority_after_address(self):
        body = ("Предварительное судебное заседание по делу № Д-011/2030 "
                "протокольным определением отложено на 30 января 2030 года в 16 часов 00 минут "
                "в помещении суда, зал 7. (В соответствии с п. 1 постановления Пленума "
                "от 20 декабря 2029 года.)")
        self.one("move", body, room="7")
        for prefix in ("Истец сообщает, что ранее ", "Ранее ", "Было установлено, что "):
            for found, _ in self.results(prefix + body):
                self.assertFalse(any(not f.reason for f in found))

    def test_explicit_minutes_title(self):
        for title in ("П Р О Т О К О Л Ь Н О Е   О П Р Е Д Е Л Е Н И Е",
                      "ПРОТОКОЛ СУДЕБНОГО ЗАСЕДАНИЯ (выписка)",
                      "ВЫПИСКА ИЗ ПРОТОКОЛА СУДЕБНОГО ЗАСЕДАНИЯ г. Луговой Дело № Д-011/2030",
                      "В Ы П И С К А  ИЗ ПРОТОКОЛА (протокольное определение)\n"
                      "судебного заседания по делу № Д-011/2030 г. Луговой"):
            self.one("move", title + "\n«28» января 2030 года.\n" + ORDER + DEFER, previous=OLD)

    def test_history_and_another_application_do_not_supply_previous_date(self):
        for line in ("Представителем в судебном заседании 28 января 2030 года "
                     "устно заявлен отказ от части требований.",
                     "Истец представил протокольное определение 28 января 2030 года.",
                     "Ранее в судебном заседании 28.01.2030 обсуждалось заявление другого кредитора.",
                     "По заявлению № 1 в судебном заседании 28.01.2030 допрошен свидетель."):
            self.one("move", line + "\n" + ORDER + DEFER, previous=None)

    def test_address_initial_and_clerk_office(self):
        self.one("move", ORDER + DEFER + " Заседание состоится в помещении суда по адресу: "
                 "г. Луговой, ул. В. Лугового, д. 8, кабинет № 7, судья Садовый "
                 "(помощник судьи, каб. № 8, тел. 00-00-00).", room="7")

    def test_hall_with_additional_office_number(self):
        self.one("set", ORDER + SET + " в помещении суда по адресу: "
                 "г. Луговой, ул. Набережная р. Ручья, д. 8, зал № 7, каб. 210, этаж 2.", room="7")
        for rest in ("зал 7 или кабинет 210", "зал 7, зал 8", "зал 7, кабинет 8 другого суда"):
            for found, _ in self.results(ORDER + SET + " в здании суда, " + rest + "."):
                self.assertTrue(found[0].reason)

    def test_number_of_hearing_room_after_break(self):
        self.one("break", ORDER + "Объявить перерыв в судебном заседании до "
                 "16 часов 00 минут 30 января 2030 года, помещение 7.", room="7")
        self.one("break", ORDER + "Объявить перерыв в судебном заседании до "
                 "16 часов 00 минут 30 января 2030 года, помещение для ознакомления 7.", room=None)

"""Проверяем исходную ситуацию из задачи на настоящем двухстраничном PDF."""

from datetime import date, time
from io import BytesIO
import unittest

from reportlab.pdfbase import pdfmetrics
from reportlab.pdfbase.ttfonts import TTFont
from reportlab.pdfgen.canvas import Canvas

from reader import read_pdf


def pdf(*pages):
    out = BytesIO()
    pdfmetrics.registerFont(TTFont("Demo", "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf"))
    canvas = Canvas(out, invariant=True)
    for page in pages:
        canvas.setFont("Demo", 10)
        for row, line in enumerate(page.splitlines()):
            if pdfmetrics.stringWidth(line, "Demo", 10) > 515:
                raise ValueError("Слишком длинная строка учебного акта")
            canvas.drawString(40, 790 - 16 * row, line)
        canvas.showPage()
    canvas.save()
    return out.getvalue()


ORDER = ("Перенести судебное заседание с 28 января 2030 года\n"
         "на 30 января 2030 года, 11:00 по Москве, зал 7.")


def romashka():
    return pdf(
        "Д-011/2030. ООО «Ромашка».\n"
        "Заседание назначено на 28 января 2030 года в 10:00.\n"
        "Ответчик просит отложить заседание на 5 февраля 2030 года в 15:00.",
        "ОПРЕДЕЛИЛ:\n" + ORDER,
    )


class Example(unittest.TestCase):
    def test_move_from_pdf(self):
        pages = read_pdf(romashka())
        self.assertEqual(len(pages), 2)
        self.assertIn(ORDER, pages[1])

        from extract import recognize
        for dictionary in (False, True):
            with self.subTest(dictionary=dictionary):
                event, = recognize(pages, dictionary=dictionary)
                self.assertEqual(event.kind, "move")
                self.assertIsNone(event.reason)
                self.assertEqual(event.previous, date(2030, 1, 28))
                self.assertEqual((event.day, event.at), (date(2030, 1, 30), time(11)))
                self.assertEqual((event.zone, event.room), ("Москва", "7"))
                self.assertEqual((event.page, event.quote), (2, ORDER))

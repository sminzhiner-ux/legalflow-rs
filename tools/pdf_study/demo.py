"""Вымышленное определение Д-011/2030 для проверки страницы и цитаты."""

from io import BytesIO
import sys

from reportlab.pdfbase import pdfmetrics
from reportlab.pdfbase.ttfonts import TTFont
from reportlab.pdfgen.canvas import Canvas


def demo(*, recess=False, deadlines=False, clauses=(), case="Д-011/2030", tail=None, hearing=True, initial_eleven=False):
    data = BytesIO()
    for name, font in (("Body", "DejaVuSerif"), ("Label", "DejaVuSans"),
                       ("Heading", "DejaVuSans-Bold")):
        pdfmetrics.registerFont(TTFont(name, f"/usr/share/fonts/truetype/dejavu/{font}.ttf"))
    c = Canvas(data, pagesize=(460, 500), invariant=True)
    c.setTitle("Учебное определение - Д-011/2030")
    c.setAuthor("LegalFlow")

    def line(y, text, font="Body", size=12, color="#1b2a38"):
        if pdfmetrics.stringWidth(text, font, size) > 380:
            raise ValueError("Длинная строка")
        c.setFont(font, size)
        c.setFillColor(color)
        c.drawString(40, y, text)

    for number in (1, 2):
        if number == 2 and len(clauses) > 8:
            extra = (len(clauses) - 8) * 18
            c.setPageSize((460, 500 + extra))
            c.saveState()
            c.translate(0, extra)
        line(454, "LEGALFLOW    /    УЧЕБНЫЙ ПРИМЕР", "Heading", 9, "#15685e")
        c.drawRightString(420, 454, f"{number} / 2")
        c.setStrokeColor("#b6cbc7")
        c.line(40, 439, 420, 439)
        line(391, "Определение о перерыве" if recess else "Определение", "Heading", 22)
        line(364, f"Дело {case}     •     ООО «Ромашка»", "Label", 11, "#526578")
        if number == 1:
            line(293, "УСТАНОВИЛ:", "Heading", 12, "#15685e")
            line(255, "Заседание назначено на 28 января 2030 года")
            line(235, "в 11:00." if initial_eleven else "в 10:00.")
            line(195, "Ответчик просит отложить заседание на 5 февраля")
            line(175, "2030 года в 15:00.")
            if tail == "quoted":
                line(145, "Цитата прежнего акта. ОПРЕДЕЛИЛ:", size=10)
                line(120, "Назначить заседание на 31.01.2030 в 15:00.", size=10)
                line(95, "Судья", size=10)
        else:
            line(293, "ОПРЕДЕЛИЛ:", "Heading", 12, "#15685e")
            if recess:
                line(255, "Объявить перерыв в судебном заседании.")
                line(225, "Судебное заседание будет продолжено 30 января")
                line(205, "2030 года в 16:00 (МСК+1) в зале 3.02.")
            elif hearing:
                line(255, "Перенести судебное заседание с 28 января 2030 года")
                line(235, "на 30 января 2030 года, 11:00 по Москве, зал 7.")
            if deadlines:
                line(198, "Предложить истцу представить расчёт")
                line(180, "не позднее 22 января 2030 года.")
                line(150, "Обязать ответчика представить отзыв")
                line(132, "не позднее 25.01.2030.")
            for index, clause in enumerate(clauses):
                line(198 - 18 * index, clause.strip(), size=10)
        if number == 2 and len(clauses) > 8:
            c.restoreState()
        if number == 2 and tail in ("page", "line", "signature"):
            label = {"page": "Судья", "line": "Приложение.", "signature": "ЭЛЕКТРОННАЯ ПОДПИСЬ: МАРКЕР."}
            line(105, label[tail], size=10)
            if tail == "line":
                line(85, "Банковские реквизиты. Закрытый маркер.", size=10)
        c.line(40, 66, 420, 66)
        if number == 1 or tail != "unclear":
            line(42, "Дело и все обстоятельства вымышлены.", "Label", 9, "#526578")
        c.showPage()
    if tail == "foreign":
        line(425, "Приложение. Дело Д-012/2030.", size=10)
        line(390, "Назначить заседание на 31 января 2030 года в 15:00 по Москве.", size=9)
        c.showPage()
    if tail == "page":
        line(425, "Приложение. Закрытый маркер.", size=10)
        line(385, "Банковские реквизиты.", size=10)
        line(365, "Предложить истцу представить отзыв не позднее 24.01.2030.", size=10)
        c.showPage()
    c.save()
    return data.getvalue()


if __name__ == "__main__":
    sys.stdout.buffer.write(demo(recess="--break" in sys.argv, deadlines="--deadlines" in sys.argv,
                                 initial_eleven="--initial-eleven" in sys.argv))

"""Только заданные ответы на вымышленной карточке одной учебной установки."""
from datetime import datetime, timezone
import json
from pathlib import Path
import shutil
import sys
from tempfile import NamedTemporaryFile

CONTROL = Path("/control")
MAIL = Path("/mail")
PAGES = Path("/pages")


def install(data, destination):
    with NamedTemporaryFile(dir=destination.parent, delete=False) as part:
        part.write(data)
    Path(part.name).replace(destination)


def letter():
    # В первой проверке с телефона ящик файловый. Список
    # публикуем только после записи письма и вложения.
    if (MAIL / "inbox.json").read_text() != "[]":
        raise ValueError
    for side in ("2.headers", "2.txt"):
        shutil.copyfile(CONTROL / side, MAIL / side)
    shutil.copyfile(CONTROL / "phone.pdf", MAIL / "2.pdf")
    now = datetime.now(timezone.utc).isoformat()
    item = {"uid": 2, "from": "guard@arbitr.ru", "dkim": "arbitr.ru", "received_at": now}
    install(json.dumps([item]).encode(), MAIL / "inbox.json")


LATER = """    <li id="a42" class="hearing">
      <time>2030-01-16</time> <b>Определение об отложении</b> <em>2030-01-16</em>
      <section data-session="session" data-order="3">
        <strong>Перенесено</strong> <time>2030-01-31 14:30</time> <span>Europe/Moscow</span> <i>зал 7</i>
      </section>
    </li>
"""
CANCEL = """    <li id="a43" class="hearing">
      <time>2030-01-17</time> <b>Судебное заседание отменено</b> <em>2030-01-17</em>
      <section data-session="session" data-order="4">
        <strong>Отменено</strong>
      </section>
    </li>
"""


def add(page, size, item):
    old = f'data-total="{size}"'
    if page.count(old) != 1 or page.count("</ol>") != 1:
        raise ValueError
    return page.replace(old, f'data-total="{size + 1}"').replace("</ol>", item + "</ol>")


def week(phase):
    # Изменять можно только заранее согласованную последовательность карточек.
    path = PAGES / "romashka11.first.demo.html"
    before = path.read_text()
    published = (CONTROL / "published.html").read_text()
    later = add(published, 41, LATER)
    challenge = (CONTROL / "challenge.html").read_text()
    source, result = {
        "challenge-on": (published, challenge),
        "challenge-off": (challenge, published),
        "later": (published, later),
        "cancel": (later, add(later, 42, CANCEL)),
    }[phase]
    if before != source:
        raise ValueError("Сначала сверьте предыдущее состояние учебной карточки.")
    install(result.encode(), path)

def main(phase, variant):
    if phase == "week":
        week(variant)
        return
    if phase == "letter" and variant == "chat":
        letter()
        return
    if phase not in ("initial", "published", "challenge", "phone"):
        raise ValueError
    if phase == "phone":
        if variant != "chat" or any(MAIL.iterdir()):
            raise ValueError
        install(b"[]", MAIL / "inbox.json")
        phase = "initial"
    if phase == "published":
        if variant not in ("chat", "move", "orders"):
            raise ValueError
        name = "phone" if variant == "chat" else variant
        path = PAGES / "romashka11/a41"
        path.mkdir(parents=True)
        with (path / "move.pdf").open("xb") as out, (CONTROL / (name + ".pdf")).open("rb") as source:
            shutil.copyfileobj(source, out)
    page = (CONTROL / (phase + ".html")).read_text()
    if variant == "chat" and phase != "challenge":
        if page.count("2030-01-28 11:00") != 1:
            raise ValueError
        page = page.replace("2030-01-28 11:00", "2030-01-28 10:00")
    install(page.encode(), PAGES / "romashka11.first.demo.html")


if __name__ == "__main__":
    main(*sys.argv[1:])

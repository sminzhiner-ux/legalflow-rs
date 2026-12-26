"""Общие проверки сценария IMAP, учебной модели и Telegram, без внешних зависимостей."""
import json
import time

from demo_ai_service import report
from demo_telegram import key


def until(predicate):
    for _ in range(220):
        if predicate():
            return
        time.sleep(0.025)
    raise AssertionError("Ожидаемое задание не завершилось")


def done(exe, root):
    return all(row["результат"] != "Нет подтверждённого результата"
               for row in report(exe, root)["задания"])


def by_ai(file):
    assert file.count("BEGIN:VEVENT") == 1 and "VALARM" not in file
    return file.index("DESCRIPTION:") < file.index("UID:")


def answer(task, mode):
    (page, text), = task["pages"]
    assert page == 2 and "ОПРЕДЕЛИЛ" in text and "Перенести" in text
    assert all(word not in text for word in ("просит", "Ромашка", "УСТАНОВИЛ", "5 февраля"))
    hearing = dict(kind="move", page=2, day="2030-01-30", at="11:00:00",
                   quote="Перенести судебное заседание с 28 января 2030 года на 30 января 2030 года, 11:00 по Москве, зал 7.")
    ours = dict(role="истец", action="представить расчёт", page=2, day="2030-01-22",
                quote="Предложить истцу представить расчёт не позднее 22 января 2030 года.")
    other = dict(role="ответчик", action="представить отзыв", page=2, day="2030-01-25",
                 quote="Обязать ответчика представить отзыв не позднее 25.01.2030.")
    value = dict(hearings=[hearing], orders=[ours, other])
    if mode == "time":
        hearing["at"] = "15:00:00"
    if mode == "quote":
        ours["quote"] = "private-reply"
    if mode == "page":
        other["page"] = 1
    if mode == "party":
        other["role"] = "истец"
    if mode == "array":
        value = [value["hearings"], value["orders"]]
    if mode == "empty":
        value["orders"] = []
    return json.dumps(value, ensure_ascii=False)


def start(chat):
    party, = chat.tick("/lf40 Д-011/2030")
    choice, = chat.tick(key(party, "Ромашка"))
    summary, = chat.tick(key(choice, "Взять на контроль"))
    assert "Первая сводка" in summary["text"] and "28.01.2030" in summary["text"]
    return summary


def event(part, expected_ai):
    model_file = by_ai(part)
    if expected_ai is not None:
        assert model_file == expected_ai
    assert part.count("BEGIN:VEVENT") == part.count("END:VEVENT") == 1
    assert part.count("BEGIN:VCALENDAR") == part.count("END:VCALENDAR") == 1
    raw = part.split("BEGIN:VEVENT\r\n")[1].split("END:VEVENT\r\n")[0]
    rows = [line.split(":", 1) for line in raw.splitlines()]
    fields = dict(rows)
    assert len(rows) == len(fields)
    assert fields["CLASS"] == "PRIVATE" and fields["UID"].endswith("@legalflow.invalid")
    assert "Д-011/2030" in part
    return fields

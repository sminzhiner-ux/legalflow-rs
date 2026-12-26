"""Расчёт по записям владельца. Без базы LegalFlow и внешней связи."""
from datetime import datetime, timedelta, timezone
import json
from pathlib import Path
import sys

MSK = timezone(timedelta(hours=3))
# День, время действия, крайний срок и значение на телефоне по Москве.
EVENTS = {
    "Сводка при взятии на контроль": (1, "09:00", "09:10", "2030-01-28 11:00"),
    "Перенос из письма и КАД": (1, "10:00", "10:05", "2030-01-30 11:00"),
    "Перенос без определения": (5, "11:45", "12:10", "2030-01-31 14:30"),
    "Отмена": (6, "11:45", "12:10", None),
}
PREPARE = (
    "Разрешены отдельная установка и подключения",
    "Установка на Synology, песочница, права и часы проверены",
    "Открыт сохранённый акт и проверена местная копия после восстановления",
    "Отдельный IMAP проверен, флаги и экземпляры писем сверены",
    "Изоляция ИИ и разрешённые получатели проверены",
    "Передача бота и возврат согласованы, второго получателя нет",
    "Подтверждены привязка, отзыв и отказ старой кнопки",
    "Телефон получил один перенос и открыл 30 января в 11:00 МСК",
    "ИИ создал файл, программная замена проверена отдельно",
    "Подтверждены сроки 22 и 25 января, исправление и отмена",
    "Имитация задержки при отмене пройдена отдельно на устройстве",
)
CONTROL = (
    "После возврата IMAP проверены пропуски",
    "Во время паузы КАД почта продолжала работать",
    "Пауза снята после решения владельца и успешного повтора",
    "После перезапуска проверены пропуски",
    "Перенос из двух источников дал один оригинал",
    "Старая кнопка после отмены не выдала файл",
    "Состав последней копии проверен в отдельном каталоге без отправки",
    "Позиции чата, неизвестные передачи и план возврата сверены",
)
EVENT_FIELDS = ("Сообщений", "Первый текст", "Файлов", "Первый файл",
                "Открыто на телефоне", "Дата на телефоне", "Часовой пояс верен",
                "Источник файла", "ИИ был доступен и разрешён", "Содержание и версия верны",
                "Без подтверждения", "Уточнений", "Исправлений")
DAY = ("Время местной копии", "Последнее подтверждение вне NAS", "Пик памяти МиБ",
       "Процессорное время в секундах", "Непроверенных дел к концу периода")
AI = ("Обращений", "Из них в облако", "При неизменном повторе", "Время в мс",
      "Токенов на входе", "Токенов на выходе")
ACTIONS = {
    "IMAP снова работает": (2, "09:05", "09:10"),
    "Сверка после перезапуска": (3, "12:05", "12:15"),
    "Первое предупреждение КАД": (4, "11:45", "12:10"),
    "КАД снова проверен": (4, "12:20", "12:30"),
}


def blank(keys):
    return dict.fromkeys(keys)


def form():
    return {
        "Вид": "без результата", "Дата начала МСК": None, "Окончание наблюдения": None,
        "До недели": blank(PREPARE), "События": {name: blank(EVENT_FIELDS) for name in EVENTS},
        "Возврат источников": blank(ACTIONS), "Предупреждений КАД": None,
        "Сверка": blank(CONTROL), "Задержка реального Telegram подтверждена": None,
        "Вмешательств разработчика": None, "Проверка внешнего восстановления": None,
        "ИИ": {name: blank(AI) for name in ("Разбор акта", "Календарь")},
        "Дни": {str(day): blank(DAY) for day in range(1, 9)},
    }


def require(value):
    if not value:
        raise ValueError


def unique(pairs):
    result = dict(pairs)
    require(len(pairs) == len(result))
    return result


def shape(value, sample):
    if isinstance(sample, dict):
        require(type(value) is dict and value.keys() == sample.keys())
        for key in sample:
            shape(value[key], sample[key])
    else:
        require(value is None or type(value) in (str, int, bool))


def number(value):
    require(value is None or (type(value) is int and 0 <= value < 10**12))
    return value


def flag(value):
    require(value is None or type(value) is bool)
    return value is True


def moment(value):
    if value is None:
        return None
    parsed = datetime.strptime(value, "%Y-%m-%d %H:%M").replace(tzinfo=MSK)
    require(parsed.strftime("%Y-%m-%d %H:%M") == value)
    return parsed


def window(start, day, clock):
    return (start + timedelta(days=day - 1)).replace(hour=int(clock[:2]), minute=int(clock[3:]))


def stamp(value):
    return value.strftime("%Y-%m-%d %H:%M")


def event_result(row, start, end, plan):
    day, when, due, expected = plan
    begin = window(start, day, when)
    limit = window(start, day, due)
    messages = number(row["Сообщений"])
    files = number(row["Файлов"])
    unknown = number(row["Без подтверждения"])
    questions = number(row["Уточнений"])
    edits = number(row["Исправлений"])
    text = moment(row["Первый текст"])
    file = moment(row["Первый файл"])
    opened = moment(row["Открыто на телефоне"])
    shown = moment(row["Дата на телефоне"])
    correct = flag(row["Содержание и версия верны"])
    model = flag(row["ИИ был доступен и разрешён"])
    zone = flag(row["Часовой пояс верен"])
    source = row["Источник файла"]
    require(source in (None, "ИИ", "Программа"))
    good = messages == 1 and files == int(expected is not None) and unknown == 0 and correct
    got = text is not None and begin <= text <= end
    if expected:
        got = got and file is not None and begin <= file <= end
        good = (good and zone and shown == moment(expected) and opened is not None and file is not None
                and file <= opened <= end and row["ИИ был доступен и разрешён"] is not None
                and source == ("ИИ" if model else "Программа"))
    else:
        good = good and all(row[key] is None for key in EVENT_FIELDS[3:9])
    late = any(x and x > limit for x in (text, file))
    good = good and got and not late
    incomplete = not got or any(row[k] is None for k in ("Сообщений", "Файлов", "Содержание и версия верны",
                                                          "Без подтверждения", "Уточнений", "Исправлений"))
    if expected:
        incomplete = incomplete or any(row[k] is None for k in EVENT_FIELDS[3:9])
    return {
        "Предел МСК": stamp(limit),
        "Потеря сообщения": messages == 0,
        "Потеря файла": expected is not None and files == 0,
        "Нет полной отметки": incomplete,
        "Содержание или версия требуют сверки": not correct,
        "Опоздание": late,
        "Файл на телефоне не проверен": bool(expected and (not opened or not file or not file <= opened <= end)),
        "Дата или часовой пояс требуют сверки": bool(expected and (not zone or shown != moment(expected))),
        "Нарушен порядок выбора ИИ": bool(expected and source and row["ИИ был доступен и разрешён"] is not None
                                            and (source == "ИИ") != model),
        "Лишних сообщений": max(0, (messages or 0) - 1),
        "Лишних файлов": max(0, (files or 0) - int(expected is not None)),
        "Верно и вовремя": good,
        "Без помощи": good and questions == edits == 0,
    }


def total(rows, key):
    values = [number(row[key]) for row in rows.values()]
    return None if None in values else sum(values)


def checks(rows):
    return [key for key, value in rows.items() if not flag(value)]


def evaluate(data, now):
    shape(data, form())
    kind = data["Вид"]
    require(kind in ("с устройства", "имитация", "без результата"))
    before = checks(data["До недели"])
    base = {"Вид": kind, "До недели требуют подтверждения": before,
            "Наблюдение завершено": False, "Ожидалось событий": len(EVENTS)}
    if data["Дата начала МСК"] is None:
        return base
    start = moment(data["Дата начала МСК"] + " 09:00")
    end = start + timedelta(days=7)
    finished = moment(data["Окончание наблюдения"])
    duration = finished is not None and end <= finished <= now
    cutoff = min(end, now, finished or end)
    base["Наблюдение завершено"] = kind == "с устройства" and duration
    base["Конец 168 часов МСК"] = stamp(end)
    events = data["События"]
    results = {name: event_result(events[name], start, cutoff, plan) for name, plan in EVENTS.items()}
    counts = {key: sum(row[key] for row in results.values()) for key in next(iter(results.values()))
              if key != "Предел МСК"}
    for key in ("Уточнений", "Исправлений", "Без подтверждения"):
        counts[key] = total(events, key)
    counts["Без помощи, %"] = round(100 * counts["Без помощи"] / len(EVENTS), 1)
    unresolved = checks(data["Сверка"])
    for name, (day, low, high) in ACTIONS.items():
        actual = moment(data["Возврат источников"][name])
        if not actual or not window(start, day, low) <= actual <= min(window(start, day, high), cutoff):
            unresolved.append(name)
    if number(data["Предупреждений КАД"]) != 1:
        unresolved.append("Одно предупреждение КАД")
    developers = number(data["Вмешательств разработчика"])
    days = data["Дни"]
    local, external, resources, gaps = [], [], [], []
    last = None
    for day, info in days.items():
        opened = window(start, int(day), "00:00")
        copied = moment(info["Время местной копии"])
        other = moment(info["Последнее подтверждение вне NAS"])
        if not copied or copied.date() != opened.date() or not start <= copied <= cutoff:
            local.append(day)
        if not other or other.date() != opened.date() or not start <= other <= cutoff:
            external.append(day)
        if other and other.date() <= opened.date() and other <= cutoff:
            last = max(other, last) if last else other
        if None in (number(info["Пик памяти МиБ"]), number(info["Процессорное время в секундах"])):
            resources.append(day)
        if number(info["Непроверенных дел к концу периода"]) != 0:
            gaps.append(day)
    models = data["ИИ"]
    consumed = {key: total(models, key) for key in AI}
    for row in models.values():
        calls, cloud, repeats = (row[k] for k in AI[:3])
        if calls is not None:
            require((cloud or 0) <= calls and (repeats or 0) <= calls)
    if consumed["При неизменном повторе"] != 0:
        unresolved.append("Нет повторного обращения к ИИ")
    if None in (consumed["Обращений"], consumed["Из них в облако"], consumed["Время в мс"]):
        unresolved.append("Расход и время ИИ")
    created = sum(row["Источник файла"] == "ИИ" for row in events.values())
    if created > (models["Календарь"]["Обращений"] or 0):
        unresolved.append("Источник календаря и число обращений")
    flag(data["Задержка реального Telegram подтверждена"])
    if kind != "с устройства":
        require(data["Задержка реального Telegram подтверждена"] is not True)
    flag(data["Проверка внешнего восстановления"])
    base.update({
        "События": results, "Итоги по делу": counts, "Нужна сверка": unresolved,
        "Вмешательств разработчика": developers, "Без вмешательства разработчика": kind == "с устройства" and duration and developers == 0,
        "ИИ": consumed, "Дни без подтверждения местной копии": local,
        "Дни без нового подтверждения вне NAS": external,
        "Последнее подтверждение вне NAS": stamp(last) if last else None,
        "Проверка внешнего восстановления": data["Проверка внешнего восстановления"],
        "Дни без замера нагрузки": resources,
        "Пик памяти МиБ": None if resources else max(row["Пик памяти МиБ"] for row in days.values()),
        "Процессорное время в секундах": total(days, "Процессорное время в секундах"),
        "Дни с пропусками или без сверки": gaps,
        "Задержка реального Telegram подтверждена": data["Задержка реального Telegram подтверждена"],
    })
    return base


def main(args):
    if args == ["page"]:
        template = Path(__file__).with_name("week.template.html").read_text(encoding="utf-8")
        require(template.count("__BLANK__") == 1)
        print(template.replace("__BLANK__", json.dumps(form(), ensure_ascii=False).replace("<", "\\u003c")))
        return
    if args == ["form"]:
        result = form()
    elif args == ["report"]:
        raw = sys.stdin.buffer.read(65537)
        require(len(raw) <= 65536)
        result = evaluate(json.loads(raw, object_pairs_hook=unique), datetime.now(MSK))
    else:
        raise ValueError
    print(json.dumps(result, ensure_ascii=False, indent=2))


if __name__ == "__main__":
    try:
        main(sys.argv[1:])
    except (TypeError, ValueError, OverflowError, RecursionError, OSError, KeyError):
        sys.exit("Не удалось посчитать отчёт. Сверьте состав полей, московские даты и значения по инструкции.")

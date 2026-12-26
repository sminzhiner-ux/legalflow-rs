"""Фиксированный знаменатель, неуспешные исходы и роль подтверждения с телефона."""
from copy import deepcopy
from datetime import timedelta
import json
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "dsm/kit"))
import measure as m

BEGIN = m.moment("2027-01-15 09:00")
END = BEGIN + timedelta(days=7)


def example():
    data = m.form()
    data["Вид"] = "имитация"
    data["Дата начала МСК"] = "2027-01-15"
    data["Окончание наблюдения"] = m.stamp(END)
    data["Предупреждений КАД"] = 1
    data["Вмешательств разработчика"] = 0
    for key in ("До недели", "Сверка"):
        data[key] = dict.fromkeys(data[key], True)
    for name, info in data["События"].items():
        day, _, limit, expected = m.EVENTS[name]
        at = m.window(BEGIN, day, limit)
        info.update({"Сообщений": 1, "Первый текст": m.stamp(at), "Файлов": int(bool(expected)),
                     "Содержание и версия верны": True, "Уточнений": 0, "Исправлений": 0, "Без подтверждения": 0})
        if expected:
            info.update({"Первый файл": m.stamp(at), "Дата на телефоне": expected, "Часовой пояс верен": True,
                         "Открыто на телефоне": m.stamp(at + timedelta(hours=1)),
                         "Источник файла": "ИИ", "ИИ был доступен и разрешён": True})
    for name, (day, _, due) in m.ACTIONS.items():
        data["Возврат источников"][name] = m.stamp(m.window(BEGIN, day, due))
    for day, info in data["Дни"].items():
        info.update({"Время местной копии": m.stamp(m.window(BEGIN, int(day), "10:00" if day == "1" else "00:01")),
                     "Пик памяти МиБ": 128, "Процессорное время в секундах": 30,
                     "Непроверенных дел к концу периода": 0})
    for name, info in data["ИИ"].items():
        info.update({"Обращений": 3 if name == "Календарь" else 1,
                     "Из них в облако": 0, "При неизменном повторе": 0, "Время в мс": 123})
    return data


def reject(call):
    try:
        call()
    except (TypeError, ValueError):
        return
    raise AssertionError("Требовался отказ при некорректном заполнении")


def checks_before_start():
    form = m.form()
    flags = form["До недели"]
    flags["Пришло одно сообщение с обеими датами переноса"] = True
    flags["Получен один обновлённый файл на телефоне"] = True
    flags["Файл создан подключённым ИИ"] = False
    result = m.evaluate(form, END)
    assert result["До недели"]["Нет"] == ["Файл создан подключённым ИИ"]
    assert "На телефоне открыт перенос на 30 января в 11:00 МСК" in result["До недели"]["Нет отметки"]
    assert len(result["До недели"]["Да"]) == 2 and not result["Наблюдение завершено"]
    assert "Итоги по делу" not in result
    form["События"]["Отмена"]["Сообщений"] = -1
    reject(lambda: m.evaluate(form, END))
    form = m.form()
    form["Вид"] = "имитация"
    form["Задержка реального Telegram подтверждена"] = True
    reject(lambda: m.evaluate(form, END))


def one_problem():
    def expect_three(data):
        result = m.evaluate(data, END)
        assert result["Ожидалось событий"] == 4 and result["Итоги по делу"]["Без помощи, %"] == 75

    for key in m.FOLLOW_UP.values():
        for value in (False, None):
            data = example()
            data["Сверка"][key] = value
            expect_three(data)
    data = example()
    data["События"]["Отмена"].update({"Сообщений": 0, "Первый текст": None})
    expect_three(data)
    data = example()
    data["События"]["Отмена"]["Исправлений"] = 1
    expect_three(data)
    data = example()
    move = data["События"]["Перенос из письма и КАД"]
    move.update({"Первый текст": "2027-01-15 10:05", "Первый файл": "2027-01-15 10:05"})
    assert m.evaluate(data, END)["Итоги по делу"]["Без помощи, %"] == 100
    move["Первый файл"] = "2027-01-15 10:06"
    expect_three(data)
    data = example()
    data["Дни"]["4"]["Процессорное время в секундах"] = None
    result = m.evaluate(data, END)
    assert result["Пик памяти МиБ"] == 128 and result["Процессорное время в секундах"] is None
    assert result["Дни без замера процессорного времени"] == ["4"]
    data = example()
    data["Дни"]["5"]["Пик памяти МиБ"] = None
    result = m.evaluate(data, END)
    assert result["Пик памяти МиБ"] is None and result["Процессорное время в секундах"] == 240


def check():
    checks_before_start()
    one_problem()
    assert not m.evaluate(m.form(), END)["Наблюдение завершено"]
    data = example()
    result = m.evaluate(data, END)
    assert result["Итоги по делу"]["Без помощи, %"] == 100 and result["Ожидалось событий"] == 4
    assert not result["Наблюдение завершено"] and not result["Нужна сверка"]
    assert result["ИИ"]["Токенов на входе"] is None and result["ИИ"]["Обращений"] == 4
    assert result["Последнее подтверждение вне NAS"] is None
    assert not result["Дни без подтверждения местной копии"]
    assert result["Задержка реального Telegram подтверждена"] is None
    real = deepcopy(data)
    real["Вид"] = "с устройства"
    assert not m.evaluate(real, END - timedelta(minutes=1))["Наблюдение завершено"]
    assert m.evaluate(real, END)["Наблюдение завершено"]
    early = deepcopy(real)
    early["Окончание наблюдения"] = "2027-01-16 10:12"
    result = m.evaluate(early, END)
    assert not result["Наблюдение завершено"] and result["Итоги по делу"]["Без помощи, %"] == 50
    assert "Сверка после перезапуска" in result["Нужна сверка"]
    assert result["Дни без подтверждения местной копии"] == ["3", "4", "5", "6", "7", "8"]
    mixed = deepcopy(data)
    mixed["Задержка реального Telegram подтверждена"] = True
    reject(lambda: m.evaluate(mixed, END))
    mixed = deepcopy(data)
    mixed["ИИ"]["Календарь"]["Обращений"] = 1
    assert "Источник календаря и число обращений" in m.evaluate(mixed, END)["Нужна сверка"]
    mixed["События"]["Перенос без определения"]["Источник файла"] = None
    assert m.evaluate(mixed, END)["Итоги по делу"]["Нет полной отметки"] == 1
    replacement = deepcopy(data)
    replacement["События"]["Перенос из письма и КАД"].update(
        {"Источник файла": "Программа", "ИИ был доступен и разрешён": False})
    assert m.evaluate(replacement, END)["Итоги по делу"]["Без помощи, %"] == 100
    real["Вмешательств разработчика"] = 1
    assert not m.evaluate(real, END)["Без вмешательства разработчика"]
    first, move, late, cancelled = data["События"].values()
    move["Уточнений"] = 5
    move["Исправлений"] = 1
    counted = m.evaluate(data, END)["Итоги по делу"]
    assert counted["Без помощи, %"] == 75 and counted["Уточнений"] == 5 and counted["Исправлений"] == 1
    first["Первый файл"] = "2027-01-15 09:11"
    move["Сообщений"] = 2
    late.update({"Первый текст": None, "Первый файл": None, "Сообщений": 0, "Файлов": 0})
    cancelled.update({"Файлов": 1, "Без подтверждения": 1})
    problems = m.evaluate(data, END)["Итоги по делу"]
    assert problems["Лишних сообщений"] == problems["Лишних файлов"] == problems["Без подтверждения"] == 1
    assert problems["Опоздание"] == problems["Потеря сообщения"] == problems["Потеря файла"] == 1
    assert problems["Верно и вовремя"] == problems["Без помощи"] == 0
    for key, value in [("Часовой пояс верен", False), ("Открыто на телефоне", None),
                       ("Дата на телефоне", "2030-01-30 08:00"), ("Без подтверждения", 1),
                       ("Источник файла", "Программа"), ("Сообщений", None)]:
        other = example()
        other["События"]["Перенос из письма и КАД"][key] = value
        assert m.evaluate(other, END)["Итоги по делу"]["Без помощи, %"] == 75
    data = example()
    data["ИИ"]["Разбор акта"]["При неизменном повторе"] = 1
    data["Дни"]["2"]["Время местной копии"] = "2027-01-15 23:59"
    data["События"]["Отмена"]["Исправлений"] = None
    result = m.evaluate(data, END)
    assert result["Нужна сверка"] and result["Дни без подтверждения местной копии"] == ["2"]
    assert result["Итоги по делу"]["Исправлений"] is None
    for invalid in (-1, True, "1", 1.0):
        data["Предупреждений КАД"] = invalid
        reject(lambda: m.evaluate(data, END))
    data = example()
    del data["События"]["Отмена"]
    reject(lambda: m.evaluate(data, END))
    reject(lambda: json.loads('{"a": 0, "a": 1}', object_pairs_hook=m.unique))
    print("Проверены пропуски, опоздание, дубли, исправления, подтверждения и незавершённая неделя.")


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError
    check()

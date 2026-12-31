"""Независимая сверка восстановленного учебного дела. Без отправки и доступа к копии."""
import hashlib
import json
from pathlib import Path
import sqlite3
import subprocess
import sys

sys.path.insert(0, "/control")
from backup import restrict
from measure import EVENTS, moment

DB = Path("/state/db")
LINK = "https://kad.arbitr.ru/Card/romashka11.first.demo"
ACTS = ("a40", "a41", "a42", "a43")


def week_deliveries(db, hearing):
    """Восстанавливаем связь подтверждений с датами по журналу учебной недели."""
    def check(ok, hint):
        if not ok:
            sys.exit("Сверьте автоматические отправки. " + hint)

    # Предупреждения службы без карточки и отказы до успешного повтора
    # не являются отдельными доставленными изменениями по делу.
    rows = db.execute("""
        SELECT d.id, d.card, d.body, m.attempt, m.planned, a.calendar_label, r.payload,
               a.outcome='accepted' AND a.recipient=d.recipient AND r.hearing=?
        FROM dispatches d
        LEFT JOIN members m ON m.dispatch=d.id
        LEFT JOIN attempts a ON a.id=m.attempt
        LEFT JOIN reports r ON r.id=a.report_id
        WHERE d.card!='' AND d.outcome='accepted' ORDER BY d.id
    """, (hearing,)).fetchall()
    check(len(rows) == len(EVENTS) == len(ACTS) == len({row[0] for row in rows}),
          "Ожидаются четыре сообщения по делу, каждое об одном заседании.")
    files = [attempt for attempt, in db.execute(
        "SELECT attempt FROM file_calls WHERE outcome='accepted' ORDER BY id")]
    check(files == [row[3] for row in rows[:-1]],
          "К сводке и каждому переносу нужен один файл в том же порядке. К отмене файла быть не должно.")

    previous = None
    for row, event, act in zip(rows, EVENTS.values(), ACTS, strict=True):
        _, card, body, _, planned, issued, payload, linked = row
        check(card == LINK and linked, "Проверьте дело и связь сообщения с заседанием.")
        report = json.loads(payload)
        check(report.get("act_id") == act, "Сверьте связь каждого сообщения со своим судебным актом.")
        decision = report.get("decision") or {}
        date = moment(event[3])
        if date is None:
            check(decision.get("kind") == "cancelled" and planned is None and issued is None
                  and f"Отменено заседание {previous}" in body,
                  "Сверьте отменённое время и отсутствие вложения.")
            continue
        label = date.strftime("%d.%m.%Y %H:%M") + " по времени суда (UTC+03:00)"
        check(decision.get("kind") == "scheduled" and decision.get("zone") == "Europe/Moscow"
              and decision.get("local") == date.strftime("%Y-%m-%dT%H:%M:%S")
              and planned and planned.startswith(label) and issued == planned,
              "Сверьте дату и часовой пояс в задании и записи о передаче файла.")
        if previous is None:
            check("Первая сводка" in body and f"Заседание · {label}" in body,
                  "Сверьте время первого назначения.")
        else:
            check(f"Было {previous}" in body and f"Стало {label}" in body,
                  "Сверьте обе даты переноса и порядок сообщений.")
        previous = label


def week_state(db, one, chat, case, receipts, letters):
    # Сохранившаяся привязка не разрешает продолжать отправку из копии.
    assert not Path("/settings/rights").exists()
    assert one("SELECT key FROM cases") == LINK
    policy = chat["policy"]
    assert policy["owner"] == policy["private_chat"] > 0
    assert set(policy["cases"]) == {LINK}
    grant = policy["cases"][LINK]
    assert grant["subscribed"] and grant["since"] >= policy["since"] > 0
    if chat["mock"]:
        assert policy["owner"] == 17 and grant["since"] == policy["since"] == 100
    else:
        assert policy["since"] > 100
    info = json.loads(subprocess.check_output(["/legalflow", "service-info", "--db", DB]))
    assert info["пауза_кад"] is None and not info["неизвестная_доставка"]
    assert info["чат"]["позиция"] > 0 and not info["чат"]["обработка"]
    assert not info["чат"]["без_подтверждения"] and not info["чат"]["ожидают"]
    assert info["автоматическая_доставка"] == {
        "есть_задания_на_текст": False, "файлы_заседаний": 0, "файлы_поручений": 0,
    }
    assert one("SELECT count(*) FROM notices WHERE pending=1") == 0
    assert one("SELECT count(*) FROM pending") == 0
    assert case["mode"] == "monitor" and case["profile"]["number"] == "Д-011/2030"
    if json.loads(one("SELECT state FROM hearings")) != "Cancelled":
        sys.exit("В копии нет отмены. Сверьте дату снимка и последнее событие в карточке.")
    week_deliveries(db, one("SELECT key FROM hearings"))
    entries = case["kad"]["entries"]
    assert len(entries) == 43 and set(ACTS) <= {e["event"]["id"] for e in entries}
    # До повтора седьмого дня получены три экземпляра, после него - четыре.
    assert letters == receipts and len(letters) in (3, 4)
    # Ответы по кнопке не входят в журнал автоматической доставки.
    if chat["requests"] or len(receipts) == 4:
        if len(chat["requests"]) != 1 or chat["requests"][0]["file"] is not False:
            sys.exit("Сверьте выдачу по кнопке. Ожидается одно напоминание об отмене без файла.")
        reminder, = chat["requests"]
        assert reminder["result"] == "Принято"
        assert reminder["hearing"] == json.loads(one("SELECT identity FROM hearings"))
        assert reminder["label"] == "Заседание отменено. Проверьте прежнюю запись в календаре."
    documents = case["archive"]["entries"]
    assert len(documents) == len(letters) + 1 and sum(not d.get("mail") for d in documents) == 1
    assert all(d["event"].rsplit(":", 1)[-1] == "a41" for d in documents)
    count = subprocess.check_output(["/legalflow", "trial-originals", "--db", DB, "--case-dir", "/archive"])
    assert json.loads(count) == 1


def inspect(week):
    with sqlite3.connect("file:/state/db?mode=ro", uri=True) as db:
        restrict(db)

        def one(sql):
            (value,), = db.execute(sql).fetchall()
            return value

        chat = json.loads(one("SELECT state FROM telegram"))
        assert one("SELECT length(stamp) FROM mailbox") > 0
        receipts = {uid for uid, in db.execute("SELECT uid FROM mail_receipts")}
        assert one("SELECT COUNT(*) FROM dispatches WHERE outcome='unknown'") == 0
        assert one("SELECT COUNT(*) FROM file_calls WHERE outcome='unknown'") == 0
        assert one("SELECT COUNT(*) FROM order_calls WHERE outcome='unknown'") == 0
        assert one("SELECT COUNT(*) FROM file_calls WHERE outcome='accepted'") >= 1
        case = json.loads(one("SELECT payload FROM cases"))
        assert len(case["mail"]["entries"]) == 1
        documents = case["archive"]["entries"]
        letters = {row["mail"]["uid"] for row in documents if row.get("mail")}
        if week:
            week_state(db, one, chat, case, receipts, letters)
        else:
            rights = json.loads(Path("/settings/rights").read_text())
            assert chat["mock"] and chat["policy"] == rights
            assert chat["offset"] > 300 and chat["pending"] is None and not chat["uncertain"]
            assert len(case["kad"]["entries"]) == 41
            assert len(receipts) == 1 + len(letters) and letters < receipts
        (pdf,) = Path("/archive").rglob("*.pdf")
        assert pdf.is_file() and not pdf.is_symlink()
        sha = hashlib.sha256(pdf.read_bytes()).hexdigest()
        assert len(documents) >= 2 and all(row["file"]["sha256"] == sha and row["file"]["path"] == str(pdf.relative_to("/archive")) for row in documents)
        text = subprocess.check_output(["pdftotext", "-f", "2", "-l", "2", pdf, "-"],
                                       stderr=subprocess.DEVNULL).decode()
        assert "Перенести" in text and "11:00" in text and "30 января" in text
        orders = {(item["role"], item["day"], item["page"]) for doc in documents
                  for item in doc["pdf"].get("instructions", [])}
        if week:
            assert not orders
        else:
            assert len(letters) == (1 if orders else 2)
        if orders:
            assert orders == {("истец", "2030-01-22", 2), ("ответчик", "2030-01-25", 2)}
            assert one("SELECT ticket FROM order_calls WHERE outcome='accepted'").endswith(".2030-01-22")
            assert "22 января" in text and "25.01.2030" in text
        else:
            assert one("SELECT COUNT(*) FROM order_calls") == 0
        identity = json.loads(one("SELECT identity FROM hearings"))
        scenario = Path("/tmp/hearing.json")
        # Проверяем до 28 января, чтобы отказ нельзя было объяснить прошедшей датой.
        at = "2030-01-23T06:00:00Z" if week else "2030-01-15T16:00:00Z"
        scenario.write_text(json.dumps(dict(as_of=at, hearing=identity, reports=[])))
        command = ["/legalflow", "calendar", scenario, "--db", DB]
        if week:
            result = subprocess.run(command, capture_output=True)
            assert result.returncode == 1 and not result.stdout
            assert result.stderr.decode().strip() == "Нет подтверждённого предстоящего заседания. Файл не сформирован."
            print("Имитация чата." if chat["mock"] else "Снимок подключения. Получение на телефоне сверяется отдельно.")
            print("Отмена сохранена. Файл не выдан. Два источника, один оригинал.")
            print("Позиция чата в копии", chat["offset"], "Писем", len(receipts))
            print("Начало привязки и подписки в секундах UTC", chat["policy"]["since"],
                  chat["policy"]["cases"][LINK]["since"])
            print("Сверьте дату копии, привязку и очередь с журналом владельца. Отправка отключена.")
            return
        data = subprocess.check_output(command, stderr=subprocess.DEVNULL)
        assert data.count(b"BEGIN:VEVENT") == data.count(b"END:VEVENT") == 1
        if orders:
            edit = json.loads(one("SELECT payload FROM reports WHERE json_extract(payload,'$.edited_at') IS NOT NULL"))
            assert edit["author"] == "Владелец" and edit["act_id"] == "a41"
            assert edit["action"] == dict(kind="manual", local="2030-01-30T12:30:00")
            assert b"DTSTART:20300130T093000Z" in data and b"DTSTART:20300130T080000Z" not in data
            print("Восстановлены два срока, выбор 12:30 МСК и календарь на 30 января.")
        else:
            assert b"DTSTART:20300130T080000Z" in data
            print("Восстановлен календарь на 30 января в 11:00 МСК.")
        print("Проверены позиции чата и почты, права и страница оригинала. Отправка отключена.")


if __name__ == "__main__":
    try:
        if not __debug__ or sys.argv[1:] not in ([], ["week"]):
            raise ValueError
        inspect(sys.argv[1:] == ["week"])
    except Exception as error:
        # Только номер проверки. Содержимое базы и файлов в журнал не выводим.
        frame = error.__traceback__
        while frame.tb_next and frame.tb_next.tb_frame.f_code.co_filename == __file__:
            frame = frame.tb_next
        check = frame.tb_lineno
        sys.exit(f"Сверьте восстановленное учебное дело и календарь. Проверка {check}.")

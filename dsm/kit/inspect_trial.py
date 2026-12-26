"""Независимая сверка восстановленного учебного дела. Без отправки и доступа к копии."""
import hashlib
import json
from pathlib import Path
import sqlite3
import subprocess
import sys

sys.path.insert(0, "/control")
from backup import restrict

DB = Path("/state/db")


def inspect():
    with sqlite3.connect("file:/state/db?mode=ro", uri=True) as db:
        restrict(db)

        def one(sql):
            (value,), = db.execute(sql).fetchall()
            return value

        rights = json.loads(Path("/settings/rights").read_text())
        chat = json.loads(one("SELECT state FROM telegram"))
        assert chat["mock"] and chat["policy"] == rights
        assert chat["offset"] > 300 and chat["pending"] is None and not chat["uncertain"]
        assert one("SELECT length(stamp) FROM mailbox") > 0
        receipts = {uid for uid, in db.execute("SELECT uid FROM mail_receipts")}
        assert one("SELECT COUNT(*) FROM dispatches WHERE outcome='unknown'") == 0
        assert one("SELECT COUNT(*) FROM file_calls WHERE outcome='unknown'") == 0
        assert one("SELECT COUNT(*) FROM order_calls WHERE outcome='unknown'") == 0
        assert one("SELECT COUNT(*) FROM file_calls WHERE outcome='accepted'") >= 1
        case = json.loads(one("SELECT payload FROM cases"))
        assert len(case["kad"]["entries"]) == 41
        assert len(case["mail"]["entries"]) == 1
        documents = case["archive"]["entries"]
        letters = {row["mail"]["uid"] for row in documents if row.get("mail")}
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
        assert len(letters) == (1 if orders else 2)
        if orders:
            assert orders == {("истец", "2030-01-22", 2), ("ответчик", "2030-01-25", 2)}
            assert one("SELECT ticket FROM order_calls WHERE outcome='accepted'").endswith(".2030-01-22")
            assert "22 января" in text and "25.01.2030" in text
        else:
            assert one("SELECT COUNT(*) FROM order_calls") == 0
        identity = json.loads(one("SELECT identity FROM hearings"))
        scenario = Path("/tmp/hearing.json")
        scenario.write_text(json.dumps(dict(as_of="2030-01-15T16:00:00Z", hearing=identity, reports=[])))
        data = subprocess.check_output(["/legalflow", "calendar", scenario, "--db", DB],
                                       stderr=subprocess.DEVNULL)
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
        if not __debug__:
            raise ValueError
        inspect()
    except Exception as error:
        # Только номер проверки. Содержимое базы и файлов в журнал не выводим.
        frame = error.__traceback__
        check = frame.tb_next.tb_lineno if frame.tb_next else frame.tb_lineno
        sys.exit(f"Сверьте восстановленное учебное дело и календарь. Проверка {check}.")

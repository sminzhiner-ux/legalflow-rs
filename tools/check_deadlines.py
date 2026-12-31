"""Вымышленное определение, самостоятельные распоряжения и два экземпляра PDF."""
import json
from pathlib import Path
import shutil
import sqlite3
import subprocess
import sys
import tempfile

from pdf_study.demo import demo

sys.path.insert(0, "integrations/pdf/reader")
from instructions import instructions


def recognize(line):
    pages = ["УСТАНОВИЛ:\nИстец просит обязать ответчика представить отзыв не позднее 25.01.2030.",
             "ОПРЕДЕЛИЛ:\n" + line]
    results = list(instructions(pages))
    for row in results:
        assert row["page"] == 2 and row["quote"] in line
    return results


def controls():
    phrases = ["Обязать истца представить расчёт", "Предложить истцу представить расчёт",
               "Истребовать у истца расчёт"]
    for phrase in phrases:
        line = phrase + "\nне позднее 22 января 2030 года."
        row, = recognize(line)
        assert row["quote"] == line and row["role"] == "истец" and str(row["day"]) == "2030-01-22"
    for bad in ["Истцу представлять документы не требуется.", "Истец просит обязать ответчика представить пояснения.",
                "В удовлетворении требования обязать ответчика представить отзыв отказать."]:
        assert not recognize(bad)
    for suffix in ["до 22 января 2030 года.", "не позднее 31.02.2030.",
                   "не позднее 22.01.2030 или 23.01.2030.", "не позднее 22.01.2030 в 12:00."]:
        row, = recognize(phrases[0] + " " + suffix)
        assert row["reason"] and "day" not in row
    dependent, = recognize("Истцу представить возражения в течение трёх рабочих дней с момента получения отзыва.")
    assert "получения" in dependent["condition"] and "day" not in dependent
    linked, = recognize("Истцу представить возражения в течение трёх рабочих дней с даты получения расчёта от ответчика.")
    assert linked["prerequisite"] == ("ответчик", "расчет") and "day" not in linked
    refused = ("Отказать в удовлетворении следующих требований ответчика:\n"
               "1. Обязать истца представить расчёт не позднее 22.01.2030.\n"
               "2. Истребовать у истца документы не позднее 25.01.2030.")
    assert not recognize(refused)
    tail = refused.replace("Отказать в удовлетворении", "В удовлетворении").replace(
        "22.01.2030.", "22.01.2030;")[:-1] + " - отказать."
    assert not recognize(tail)
    assert not recognize(tail.replace("1.", "1)", 1).replace("\n2.", "\n2)"))
    extra, = recognize(refused + "\nОбязать ответчика представить отзыв не позднее 28.01.2030.")
    assert extra["role"] == "ответчик" and extra["reason"] and not extra.get("day")
    for outer, inner in [(".", ")"), (")", ".")]:
        final = "Предложить истцу представить расчёт не позднее 22.01.2030."
        nested = (f"1{outer} Отказать в удовлетворении следующих требований истца:\n"
                  f"1{inner} Обязать ответчика представить отзыв не позднее 25.01.2030;\n"
                  f"2{inner} Истребовать у истца документы не позднее 24.01.2030.\n"
                  f"2{outer} {final}")
        actual, = recognize(nested)
        assert final in actual["quote"] and str(actual["day"]) == "2030-01-22"
        clauses = recognize(nested.replace("Отказать в удовлетворении следующих требований",
                                           "Удовлетворить следующие требования"))
        assert final in clauses[-1]["quote"] and str(clauses[-1]["day"]) == "2030-01-22"
    unclear = "1. " + refused
    review = recognize(unclear)
    assert len(review) == 2 and all(r["reason"] and not r.get("day") for r in review)
    assert not recognize(refused.replace("Отказать в удовлетворении следующих требований ответчика",
                                        "Истец просит"))


def check(exe, root, pdf, *, legacy=None, reply="accepted", extra=False):
    source = json.loads(Path("examples/case.json").read_text())
    source["cards"][0]["deadlines"] = legacy or []
    invitation = root / "open.json"
    invitation.write_text(json.dumps(source))
    archive, mail = root / "case", root / "mail"
    archive.mkdir()
    shutil.copytree("examples/mail", mail)
    (mail / "2.pdf").write_bytes(pdf)
    linked = mail / "romashka11/a41/move.pdf"
    linked.parent.mkdir(parents=True)
    linked.write_bytes(pdf)
    if extra:
        items = json.loads((mail / "inbox.json").read_text())
        items.append(dict(items[1], uid=4, received_at="2030-01-15T09:04:00Z"))
        (mail / "inbox.json").write_text(json.dumps(items))
        shutil.copyfile(mail / "2.headers", mail / "4.headers")
        letter = (mail / "2.txt").read_text().replace("a41", "a42")
        letter = letter.replace("Определение об отложении", "Определение об ознакомлении")
        lines = [line for line in letter.splitlines() if not line.startswith("Заседание:")]
        (mail / "4.txt").write_text("\n".join(lines) + "\n")

    def run(path, arg, folder):
        return json.loads(subprocess.check_output([exe, "case", path, "--db", root / "db", arg, folder]))

    assert not run(invitation, "--case-dir", archive)["orders"]
    initial = json.loads(Path("examples/inbox.json").read_text())
    initial["reply"] = reply
    (root / "initial").write_text(json.dumps(initial))
    accepted = run(root / "initial", "--mail-dir", mail)
    case = accepted["cases"][0]

    def check_queue(text, attachments):
        info = json.loads(subprocess.check_output([exe, "service-info", "--db", root / "db"]))
        assert info["неизвестная_доставка"] == (reply in ("text_lost", "lost"))
        assert info["автоматическая_доставка"] == {
            "есть_задания_на_текст": text,
            "файлы_заседаний": attachments, "файлы_поручений": attachments,
        }

    if reply != "accepted":
        check_queue(reply == "rejected", int(reply == "file_rejected"))
    repeat = run("examples/inbox.json", "--mail-dir", mail)
    if reply != "accepted":
        check_queue(False, 0)
    assert repeat["cases"][0]["orders"] == case["orders"]
    if reply in ("rejected", "file_rejected"):
        assert len(files(repeat)) == 2
        assert any(m["text"] for m in repeat["received"]) == (reply == "rejected")
        assert not run("examples/inbox.json", "--mail-dir", mail)["received"]
    else:
        assert not repeat["received"]
    return case, accepted, archive


def files(report):
    return [f.replace("\r\n ", "") for message in report["received"] for f in message["files"]]


def deadlines(report):
    return [f for f in files(report) if "DTSTART;VALUE=DATE:" in f]


def main(exe, root):
    pdf = demo(deadlines=True)
    hint = [{"party": "seller", "action": "Представить расчет", "due": "до 22.01.2030"}]
    case, accepted, archive = check(exe, root, pdf, legacy=hint)
    assert len(case["orders"]) == 2
    first, second = case["orders"]
    assert first["party"] == "seller" and first["ours"] and first["day"] == "2030-01-22"
    assert second["party"] == "buyer" and not second["ours"] and second["day"] == "2030-01-25"
    assert first["page"] == second["page"] == 2
    assert " ".join(first["quote"].split()) == "Предложить истцу представить расчёт не позднее 22 января 2030 года."
    assert " ".join(second["quote"].split()) == "Обязать ответчика представить отзыв не позднее 25.01.2030."
    assert "\n" in first["quote"] and "\n" in second["quote"]
    assert first["event"] == "a41" and (archive / first["path"]).read_bytes() == pdf
    assert len(case["deadlines"]) == 1 and "22.01.2030" in case["deadlines"][0]
    assert "25.01.2030" not in case["deadlines"][0]
    assert len(case["plan"]) == 1 and case["plan"][0]["start"] == "2030-01-30T08:00:00Z"
    message, = accepted["received"]
    assert "22.01.2030" in message["text"] and "25.01.2030" not in message["text"]
    assert "30.01.2030" in message["text"] and len(message["files"]) == 2
    assert case["confirmed"][-1]["attachments"] == 2
    assert any("DTSTART:20300130T080000Z" in f for f in files(accepted))
    deadline, = deadlines(accepted)
    assert "DTSTART;VALUE=DATE:20300122\r\nDTEND;VALUE=DATE:20300123" in deadline
    assert "CLASS:PRIVATE" in deadline and "VALARM" not in deadline and "DURATION:" not in deadline
    assert "Д-011/2030" in deadline and first["action"] in deadline and first["basis"] in deadline
    assert "стр. 2" in deadline and ".order." in deadline
    assert all(len(line.encode()) <= 75 for f in message["files"] for line in f.split("\r\n"))

    # Отмена заседания не отменяет распоряжение суда.
    mail = root / "mail"
    items = json.loads((mail / "inbox.json").read_text())
    items.append(dict(items[1], uid=4, received_at="2030-01-15T09:59:00Z"))
    (mail / "inbox.json").write_text(json.dumps(items))
    shutil.copyfile(mail / "2.headers", mail / "4.headers")
    cancel = (mail / "2.txt").read_text().replace("a41", "a42").replace("об отложении", "об отмене")
    (mail / "4.txt").write_text(cancel.replace("3 | 30.01.2030 11:00 | Europe/Moscow | зал 7", "4 | отменено"))
    later = json.loads(Path("examples/inbox.json").read_text())
    later["as_of"] = "2030-01-15T10:05:00Z"
    (root / "later").write_text(json.dumps(later))
    report = json.loads(subprocess.check_output([exe, "case", root / "later", "--db", root / "db",
                                                  "--mail-dir", mail]))
    assert any("отменено" in message["text"].lower() for message in report["received"])
    assert not report["cases"][0]["plan"] and report["cases"][0]["deadlines"] == case["deadlines"]
    assert not files(report)


def upgrade(exe, root, refused):
    clauses = ["В удовлетворении следующих требований ответчика:",
               "1. Обязать истца представить расчёт не позднее 22.01.2030;",
               "2. Истребовать у истца документы",
               "не позднее 25.01.2030 - отказать."]
    pdf = demo(clauses=clauses) if refused else demo(deadlines=True)
    check(exe, root, pdf, reply="text_lost")
    # Воспроизводим содержимое версии 17 на двух записях одного оригинала.
    db = sqlite3.connect(root / "db")
    with db:
        payload, = db.execute("SELECT payload FROM cases").fetchone()
        case = json.loads(payload)
        copies = [e["pdf"] for e in case["archive"]["entries"] if e.get("pdf")]
        assert len(copies) == 2
        for old in copies:
            old.pop("instruction_version")
            if refused:
                old["instructions"] = [dict(page=2, quote=clauses[1][3:], role="истец",
                                            action="представить расчёт", day="2030-01-22")]
        db.execute("UPDATE cases SET payload=?", (json.dumps(case),))
        db.executescript("DROP TABLE ai_jobs; DROP TABLE order_calls; DROP TABLE order_notices;"
                         "ALTER TABLE notices DROP COLUMN event; PRAGMA user_version=17;")
    db.close()
    args = [exe, "case", "examples/inbox.json", "--db", root / "db", "--mail-dir", root / "mail"]
    read = json.loads(subprocess.check_output(args))
    assert len(deadlines(read)) == (0 if refused else 1)
    assert len(read["cases"][0]["orders"]) == (0 if refused else 2)
    assert not json.loads(subprocess.check_output(args))["received"]


def exceptions(exe):
    for refused in (True, False):
        with tempfile.TemporaryDirectory() as tmp:
            upgrade(exe, Path(tmp), refused)
    for reply in ("accepted", "lost"):
        with tempfile.TemporaryDirectory() as tmp:
            _, result, _ = check(exe, Path(tmp), demo(deadlines=True), reply=reply, extra=True)
            extra, moved = result["received"]
            assert "Определение об ознакомлении" in extra["text"] and not extra["files"]
            assert "22.01.2030" not in extra["text"] and "22.01.2030" in moved["text"]
            assert "30.01.2030" in moved["text"] and len(moved["files"]) == 2
    with tempfile.TemporaryDirectory() as tmp:
        clauses = ["Предложить истцу представить расчёт не позднее 22.01.2030.",
                   "Обязать истца представить уточнённые пояснения", *(["о фактах по делу " * 3] * 85),
                   "после получения документов."]
        case, result, _ = check(exe, Path(tmp), demo(clauses=clauses))
        assert any(len(o["quote"]) > 4096 and o["reason"] for o in case["orders"])
        message, = result["received"]
        assert "сверку" in message["text"] and len(message["text"].encode("utf-16-le")) <= 8192
        assert len(message["files"]) == 2
    conflict = ["Предложить истцу представить расчёт не позднее 22.01.2030.",
                "Истребовать у истца расчет не позднее 25.01.2030."]
    with tempfile.TemporaryDirectory() as tmp:
        case, report, _ = check(exe, Path(tmp), demo(clauses=conflict))
        assert not deadlines(report)
        assert len(case["orders"]) == 2
        assert all(not r["day"] and "разные даты" in r["reason"] for r in case["orders"])
    with tempfile.TemporaryDirectory() as tmp:
        case, report, _ = check(exe, Path(tmp), demo(deadlines=True, case="Д-012/2030"))
        assert not deadlines(report)
        assert not case["orders"] and not case["deadlines"] and case["order_review"]
        assert all(not r["party"] and not r["ours"] and not r["active"] for r in case["order_review"])
    with tempfile.TemporaryDirectory() as tmp:
        text = "в течение пяти дней после получения акта от 22.01.2030"
        hint = [{"party": "seller", "action": "Представить расчёт", "due": text}]
        root = Path(tmp)
        case, _, _ = check(exe, root, demo(deadlines=True), legacy=hint)
        assert len(case["deadlines"]) == 2
        late = json.loads(Path("examples/inbox.json").read_text())
        late["as_of"] = "2030-01-23T09:00:00Z"
        (root / "late.json").write_text(json.dumps(late))
        report = json.loads(subprocess.check_output([exe, "case", root / "late.json", "--db",
                                                     root / "db", "--mail-dir", root / "mail"]))
        label, = report["cases"][0]["deadlines"]
        assert text in label
    for document, linked in [("направить истцу отзыв", True), ("представить отзыв на иск", True),
                             ("представить возражения на отзыв", False)]:
        clauses = [f"Ответчику {document} не позднее 25.01.2030.",
                   "Истцу представить возражения в течение трёх рабочих дней",
                   "с даты получения отзыва от ответчика."]
        with tempfile.TemporaryDirectory() as tmp:
            case, report, _ = check(exe, Path(tmp), demo(clauses=clauses))
            assert not deadlines(report)
            label, = case["deadlines"]
            assert "подтверждения получения" in label and ("25.01.2030" in label) == linked


if __name__ == "__main__":
    controls()
    with tempfile.TemporaryDirectory() as temp:
        main(sys.argv[1], Path(temp))
    exceptions(sys.argv[1])
    for reply in ("rejected", "file_rejected", "text_lost", "lost"):
        with tempfile.TemporaryDirectory() as temp:
            status, first, _ = check(sys.argv[1], Path(temp), demo(deadlines=True), reply=reply)
            assert len(files(first)) == (2 if reply == "lost" else 0)
            if reply == "lost":
                assert status["order_files"][-1]["check"]

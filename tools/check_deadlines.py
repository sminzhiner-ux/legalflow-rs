"""Вымышленное определение, самостоятельные распоряжения и два экземпляра PDF."""
import json
from pathlib import Path
import shutil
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


def check(exe, root):
    source = json.loads(Path("examples/case.json").read_text())
    source["cards"][0]["deadlines"] = []
    invitation = root / "open.json"
    invitation.write_text(json.dumps(source))
    archive, mail = root / "case", root / "mail"
    archive.mkdir()
    shutil.copytree("examples/mail", mail)
    pdf = demo(deadlines=True)
    (mail / "2.pdf").write_bytes(pdf)
    linked = mail / "romashka11/a41/move.pdf"
    linked.parent.mkdir(parents=True)
    linked.write_bytes(pdf)

    def run(path, arg, folder):
        return json.loads(subprocess.check_output([exe, "case", path, "--db", root / "db", arg, folder]))

    assert not run(invitation, "--case-dir", archive)["orders"]
    accepted = run("examples/inbox.json", "--mail-dir", mail)
    case = accepted["cases"][0]
    assert len(case["orders"]) == 2
    first, second = case["orders"]
    assert first["party"] == "seller" and first["ours"] and first["day"] == "2030-01-22"
    assert second["party"] == "buyer" and not second["ours"] and second["day"] == "2030-01-25"
    assert first["page"] == 2 and "расчёт" in first["quote"] and "\n" in first["quote"]
    assert first["event"] == "a41" and (archive / first["path"]).read_bytes() == pdf
    assert len(case["deadlines"]) == 1 and "22.01.2030" in case["deadlines"][0]
    assert "25.01.2030" not in case["deadlines"][0]
    assert len(case["plan"]) == 1 and case["plan"][0]["start"] == "2030-01-30T08:00:00Z"
    repeat = run("examples/inbox.json", "--mail-dir", mail)
    assert repeat["cases"][0]["orders"] == case["orders"] and not repeat["received"]


if __name__ == "__main__":
    controls()
    with tempfile.TemporaryDirectory() as temp:
        check(sys.argv[1], Path(temp))

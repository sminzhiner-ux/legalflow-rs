"""Примеры только для отдельной расходной копии вымышленного восьмого дня в CI."""
import json
import sqlite3
import sys


def change(db, variant):
    accepted = """
        SELECT f.id, f.attempt, a.calendar_label, m.dispatch
        FROM file_calls f JOIN attempts a ON a.id=f.attempt JOIN members m ON m.attempt=a.id
        WHERE f.outcome='accepted' ORDER BY f.id
    """
    _, previous, last = db.execute(accepted)
    assert previous[2].startswith("30.01.2030 11:00") and last[2].startswith("31.01.2030 14:30")
    if variant == "button":
        (stored,), = db.execute("SELECT state FROM telegram")
        chat = json.loads(stored)
        reminder, = chat["requests"]
        assert reminder["result"] == "Принято" and reminder["file"] is False
        reminder["file"] = True
        db.execute("UPDATE telegram SET state=?", (json.dumps(chat),))
    elif variant == "duplicate":
        # Итог прежний, но за 30 января две выдачи, за 31 января ни одной.
        db.execute("UPDATE file_calls SET attempt=? WHERE id=?", (previous[1], last[0]))
        _, second, third = db.execute(accepted)
        assert second[1] == third[1]
    elif variant == "time":
        # Номера подтверждений на месте, в записи о передаче неверная дата.
        db.execute("UPDATE attempts SET calendar_label=? WHERE id=?", (previous[2], last[1]))
    elif variant == "basis":
        # У обеих попыток одно заседание. Текст и файлы верны, но акт перепутан.
        db.execute("UPDATE attempts SET report_id=(SELECT report_id FROM attempts WHERE id=?) WHERE id=?",
                   (previous[1], last[1]))
    elif variant == "move":
        db.execute("UPDATE dispatches SET body=replace(body, 'Было 30.01', 'Было 28.01') WHERE id=?",
                   (last[3],))
    elif variant == "cancel":
        db.execute("UPDATE dispatches SET body=replace(body, '31.01.2030', '30.01.2030') "
                   "WHERE id>? AND card!='' AND outcome='accepted'", (last[3],))
    elif variant == "card":
        db.execute("UPDATE dispatches SET card='other.demo' WHERE id=?", (last[3],))
    elif variant == "retry":
        # Явный отказ с последующим успехом оставляет одну подтверждённую выдачу.
        db.execute("UPDATE file_calls SET outcome='rejected' WHERE id=?", (last[0],))
        db.execute("INSERT INTO file_calls(attempt,attempted_at,outcome) "
                   "SELECT attempt,attempted_at,'accepted' FROM file_calls WHERE id=?", (last[0],))
    else:
        raise ValueError
    assert db.execute("PRAGMA foreign_key_check").fetchone() is None
    assert len(db.execute(accepted).fetchall()) == 3
    assert db.execute("SELECT COUNT(*) FROM dispatches WHERE card!='' AND outcome='accepted'").fetchone() == (4,)


with sqlite3.connect("file:/state/db?mode=rw", uri=True) as copy:
    change(copy, sys.argv[1])

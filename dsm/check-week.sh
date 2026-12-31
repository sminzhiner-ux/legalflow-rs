#!/usr/bin/env bash
# Управление только закрытым комплектом. Отдельный опыт уже завершён.
set -euo pipefail
sum=$(sha256sum "$RUNNER_TEMP/kit/SHA256SUMS" | cut -d' ' -f1)
for kind in move orders; do
    file="$RUNNER_TEMP/trial-$kind/release/manage.sh"
    sudo timeout 240 sh "$file" "$sum" rehearsal
    if sudo sh "$file" "$sum" rehearsal; then exit 1; fi
done
file="$RUNNER_TEMP/trial-move/release/manage.sh"
test -s "$RUNNER_TEMP/kit/WEEK.html"
sudo sh "$file" "$sum" form > "$RUNNER_TEMP/empty.json"
sudo sh "$file" "$sum" report < "$RUNNER_TEMP/empty.json" |
    jq -e '.["Наблюдение завершено"] == false and .["Ожидалось событий"] == 4'
if echo '{}' | sudo sh "$file" "$sum" report; then exit 1; fi

# На прежней установке нельзя заменить историю ускоренной неделей.
if sudo sh "$file" "$sum" route; then exit 1; fi
root="$RUNNER_TEMP/trial-week"
data="$root/data"
sudo mkdir -m 700 "$root"
sudo cp -a "$RUNNER_TEMP/trial-move/release" "$root/release"
manage() { sudo sh "$root/release/manage.sh" "$sum" "$@"; }
manage init
# Даже до первого запуска нельзя занять установку, подготовленную к подключению.
sudo touch "$data/access/marker"
if manage route; then exit 1; fi
sudo test ! -e "$data/reserved"
sudo mv "$data/access/marker" "$root/marker"
manage route
if manage route; then exit 1; fi
if manage inspect; then exit 1; fi
test "$(sudo find "$data/copies" -name index.json | wc -l)" = 8
snapshot() {
    sudo find "$data/copies" -name index.json -exec jq -r --arg at "$1" \
        'select(.created==$at and .kind=="daily" and .external==false) | input_filename' {} +
}
sixth=$(snapshot 2030-01-20T21:01:00+00:00)
seventh=$(snapshot 2030-01-21T21:01:00+00:00)
eighth=$(snapshot 2030-01-22T21:01:00+00:00)
for manifest in "$sixth" "$seventh" "$eighth"; do sudo test -s "$manifest"; done
sudo cmp "${seventh%/*}/state/db" "$data/test-state/db"
sudo diff -qr "${seventh%/*}/archive" "$data/test-archive"
check_day() {
    docker run --rm --network none --read-only --cap-drop ALL --security-opt no-new-privileges \
        --tmpfs /tmp:rw,nosuid,nodev,noexec,size=16m --user 65532:65532 \
        -v "$root/release/control:/control:ro" -v "$1/state:/state:ro" \
        -v "$1/archive:/archive:ro" -v "$1/settings:/settings:ro" \
        --entrypoint /usr/local/bin/python3 "legalflow-study-service:$GITHUB_SHA" \
        -I -B /control/inspect_trial.py week
}
# В шестой день в 00:01 есть все три файла, но отмена ещё не пришла.
if check_day "${sixth%/*}" 2>"$RUNNER_TEMP/early.err"; then exit 1; fi
grep -Fq "В копии нет отмены" "$RUNNER_TEMP/early.err"
check_day "${eighth%/*}"
# Та же история с подтверждённым файлом по старой кнопке. Счётчики автоматических
# отправок и очередь прежние. Изменяем только расходную копию вымышленного дела.
fault="$root/button-error"
sudo cp -a "${eighth%/*}" "$fault"
docker run --rm --network none --read-only --cap-drop ALL --security-opt no-new-privileges \
    --user 65532:65532 -v "$fault/state:/state" --entrypoint /usr/local/bin/python3 \
    "legalflow-study-service:$GITHUB_SHA" -I -B -c '
import json, sqlite3
with sqlite3.connect("file:/state/db?mode=rw", uri=True) as db:
    (stored,), = db.execute("SELECT state FROM telegram")
    chat = json.loads(stored)
    reminder, = chat["requests"]
    assert reminder["result"] == "Принято" and reminder["file"] is False
    reminder["file"] = True
    db.execute("UPDATE telegram SET state=?", (json.dumps(chat),))'
if check_day "$fault" 2>"$RUNNER_TEMP/button.err"; then exit 1; fi
grep -Fq "Сверьте выдачу по кнопке" "$RUNNER_TEMP/button.err"
# В отдельной копии оставляем три подтверждения, но последнее относим
# к первому переносу. В итоге за 30 января две выдачи, за 31 января ни одной.
fault="$root/duplicate-file"
sudo cp -a "${eighth%/*}" "$fault"
docker run --rm --network none --read-only --cap-drop ALL --security-opt no-new-privileges \
    --user 65532:65532 -v "$fault/state:/state" --entrypoint /usr/local/bin/python3 \
    "legalflow-study-service:$GITHUB_SHA" -I -B -c '
import sqlite3
with sqlite3.connect("file:/state/db?mode=rw", uri=True) as db:
    accepted = "SELECT f.id,f.attempt,a.calendar_label FROM file_calls f JOIN attempts a ON a.id=f.attempt WHERE f.outcome=? ORDER BY f.id"
    _, previous, last = db.execute(accepted, ("accepted",))
    assert previous[2].startswith("30.01.2030 11:00") and last[2].startswith("31.01.2030 14:30")
    db.execute("UPDATE file_calls SET attempt=? WHERE id=?", (previous[1], last[0]))
    _, second, third = db.execute(accepted, ("accepted",))
    assert second[1] == third[1]'
if check_day "$fault" 2>"$RUNNER_TEMP/duplicate.err"; then
    echo "Сверка пропустила две выдачи на 30 января и пропуск файла за 31 января."
    exit 1
fi
grep -Fq "Сверьте автоматические отправки" "$RUNNER_TEMP/duplicate.err"
# Восстановленное дело доступно без исходной базы, папки дела, ящика и самих копий.
for dir in state archive inbox mail pages config copies; do sudo mv "$data/$dir" "$root/$dir"; done
manage inspect-week
sudo cmp "$root/copies/$(basename "${seventh%/*}")/state/db" "$data/test-state/db"

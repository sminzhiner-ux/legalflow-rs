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
# Меняем только отдельные копии вымышленной базы. К проверке они
# подключаются для чтения, как обычное восстановленное дело.
check_week_record() {
    local variant=$1 hint=${2:-} sample="$root/sample-$1"
    printf 'Сверка учебной копии. Пример %s\n' "$variant"
    sudo cp -a "${eighth%/*}" "$sample"
    docker run --rm -i --network none --read-only --cap-drop ALL --security-opt no-new-privileges \
        --user 65532:65532 -v "$sample/state:/state" --entrypoint /usr/local/bin/python3 \
        "legalflow-study-service:$GITHUB_SHA" -I -B - "$variant" < dsm/check-week-records.py
    if test "$variant" = retry; then
        check_day "$sample"
    else
        if check_day "$sample" 2>"$RUNNER_TEMP/$variant.err"; then
            echo "Сверка пропустила расхождение в примере $variant."
            exit 1
        fi
        grep -Fq "$hint" "$RUNNER_TEMP/$variant.err"
        printf 'Расхождение обнаружено. %s\n' "$hint"
    fi
}
check_week_record button "Сверьте выдачу по кнопке"
check_week_record duplicate "К сводке и каждому переносу нужен один файл"
check_week_record time "Сверьте дату и часовой пояс"
check_week_record basis "Сверьте связь каждого сообщения со своим судебным актом"
check_week_record move "Сверьте обе даты переноса"
check_week_record cancel "Сверьте отменённое время"
check_week_record card "Проверьте дело и связь сообщения"
check_week_record retry
# Восстановленное дело доступно без исходной базы, папки дела, ящика и самих копий.
for dir in state archive inbox mail pages config copies; do sudo mv "$data/$dir" "$root/$dir"; done
manage inspect-week
sudo cmp "$root/copies/$(basename "${seventh%/*}")/state/db" "$data/test-state/db"

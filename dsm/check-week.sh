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

#!/usr/bin/env bash
# Управление только закрытым комплектом. Отдельный опыт уже завершён.
set -euo pipefail
sum=$(sha256sum "$RUNNER_TEMP/kit/SHA256SUMS" | cut -d' ' -f1)
for kind in move orders; do
    file="$RUNNER_TEMP/trial-$kind/release/manage.sh"
    sudo timeout 240 sh "$file" "$sum" rehearsal
    if sudo sh "$file" "$sum" rehearsal; then exit 1; fi
done

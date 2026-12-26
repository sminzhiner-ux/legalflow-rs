#!/usr/bin/env bash
# Контроль отпечатков двух остановленных установок после испытания поставки.
set -euo pipefail
sum=$(sha256sum "$RUNNER_TEMP/kit/SHA256SUMS" | cut -d' ' -f1)
manage() {
    sudo sh "$root/release/manage.sh" "$sum" "$@"
}
reject() {
    if manage "$@"; then echo "Требовался отказ при проверке копии" >&2; exit 1; fi
}
before() {
    sudo find "$root/data/state" "$root/data/archive" -type f -exec sha256sum {} + | sort
}
for mode in move orders; do
    root="$RUNNER_TEMP/trial-$mode"
    before > "$RUNNER_TEMP/source.before"
    data="$root/data"
    if [[ $mode == orders ]]; then
        # Подмену и внешний путь имитируем внутри пустой учебной установки.
        sudo touch "$data/archive/extra"
        reject snapshot
        sudo mv "$data/archive/extra" "$root/unlisted"
        sudo ln -s /state/db "$data/archive/other"
        reject snapshot
        sudo unlink "$data/archive/other"
        file=$(sudo find "$data/archive" -name '*.pdf')
        sudo mv "$file" "$root/missing"
        reject snapshot
        sudo mv "$root/missing" "$file"
        sudo flock -x "$data/state/db.service-lock" sh -c '
            if sh "$1" "$2" snapshot; then exit 1; fi' sh "$root/release/manage.sh" "$sum"
    fi
    id=$(manage snapshot)
    [[ $id =~ ^[0-9a-f]{64}$ ]]
    copy="$data/copies/$id"
    sudo test -s "$copy/index.json"
    test "$(sudo find "$copy/settings" -type f | wc -l)" = 3
    sudo test ! -e "$copy/settings/imap.json"
    if [[ $mode == orders ]]; then
        reject restore 0000000000000000000000000000000000000000000000000000000000000000
        sudo mv "$copy/archive" "$root/hidden"
        reject restore "$id"
        sudo mv "$root/hidden" "$copy/archive"
        file=$(sudo find "$copy/archive" -name '*.pdf')
        sudo cp "$file" "$root/backup"
        echo broken | sudo tee -a "$file" >/dev/null
        reject restore "$id"
        sudo cp "$root/backup" "$file"
        sudo mv "$copy/state/db" "$root/good"
        sudo ln -s /state/db "$copy/state/db"
        reject restore "$id"
        sudo unlink "$copy/state/db"
        sudo mv "$root/good" "$copy/state/db"
        sudo test ! -e "$data/test-state/db"
    fi
    manage restore "$id"
    sudo cmp "$data/state/db" "$data/test-state/db"
    sudo diff -qr "$data/archive" "$data/test-archive"
    reject restore "$id"
    manage inspect
    before > "$RUNNER_TEMP/source.after"
    cmp "$RUNNER_TEMP/source.before" "$RUNNER_TEMP/source.after"
done

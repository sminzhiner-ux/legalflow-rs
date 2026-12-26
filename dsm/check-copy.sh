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
    # Убедимся, что до конца переноса чужая запись исключена также самой SQLite.
    # Для этого опыта база и каталог назначения целиком находятся в памяти.
    if [[ $mode == move ]]; then
        docker run --rm -i --network none --read-only --cap-drop ALL --security-opt no-new-privileges \
            --tmpfs /state:rw,nosuid,nodev,noexec,mode=1777,size=32m \
            --tmpfs /copies:rw,nosuid,nodev,noexec,mode=1777,size=32m \
            -v "$root/release/control:/control:ro" -v "$root/release/input:/settings:ro" \
            -v "$data/state:/original:ro" -v "$data/archive:/archive:ro" \
            --entrypoint /usr/local/bin/python3 "legalflow-study-service:$GITHUB_SHA" -I -B - <<'PY'
import shutil
import subprocess
import sys
sys.path.insert(0, "/control")
import backup

shutil.copyfile("/original/db", backup.DB)
backup.DB.with_name("db.service-lock").touch()
writer = """
import sqlite3
db = sqlite3.connect("file:/state/db?mode=rw", uri=True, timeout=0)
try:
    db.execute("BEGIN EXCLUSIVE")
    db.rollback()
except sqlite3.OperationalError as error:
    assert error.sqlite_errorcode == sqlite3.SQLITE_BUSY
    print("busy")
else:
    print("free")
"""


def check(expected):
    assert subprocess.check_output([sys.executable, "-I", "-B", "-c", writer]).strip() == expected


transfer = backup.transfer


def during(*args, **kwargs):
    check(b"busy")
    transfer(*args, **kwargs)
    check(b"busy")


backup.transfer = during
check(b"free")
backup.snapshot()
check(b"free")
PY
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
    # Ни один из служебных каталогов исходной установки больше не доступен.
    sudo mkdir -m 700 "$root/original"
    initial=(state archive inbox socket mail pages config)
    for dir in "${initial[@]}"; do sudo mv "$data/$dir" "$root/original/$dir"; done
    reject check
    sudo mv "$data/test-state" "$root/expected-state"
    sudo mkdir -m 700 "$data/test-state"
    sudo chown 65532:65532 "$data/test-state"
    reject restore "$id"
    sudo rmdir "$data/test-state"
    sudo mv "$root/expected-state" "$data/test-state"
    manage restore "$id"
    reject restore "$id"
    sudo mv "$data/copies" "$root/offline"
    manage inspect
    sudo mv "$root/offline" "$data/copies"
    for dir in "${initial[@]}"; do sudo mv "$root/original/$dir" "$data/$dir"; done
    sudo cmp "$data/state/db" "$data/test-state/db"
    sudo diff -qr "$data/archive" "$data/test-archive"
    before > "$RUNNER_TEMP/source.after"
    cmp "$RUNNER_TEMP/source.before" "$RUNNER_TEMP/source.after"
    if [[ $mode == orders ]]; then
        # Повторное восстановление после прерывания — в новой установке того же выпуска.
        root="$RUNNER_TEMP/fresh-restore"
        sudo mkdir -m 700 "$root"
        sudo cp -a "$RUNNER_TEMP/trial-orders/release" "$root/release"
        manage init
        sudo cp -a "$copy" "$root/data/copies/$id"
        manage restore "$id"
        manage inspect
        sudo cmp "$data/state/db" "$root/data/test-state/db"
        sudo diff -qr "$data/archive" "$root/data/test-archive"
        sudo test ! -e "$root/data/state/db"
    fi
done

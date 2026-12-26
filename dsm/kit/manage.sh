#!/bin/sh
# Пользуется только администратор после проверки сборки и разрешения на установку.
set -eu
umask 077
export LC_ALL=C
unset CDPATH
location=$(dirname "$0")
test ! -L "$location" || exit 1
cd -P "$location"
fail() { printf '%s\n' "$1" >&2; exit 1; }
private() {
    test ! -L "$1" && test -d "$1" && test "$(stat -c '%u:%a' "$1")" = "0:700"
}
if test "$#" = 3; then test "$2" = restore || fail "Укажите только сумму и действие."; fi
test "$#" = 2 || test "$#" = 3 || fail "Нужны контрольная сумма описи из GitHub Actions и действие."
test "$(id -u)" = 0 && private . && private .. && test "$(basename "$PWD")" = release ||
    fail "Нужны отдельный закрытый каталог и его подкаталог release."
unsafe=$(find . \( ! -type d ! -type f -o ! -user root -o -perm -020 -o -perm -002 \) -print)
test -z "$unsafe" ||
    fail "Сверьте владельца, права и ссылки в комплекте."
files=$(find . -type f -print)
test "$(sha256sum SHA256SUMS)" = "$1  SHA256SUMS" &&
    test "$(printf '%s\n' "$files" | wc -l)" -eq "$((1 + $(wc -l < SHA256SUMS)))" &&
    sha256sum -c SHA256SUMS >/dev/null ||
    fail "Состав поставки изменился."
engine() {
    # У клиента нет унаследованных прокси и настроек из профиля администратора.
    env -i PATH="$PATH" HOME="$PWD" DOCKER_CONFIG="$PWD" docker --host unix:///var/run/docker.sock "$@"
}
case "$(uname -s)/$(uname -m)/$(engine info --format '{{.OSType}}/{{.Architecture}}')" in
    Linux/x86_64/linux/x86_64|Linux/x86_64/linux/amd64) ;;
    *) fail "Нужен локальный Docker на Linux amd64." ;;
esac
engine compose version >/dev/null
images() {
    while read -r tag id; do
        if found=$(engine image inspect --format '{{.Id}} {{.Os}}/{{.Architecture}}' "$tag" 2>/dev/null); then
            test "$found" = "$id linux/amd64" || fail "Не совпадает образ $tag."
        else
            test "$1" = before || fail "Отсутствует образ $tag."
        fi
    done < IMAGES
}
tests="test-state test-archive test-settings"
paths="archive config inbox mail pages socket state copies $tests"
layout() {
    printf '%s\n' "$PWD"
    stat -c '%d:%i:%u:%g:%a' ../data
    for part in $1; do
        dir="../data/$part"
        test -d "$dir" && test ! -L "$dir" && test "$(stat -c '%u:%g:%a' "$dir")" = "65532:65532:700" ||
            fail "Проверьте права и размещение $part."
        stat -c '%n %d:%i' "$dir"
    done
}
action=$2
if test "$action" = init; then
    test ! -e ../data && test ! -L ../data || fail "Для установки нужен пустой каталог без data."
    images before
    engine load -i images.tar
    images after
    mkdir ../data
    for part in $paths; do
        mkdir "../data/$part"
        chown 65532:65532 "../data/$part"
    done
    layout "$paths" > ../data/layout
    layout "copies $tests" > ../data/layout-restore
    layout "$tests" > ../data/layout-inspect
    printf '%s\n' "$1" > ../data/version
fi
private ../data && test "$(cat ../data/version)" = "$1" || fail "Нужна соответствующая установка."
# Утрата исходных папок не должна препятствовать проверке уцелевшей копии.
case "$action" in
    restore) required="copies $tests"; baseline=layout-restore ;;
    inspect) required="$tests"; baseline=layout-inspect ;;
    *) required="$paths"; baseline=layout ;;
esac
layout "$required" > ../data/current
cmp ../data/current "../data/$baseline" || fail "Папки изменились."
images after
identity=$(sha256sum ../data/layout | cut -c 1-16)
compose() {
    engine compose --env-file /dev/null --profile '*' --project-name "lf-study-$identity" -f compose.yml "$@"
}
compose config --quiet
up() {
    compose up -d --no-build browser inbox
    for i in 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15; do
        if test -S ../data/socket/render.sock &&
            compose run --rm -T --no-deps status >/dev/null 2>&1
        then return; fi
        sleep 1
    done
    fail "Сверьте запуск браузера и IMAP."
}
inject() {
    compose exec -T -e STUDY_CLOCK=1 inbox /usr/local/bin/python3 -I -B /trial.py "$1"
}
phase() {
    compose run --rm -T --no-deps --entrypoint /usr/local/bin/python3 \
        service -B -u /input/check.py "$1" "$action"
}
page() {
    compose run --rm -T --no-deps pages "$1" "$action"
}
stop_after_error() {
    trap - EXIT
    compose down || echo "Проверьте остановку учебных контейнеров." >&2
    exit 1
}
case "$action" in
    snapshot)
        test "$#" = 2 && test -f ../data/completed || fail "Сначала завершите учебное испытание."
        compose run --rm -T --no-deps snapshot
        ;;
    restore)
        test "$#" = 3 || fail "Нужен идентификатор проверенной копии."
        compose run --rm -T --no-deps restore restore "$3"
        ;;
    inspect)
        test "$#" = 2 || fail "Проверка восстановленного дела не требует параметров."
        compose run --rm -T --no-deps inspect
        ;;
    init)
        compose run --rm -T --no-deps mailbox init
        page initial
        touch ../data/ready
        ;;
    check) test -f ../data/ready ;;
    start) test -f ../data/ready; up ;;
    stop) compose down ;;
    move|orders)
        test -f ../data/ready && mkdir ../data/started || fail "Для повторного прогона нужна новая установка."
        trap stop_after_error EXIT
        up
        phase open
        inject ordinary
        inject "$action"
        phase receipt
        if test "$action" = move; then inject copy; fi
        page challenge
        phase pause
        compose down
        page published
        up
        phase restore
        compose down
        trap - EXIT
        touch ../data/completed
        echo "Учебная проверка пройдена. Служба, ящик и браузер остановлены."
        ;;
    *) fail "Допустимы init, check, start, move, orders, stop, snapshot, restore, inspect." ;;
esac

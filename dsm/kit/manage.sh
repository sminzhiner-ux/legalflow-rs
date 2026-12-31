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
if test "$#" = 3; then
    case "$2" in restore|retry-kad|ai-test) ;; *) fail "Укажите только сумму и действие." ;; esac
fi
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
paths="access ai archive config inbox mail pages socket state copies notice $tests"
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
    inspect|inspect-week) required="$tests"; baseline=layout-inspect ;;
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
    if test -e ../data/connection; then
        linked up -d --no-build browser inbox
    else
        compose up -d --no-build browser inbox
    fi
    for i in 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15; do
        if test -S ../data/socket/render.sock &&
            compose run --rm -T --no-deps status >/dev/null 2>&1
        then return; fi
        sleep 1
    done
    fail "Сверьте запуск браузера и IMAP."
}
inject() {
    if test -f ../data/connection; then
        linked exec -T inbox /usr/local/bin/python3 -I -B /trial.py "$1"
    else
        compose exec -T -e STUDY_CLOCK=1 inbox /usr/local/bin/python3 -I -B /trial.py "$1"
    fi
}
phase() {
    compose run --rm -T --no-deps --entrypoint /usr/local/bin/python3 \
        service -B -u /input/check.py "$1" "$action"
}
page() {
    compose run --rm -T --no-deps pages "$1" "$action"
}
weekly_page() {
    compose run --rm -T --no-deps pages week "$1"
}
stop_after_error() {
    trap - EXIT
    compose down || echo "Проверьте остановку учебных контейнеров." >&2
    exit 1
}
linked() {
    case "$mode" in chat|together) ;; *) fail "Сверьте режим подключения." ;; esac
    engine compose --env-file /dev/null --profile '*' --project-name "lf-study-$identity" \
        -f compose.yml -f "$mode.yml" "$@"
}
connection() {
    mode=$(cat ../data/connection)
    case "$mode" in chat|together) ;; *) fail "Проверьте привязку установки." ;; esac
}
fresh_storage() {
    for folder in state archive mail copies notice "$@"; do
        contents=$(ls -A "../data/$folder")
        test -z "$contents" || fail "Для первого запуска нужны чистые каталоги службы и копий."
    done
}
exercise() {
    test -f ../data/ready && test ! -e ../data/started || fail "Требуется новая учебная установка."
    mode=$1
    compose run --rm -T --no-deps "$mode" check "$mode"
    if test -e ../data/connection; then
        connection
        test "$mode" = "$1" || fail "Для следующего режима нужна отдельная установка."
    else
        # Зафиксировать роль до каких-либо внешних обращений.
        mkdir ../data/reserved
        fresh_storage
        if test "$mode" = chat; then
            compose run --rm -T --no-deps pages phone chat
        fi
        printf '%s\n' "$mode" > ../data/connection
    fi
    if test "$mode" = together; then
        up
    else
        linked up -d --no-build browser
    fi
    linked up -d --no-build daily
    for i in 1 2 3 4 5; do
        if test -s ../data/notice/last.json; then break; fi
        sleep 1
    done
    linked up -d --no-build "$mode"
    id=$(linked ps -q "$mode")
    test -n "$id" || fail "Проверьте состояние службы."
    attempts=0
    while test "$attempts" -lt 60; do
        if linked exec -T "$mode" /bin/sh -ec 'test -p /tmp/command && test -f /tmp/ready'; then return; fi
        attempts=$((attempts + 1))
        sleep 1
    done
    fail "Не подтверждён запуск. Остановите проверку и сверьте состояние."
}

case "$action" in
    copies) compose run --rm -T --no-deps copies ;;
    form|report) compose run --rm -T --no-deps report "$action" ;;
    snapshot)
        test "$#" = 2 && test -f ../data/completed && test ! -e ../data/rehearsal || fail "Сначала завершите учебное испытание."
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
    inspect-week) compose run --rm -T --no-deps inspect week ;;
    init)
        compose run --rm -T --no-deps mailbox init
        page initial
        touch ../data/ready
        ;;
    check) test -f ../data/ready ;;
    start)
        test -f ../data/ready && test ! -e ../data/connection &&
            { test ! -e ../data/reserved || test -f ../data/completed; } ||
            fail "Проверьте режим установки."
        up
        ;;
    mail-status)
        compose run --rm -T --no-deps status
        ;;
    check-chat|check-together)
        mode=${action#check-}
        if test ! -e ../data/connection; then fresh_storage; fi
        compose run --rm -T --no-deps "$mode" check "$mode"
        ;;
    ai-info) compose run --rm -T --no-deps probe ;;
    ai-test)
        test "$#" = 3 && test "${#3}" = 64 && test ! -e ../data/reserved ||
            fail "Для отдельной пробы перед запуском нужен проверенный код календаря."
        case "$3" in *[!0-9a-f]*) fail "Проверьте код календаря." ;; esac
        engine compose --env-file /dev/null --profile '*' --project-name "lf-study-$identity" \
            -f compose.yml -f probe.yml run --rm -T --no-deps probe probe "$3"
        ;;
    ai-report) compose run --rm -T --no-deps journal ;;
    service-info) compose run --rm -T --no-deps journal service-info --db /state/db ;;
    start-chat) exercise chat ;;
    start-together) exercise together ;;
    challenge-on|challenge-off|later|cancel|inbox-down|inbox-up)
        connection
        test "$mode" = together || fail "Подготовьте отдельное совместное испытание."
        case "$action" in
            inbox-down) linked stop inbox ;;
            inbox-up) up ;;
            *) weekly_page "$action" ;;
        esac
        ;;
    send-move|send-orders)
        connection
        if test "$mode" = chat; then
            test "$action" = send-move || fail "В этом режиме предусмотрен только перенос."
        else
            compose run --rm -T --no-deps status >/dev/null || fail "Сначала верните учебный ящик."
        fi
        mkdir ../data/event || fail "Для второго испытания нужна отдельная установка."
        name=${action#send-}
        if test "$mode" = chat; then
            compose run --rm -T --no-deps pages letter chat
        else
            inject "$name"
        fi
        printf '%s\n' "$name" > ../data/event/sent
        ;;
    repeat-mail)
        connection
        test "$mode" = together && test "$(cat ../data/event/sent)" = move ||
            fail "Требуется совместная проверка переноса."
        inject copy
        ;;
    publish-move|publish-orders)
        connection
        name=${action#publish-}
        test "$(cat ../data/event/sent)" = "$name" || fail "Сначала проверьте соответствующее письмо."
        if test "$mode" = chat; then name=chat; fi
        compose run --rm -T --no-deps pages published "$name"
        ;;
    pause)
        connection
        linked exec -T "$mode" /usr/local/bin/python3 -I -B /control/run.py pause "$mode"
        ;;
    retry-kad)
        test "$#" = 3 || fail "Укажите точное начало перерыва."
        connection
        linked exec -T "$mode" /usr/local/bin/python3 -I -B /control/run.py restore "$3"
        ;;
    stop)
        if test -f ../data/connection; then
            connection
            id=$(linked ps -a -q "$mode")
            linked stop "$mode"
            if test -n "$id"; then
                code=$(engine inspect --format '{{.State.ExitCode}}' "$id")
                test "$code" = 0 || fail "Остановка службы не подтверждена. Сохраните состояние и сверьте очередь."
            fi
            linked down
        else
            compose down
        fi
        ;;
    route)
        test -f ../data/ready && test ! -e ../data/connection && test ! -e ../data/reserved ||
            fail "Для имитации недели нужна отдельная новая установка."
        fresh_storage $tests access ai
        mkdir ../data/reserved
        trap stop_after_error EXIT
        # Нет дополнений для внешней сети. Доступны только учебные ответы.
        trial() {
            compose run --rm -T --no-deps --entrypoint /usr/local/bin/python3 \
                service -B -u /input/route.py "$day" "$1"
        }
        # Время меняется только для одного снимка закрытой имитации.
        save_day() {
            compose run --rm -T --no-deps --entrypoint /usr/local/bin/python3 daily -I -B -c '
from datetime import datetime, timezone
import json, os, sys
sys.path.insert(0, "/control")
from daily import STATUS, require, run_once
os.umask(0o077)
now = datetime.fromisoformat("2030-01-" + sys.argv[1] + "T" + sys.argv[2] + "+03:00").astimezone(timezone.utc)
run_once(now)
status = json.loads(STATUS.read_text())
require(status["state"] == "ok" and status["latest"] == now.isoformat())
print(status["id"])' "$day" "$1"
        }
        morning() {
            day=$1
            copy=$(save_day 00:01)
            trial morning
        }
        up
        day=16
        trial open
        save_day 09:05 >/dev/null
        inject move
        trial move
        compose run --rm -T --no-deps pages published move
        trial published
        morning 17
        compose stop inbox
        trial offline
        up
        inject copy
        trial online
        morning 18
        compose down
        up
        trial restart
        morning 19
        weekly_page challenge-on
        trial pause
        inject copy
        trial mail
        weekly_page challenge-off
        trial resume
        morning 20
        weekly_page later
        trial later
        morning 21
        weekly_page cancel
        trial cancel
        morning 22
        seventh=$copy
        trial button
        inject copy
        trial repeat
        morning 23
        trial finish
        compose down
        trap - EXIT
        compose run --rm -T --no-deps restore restore "$seventh"
        compose run --rm -T --no-deps inspect week
        echo "Имитация завершена. Восемь местных снимков. Семь суток на устройстве и телефон не проверены."
        ;;
    rehearsal)
        kind=$(cat ../data/started/mode)
        case "$kind" in move|orders) ;; *) fail "Сверьте вид опыта." ;; esac
        test -f ../data/completed &&
            test ! -e ../data/connection && mkdir ../data/rehearsal ||
            fail "Нужен завершённый опыт move или orders без подключения с телефона."
        trap stop_after_error EXIT
        weekly_chat() {
            compose run --rm -T --no-deps --entrypoint /usr/local/bin/python3 \
                service -B /input/check-week.py "$1"
        }
        if test "$kind" = move; then
            up
            compose stop inbox
            if weekly_page cancel; then fail "Принята отмена до переноса."; fi
            weekly_page challenge-on
            weekly_chat lost
            up
            inject copy
            weekly_chat mail
            weekly_page challenge-off
            weekly_chat resume
            delay=late
        else
            up
            delay=ai
        fi
        weekly_page later
        if weekly_page later; then fail "Принят второй перенос."; fi
        weekly_chat "$delay" &
        job=$!
        count=0
        while test ! -f ../data/state/sending && test "$count" -lt 24; do
            count=$((count + 1))
            sleep 1
        done
        if test ! -f ../data/state/sending || ! weekly_page cancel; then
            wait "$job" || true
            fail "Сверьте получение и отмену переноса."
        fi
        wait "$job"
        if test "$kind" = move; then
            inject copy
            weekly_chat repeat
            echo "Получение отмены до ответа учебного чата подтверждено."
        else
            weekly_chat repeat-ai
            echo "Отмена до ответа имитатора ИИ подтверждена. Поручение истцу сохранено."
        fi
        compose down
        trap - EXIT
        ;;
    move|orders)
        test -f ../data/ready && mkdir ../data/reserved && mkdir ../data/started || fail "Для повторного прогона нужна новая установка."
        trap stop_after_error EXIT
        printf '%s\n' "$action" > ../data/started/mode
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
    *) fail "Укажите одно из действий в инструкции этой версии." ;;
esac

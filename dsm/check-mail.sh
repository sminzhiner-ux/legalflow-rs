#!/usr/bin/env bash
# Воспроизводимое испытание с настоящим сервером IMAP на GitHub Actions.
set -euo pipefail
work="$RUNNER_TEMP/imap-check"
mkdir -p "$work"/{build,input}
cp dsm/imap/{Dockerfile,mail.conf,trial.py} "$work/build/"
/usr/bin/python3 -B tools/demo_mail.py "$work/build/examples"
docker build -t legalflow:inbox "$work/build"
jq '.cards[0].deadlines=[]' examples/case.json > "$work/input/source.json"
net=mail-trial
docker network create --internal "$net"
finish() {
    if docker inspect study-mail >/dev/null 2>&1; then
        docker logs study-mail 2>&1 | grep -oE 'Fatal:|Error:|Warning:' | sort | uniq -c || true
        docker rm -f study-mail
    fi
    docker network rm "$net"
}
trap finish EXIT
common=(--read-only --cap-drop ALL --security-opt no-new-privileges --pids-limit 128
    --tmpfs /tmp:rw,nosuid,nodev,noexec,size=32m)
network=(--network "$net" "${common[@]}")
mailbox() {
    docker run --rm --network none "${common[@]}" -e STUDY_CLOCK=1 -v "$tmp/data:/data" legalflow:inbox "$1"
}
status() {
    docker run --rm "${network[@]}" -e STUDY_CLOCK=1 -v "$tmp/config:/config:ro" legalflow:inbox status
}
ready() {
    for n in {1..15}; do
        if status > "$tmp/state" 2>/dev/null; then return; fi
        if [[ $(docker inspect study-mail -f '{{.State.Running}}') != true ]]; then break; fi
        sleep 1
    done
    status > /dev/null || echo "Нет связи с отдельным ящиком." >&2
    exit 1
}
service() {
    printf '2030-01-15T10:%02d:00Z\nstop\n' "$1" |
        docker run --rm -i "${network[@]}" -v "$tmp/private:/sample" \
            -v "$tmp/config:/config:ro" -v "$work/input:/input:ro" \
            -e LEGALFLOW_IMAP_CONFIG=/config/imap.json legalflow:test \
            service /input/source.json --db /sample/db --mail-dir /sample/mail --clock-stdin > "$tmp/check"
    ! grep -Eq 'PRIVATE-MARKER|Authentication-Results|BEGIN CERTIFICATE' "$tmp/check" || exit 1
}
for kind in move orders; do
    tmp="$work/$kind"
    mkdir -p "$tmp"/{data,config,private/mail,private/archive}
    sudo chown -R 65532:65532 "$tmp"/{data,config,private}
    sudo chmod 700 "$tmp"/{data,config,private}
    docker run --rm --network none "${common[@]}" -v "$tmp/data:/data" \
        -v "$tmp/config:/config" legalflow:inbox init
    if docker run --rm --network none "${common[@]}" -v "$tmp/data:/data" \
        -v "$tmp/config:/config" legalflow:inbox init; then exit 1; fi
    docker run -d --name study-mail --network-alias inbox "${network[@]}" \
        -v "$tmp/data:/data" legalflow:inbox
    ready
    jq -e '.validity > 0 and .messages == {}' "$tmp/state"
    docker network inspect "$net" | jq -e '.[0].Internal'
    docker inspect study-mail | jq -e '.[0] | .HostConfig.ReadonlyRootfs and .Config.User=="65532:65532" and
        (.HostConfig.PortBindings | length)==0 and
        ([.Mounts[] | select(.Type!="tmpfs") | .Destination] == ["/data"])'
    docker run --rm --network none "${common[@]}" -v "$tmp/private:/sample" \
        -v "$work/input:/input:ro" legalflow:test case /input/source.json \
        --db /sample/db --case-dir /sample/archive > "$tmp/start"
    jq -e '(.received|length)==1 and (.received[0].files[0]|contains("DTSTART:20300128T080000Z"))' "$tmp/start"
    service 0
    jq -e '.received==[] and .cases[0].mail_success=="2030-01-15T10:00:00Z"' "$tmp/check"
    mailbox ordinary
    mailbox "$kind"
    if [[ $kind == move ]]; then mailbox copy; fi
    status > "$tmp/before"
    jq -e --arg kind "$kind" '(.messages|to_entries|map(.value)|sort) ==
        (if $kind=="move" then [[],["\\Flagged"],["\\Seen"]] else [[],["\\Seen"]] end)' "$tmp/before"
    docker stop study-mail
    service 1
    jq -e '.received==[] and .warning and .cases[0].mail_success=="2030-01-15T10:00:00Z"' "$tmp/check"
    docker start study-mail
    ready
    cmp "$tmp/before" "$tmp/state"
    service 2
    jq -e --slurpfile inbox "$tmp/before" --arg kind "$kind" '
        ($inbox[0].messages|to_entries[]|select(.value==["\\Seen"])|.key) as $uid |
        (.mail_log|index("HEADERS "+$uid))!=null and (.mail_log|index("BODY "+$uid))==null and
        (.mail_results|map(.uid|tostring)|sort)==($inbox[0].messages|keys|sort) and
        ([.mail_results[]|select((.uid|tostring)!=$uid)|select(.status=="Полностью" and (.accepted|length)==1)
          |.accepted[0]|[.event,.result]]|sort)==
        (if $kind=="move" then [["a41","Добавлено"],["a41","Повтор письма"]] else [["a41","Добавлено"]] end)
    ' "$tmp/check"
    jq -e --slurpfile start "$tmp/start" --arg kind "$kind" '
        def field($name): split("\r\n") | map(select(startswith($name))) | first;
        $start[0].received[0].files[0] as $old | .received[0].files as $files |
        if .cases[0].mail_count==1 and .cases[0].mail_success=="2030-01-15T10:02:00Z" and
           (.received|length)==1 and (.received[0].text|contains("28.01.2030 11:00") and contains("30.01.2030 11:00")) and
           ($old|field("UID:"))!=null and ($old|field("UID:"))==($files[0]|field("UID:")) and
           ($files[0]|contains("DTSTART:20300130T080000Z")) and
           ($files[0]|field("SEQUENCE:")|split(":")[1]|tonumber) > ($old|field("SEQUENCE:")|split(":")[1]|tonumber) and
           (if $kind=="move" then ($files|length)==1 else
             ($files|length)==2 and ($files[1]|contains("DTSTART;VALUE=DATE:20300122")) end)
        then true else {warning, calls, review, mail_log, events:(.received|length)}|error(tostring) end' "$tmp/check"
    test "$(sudo find "$tmp/private/archive" -type f -iname '*.pdf' | wc -l)" = 1
    service 3
    jq -e '.received==[] and .mail_results==[] and .mail_log==["EXAMINE","UID SEARCH"] and
        .cases[0].mail_count==1 and .cases[0].mail_success=="2030-01-15T10:03:00Z"' "$tmp/check"
    test "$(sudo find "$tmp/private/archive" -type f -iname '*.pdf' | wc -l)" = 1
    status > "$tmp/after"
    cmp "$tmp/before" "$tmp/after"
    docker rm -f study-mail
done

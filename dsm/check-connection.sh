#!/usr/bin/env bash
# Не запускаем дополнение с внешней сетью. Сверяем его эффективные настройки.
set -euo pipefail
kit="$RUNNER_TEMP/kit"
sum=$(sha256sum "$kit/SHA256SUMS" | cut -d' ' -f1)
manage() {
    sudo sh "$root/release/manage.sh" "$sum" "$@"
}
deny() {
    if manage "$@"; then echo "Преждевременное разрешение." >&2; exit 1; fi
}
for mode in chat together; do
    root="$RUNNER_TEMP/test-$mode"
    sudo mkdir -m 700 "$root" "$root/release"
    sudo cp -R "$kit/." "$root/release/"
    sudo chmod 700 "$root/release"
    sudo chmod -R go-w "$root/release"
    sudo chmod 755 "$root/release"/{examples,input,control}
    sudo find "$root/release/examples" "$root/release/input" "$root/release/control" \
        -type f -exec chmod 644 {} +
    manage init
    project="lf-study-$(sudo sha256sum "$root/data/layout" | cut -c 1-16)"
    dc=(sudo docker compose --env-file /dev/null --profile '*' -p "$project" -f "$root/release/compose.yml")
    "${dc[@]}" config --format json | jq -e '
        (.networks | keys) == ["study"] and .networks.study.internal and
        (.services.chat.command == ["check","chat"]) and
        (.services.together.command == ["check","together"]) and
        (.services.journal | .network_mode == "none" and
            (.volumes|map(.target))==["/state"] and .volumes[0].read_only)'
    "${dc[@]}" -f "$root/release/$mode.yml" config --format json |
        jq -e --arg mode "$mode" '
            .services as $all | $all[$mode] as $s |
            ([$all | to_entries[] | select(.value.networks.outgoing != null or
                    ((.value.networks // {})|has("outgoing"))) | .key] == [$mode]) and
            ($s.networks|keys) == ["outgoing","study"] and
            $s.command == ["start",$mode] and $s.container_name == "legalflow-study-authorized-telegram" and
            $s.user == "65532:65532" and $s.read_only and ($s.ports|length)==0 and
            ($s.cap_drop|index("ALL")!=null) and
            ($s.volumes|map(select(.read_only!=true)|.target)|sort) == ["/archive","/mail","/state"] and
            ($s.volumes|map(.target)|sort) ==
                (if $mode=="chat" then ["/access","/archive","/control","/input","/mail","/notice","/pages","/run/kad","/state"]
                 else ["/access","/archive","/config","/control","/input","/mail","/notice","/pages","/private","/run/kad","/state"] end)
            and $all.browser.network_mode=="none" and ($all.inbox.networks | keys) == ["study"]'
    "${dc[@]}" -f "$root/release/probe.yml" config --format json |
        jq -e '.services.probe as $s | ($s.networks|keys) == ["outgoing","study"] and
            ($s.volumes | map(.target)|sort) == ["/control","/private"] and
            ($s.volumes | all(.read_only)) and ($s.ports|length)==0 and $s.read_only'
    deny ai-test
    deny ai-test invalid
    deny check-chat
    deny check-together
    deny retry-kad
    deny send-move
    deny publish-move
    deny repeat-mail
    # Отдельные вымышленные доступы. Никаких сетевых отправок.
    image="legalflow-study-service:$GITHUB_SHA"
    example=(docker run --rm --read-only --network none --cap-drop ALL --security-opt no-new-privileges
        -v "$root/data/access:/access" -v "$root/data/ai:/private"
        -v "$root/release/input:/input:ro" -w /input --entrypoint /usr/local/bin/python3 "$image" -B)
    "${example[@]}" -c '
import json, os
from pathlib import Path
from demo_ai_service import settings
from types import SimpleNamespace
os.umask(0o077)
settings("/legalflow", Path("/"), SimpleNamespace(base="http://127.0.0.1:54293"), document=True)
private = Path("/access")
rights = json.loads(Path("rights").read_text())
rights.update(owner=6767, private_chat=6768, since=12345600)
next(iter(rights["cases"].values()))["since"]=12345600
(private / "rights.json").write_text(json.dumps(rights))
(private / "bot-token").write_text("1:fictional-key")'
    deny check-chat
    "${example[@]}" -c '
import json
from pathlib import Path
file = Path("/access/rights.json")
rights = json.loads(file.read_text())
rights["private_chat"]=rights["owner"]
file.write_text(json.dumps(rights))'
    code=$(manage ai-info | jq -er '.["календарь"]["код"]')
    # Только базовое описание, сервер 127.0.0.1 внутри контейнера недоступен.
    "${dc[@]}" run --rm -T --no-deps probe probe "$code" |
        jq -e '.["обращений"] == 1 and .["источник"] == "Программа" and (.["файл"]|contains("20300130T080000Z"))'
    if "${dc[@]}" run --rm -T --no-deps probe probe "$(printf '%064d' 0)"; then exit 1; fi
    manage check-chat
    manage check-together
    sudo cp -a "$root/data/config/imap.json" "$root/expected"
    sudo sed -i 's/"host": "inbox"/"host": "wrong.invalid"/' "$root/data/config/imap.json"
    sudo grep -q 'wrong.invalid' "$root/data/config/imap.json"
    deny check-together
    sudo mv "$root/expected" "$root/data/config/imap.json"
    manage check-together
    "${example[@]}" -c '
from pathlib import Path
f = Path("/private/ai.json")
f.replace("/private/baseline")
f.write_text(Path("/private/baseline").read_text().replace("/private/ai-key", "/access/bot-token"))
f.chmod(0o600)'
    deny check-together
    "${example[@]}" -c 'from pathlib import Path; Path("/private/baseline").replace("/private/ai.json")'
    sudo chmod 644 "$root/data/access/bot-token"
    deny check-chat
    sudo chmod 600 "$root/data/access/bot-token"
    # Контейнеры без внешнего маршрута, локальный чат и локальная модель.
    manage start
    manage mail-status | jq -e '.messages == {}'
    closed() { "${dc[@]}" run --rm -T --no-deps "$@"; }
    clock() {
        closed -v "$PWD/dsm/check-clock.py:/trial.py:ro" -e PYTHONPATH=/input \
            --entrypoint /usr/local/bin/python3 "$mode" -B /trial.py "$1" "$mode"
    }
    if [[ "$mode" == chat ]]; then closed pages phone chat; fi
    clock open
    # Без выхода в сеть. Только в этой проверке задаём время предыдущих суток.
    daily() {
        closed --entrypoint /usr/local/bin/python3 daily -I -B -c '
from datetime import datetime, timedelta, timezone
import os
import sys
sys.path.insert(0, "/control")
from daily import run_once
os.umask(0o077)
run_once(datetime.now(timezone.utc) - timedelta(days=int(sys.argv[1])))' "$1"
    }
    if [[ "$mode" == together ]]; then
        daily 1
        daily 1
        copies="$root/data/copies"
        test "$(sudo find "$copies" -name index.json | wc -l)" = 1
        previous=$(sudo jq -er .id "$root/data/notice/last.json")
        sudo test -s "$copies/$previous/state/db"
        test "$(sudo find "$copies/$previous/archive" -name '*.pdf' | wc -l)" = 0
    fi
    clock busy
    if [[ "$mode" == chat ]]; then
        closed pages letter chat
    else
        "${dc[@]}" exec -T inbox /usr/local/bin/python3 -I -B /trial.py move
    fi
    if [[ "$mode" == together ]]; then
        manage mail-status > "$RUNNER_TEMP/messages.before"
        jq -e '(.messages | map(.)) == [["\\Flagged"]]' "$RUNNER_TEMP/messages.before"
    fi
    clock receipt
    if [[ "$mode" == together ]]; then
        manage mail-status > "$RUNNER_TEMP/messages.after"
        cmp "$RUNNER_TEMP/messages.before" "$RUNNER_TEMP/messages.after"
    fi
    if [[ "$mode" == chat ]]; then
        closed pages published chat
    else
        "${dc[@]}" exec -T inbox /usr/local/bin/python3 -I -B /trial.py copy
        closed pages published move
    fi
    clock repeat
    if [[ "$mode" == together ]]; then
        manage mail-status | jq -e '(.messages | map(.) | sort) == [[],["\\Flagged"]]'
    fi
    manage service-info | jq -e '.["чат"] == {"имитация":true,"позиция":206,"обработка":false,"ожидают":0,"без_подтверждения":false} and .["неизвестная_доставка"]==false'
    if [[ "$mode" == together ]]; then
        # Архив временно недоступен. Предыдущая версия остаётся.
        original=$(sudo find "$root/data/archive" -name '*.pdf')
        sudo mv "$original" "$root/away"
        if daily 0; then exit 1; fi
        sudo mv "$root/away" "$original"
        deny copies
        sudo jq -e --arg id "$previous" '.state=="error" and .id==$id' "$root/data/notice/last.json"
        test "$(sudo find "$copies" -name index.json | wc -l)" = 1
        # Копирование, пока служба уже ответила владельцу и ждёт следующую команду.
        clock copies &
        observer=$!
        for n in {1..30}; do
            if sudo test -f "$root/data/state/observed"; then break; fi
            sleep 1
        done
        sudo test -f "$root/data/state/observed"
        "${dc[@]}" up -d --no-build daily
        id=$("${dc[@]}" ps -q daily)
        docker inspect "$id" | jq -e '.[0] | .HostConfig.NetworkMode=="none" and
          ([.Mounts[]|select(.Type!="tmpfs")|.Destination]|sort) ==
            ["/archive","/control","/copies","/notice","/settings","/state"] and
          ([.Mounts[]|select(.Type!="tmpfs" and .RW)|.Destination]|sort) == ["/copies","/notice"]'
        wait "$observer"
        manage copies
        "${dc[@]}" stop daily
        daily 0
        key=$(sudo jq -er .id "$root/data/notice/last.json")
        test "$key" != "$previous"
        test "$(sudo find "$copies" -name index.json | wc -l)" = 2
        test "$(sudo find "$copies/$key/archive" -name '*.pdf' | wc -l)" = 1
        sudo test -s "$copies/$previous/state/db"
        if sudo grep -arqE 'fictional-key|BEGIN CERTIFICATE' "$copies"; then exit 1; fi
        # Повреждение вчерашней копии остаётся видимым при исправной сегодняшней.
        sudo mv "$copies/$previous/index.json" "$root/damaged"
        daily 0
        deny copies
        sudo jq -e --arg id "$key" '.state=="damaged" and .id==$id' "$root/data/notice/last.json"
        sudo mv "$root/damaged" "$copies/$previous/index.json"
        daily 0
        manage copies
        manage restore "$key"
        sudo diff -qr "$root/data/archive" "$root/data/test-archive"
        closed --entrypoint /usr/local/bin/python3 inspect -I -B -c '
import json, sqlite3, subprocess
from pathlib import Path
with sqlite3.connect("file:/state/db?mode=ro", uri=True) as db:
    def one(q):
        (v,), = db.execute(q).fetchall()
        return v
    chat = json.loads(one("SELECT state FROM telegram"))
    assert not Path("/settings/rights").exists()
    assert chat["policy"]["owner"] == chat["policy"]["private_chat"] == 17
    assert chat["policy"]["since"] == 100
    assert chat["policy"]["cases"] == {
        "https://kad.arbitr.ru/Card/romashka11.first.demo": dict(since=100, subscribed=True)}
    assert chat["offset"] > 300
    assert one("SELECT COUNT(*) FROM mail_receipts") >= 2
    identity = json.loads(one("SELECT identity FROM hearings"))
scenario = Path("/tmp/saved")
scenario.write_text(json.dumps(dict(as_of="2030-01-15T16:00:00Z", hearing=identity, reports=[])))
data = subprocess.check_output(["/legalflow", "calendar", scenario, "--db", "/state/db"])
assert b"DTSTART:20300130T080000Z" in data
original, = Path("/archive").rglob("*.pdf")
text = subprocess.check_output(["pdftotext", "-f", "2", original, "-"]).decode()
assert "30 января" in text and "Перенести" in text'
    fi
    clock sweep
    manage ai-report | jq -e --arg mode "$mode" '.["обращений"] == (if $mode=="together" then 3 else 0 end)'
    manage stop
done

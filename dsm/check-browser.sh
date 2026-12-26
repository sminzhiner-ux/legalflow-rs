#!/usr/bin/env bash
# Только на стандартном сервере GitHub Actions. Оба контейнера без сети.
set -euo pipefail
tmp="$RUNNER_TEMP/browser-check"
mkdir -p "$tmp"/{exchange,input,private/mail,private/archive}
bash dsm/browser-profile.sh > "$tmp/browser.json"
docker build -t legalflow:browser -f dsm/browser.Dockerfile target/x86_64-unknown-linux-musl/release
cp examples/mail/* "$tmp/private/mail/"
cp examples/case.json "$tmp/input/source.json"
cp examples/kad/*.html "$tmp/input/"
jq '.client="seller" | .mode="monitor" | .query="https://kad.arbitr.ru/Card/romashka11.first.demo"' \
    examples/kad/open.json > "$tmp/input/open.json"
sudo chown -R 65532:65532 "$tmp/exchange" "$tmp/private"
sudo chmod 700 "$tmp/exchange" "$tmp/private"
common=(--network none --read-only --cap-drop ALL --security-opt no-new-privileges
    --tmpfs /tmp:rw,nosuid,nodev,noexec,size=256m --pids-limit 256)
docker run -d --name browser "${common[@]}" --init --shm-size 256m \
    --security-opt "seccomp=$tmp/browser.json" -v "$tmp/exchange:/run/kad" legalflow:browser
trap 'docker logs browser; docker rm -f browser' EXIT
for n in {1..30}; do
    if sudo test -S "$tmp/exchange/render.sock"; then break; fi
    sleep 1
done
docker inspect browser | jq -e '.[0] | .HostConfig.NetworkMode == "none" and
    .HostConfig.ReadonlyRootfs and .Config.User == "65532:65532" and
    ([.Mounts[] | select(.Type != "tmpfs") | .Destination] == ["/run/kad"])'
docker exec browser sh -ec 'test ! -e /private && test ! -e /input && test ! -e /var/run/docker.sock'
# Пустая страница позволяет отличить ошибку запуска песочницы от ошибки разбора карточки.
timeout 50 docker exec browser sh -ec '
    export HOME="$(mktemp -d)"
    cd "$HOME"
    chromium --headless --dump-dom --user-data-dir=profile about:blank | grep -q "<html>"
'
run_app() {
    docker run -i --rm "${common[@]}" -v "$tmp/exchange:/run/kad:ro" \
        -v "$tmp/input:/input:ro" -v "$tmp/private:/private" \
        "${settings[@]}" \
        legalflow:test "$@"
}
socket=(-e LEGALFLOW_KAD_SOCKET=/run/kad/render.sock)
pages=(-e LEGALFLOW_KAD_PAGES=/input)
settings=("${socket[@]}" "${pages[@]}")
run_app case /input/open.json --db /private/db --kad-pages /input |
    jq -e 'if .kad_count == 40 and .plan[0].start == "2030-01-28T08:00:00Z" then true
        else {kad_count, plan, gap} | error(tostring) end'
page=romashka11.first.demo.html
echo '<form id="confirm"></form>' > "$tmp/input/$page"
tick() {
    printf '%s\nstop\n' "$1" | run_app service /input/source.json --db /private/db \
        --mail-dir /private/mail --clock-stdin
}
start=2030-01-15T09:00:00Z
tick "$start" | jq -e '.recovery.remaining == 1 and (.received | length) == 1'
settings=("${pages[@]}")
tick 2030-01-15T09:04:00Z | jq -e '.recovery.remaining == 1 and .calls == [] and
    .cases[0].mail_count == 1 and (.service_delivery | length) == 1'
settings=("${socket[@]}")
tick "2030-01-15T09:04:30Z restore $start" | jq -e '.recovery.remaining == 1 and .calls == []'
settings=("${socket[@]}" "${pages[@]}")
tick "2030-01-15T09:05:00Z restore $start" | jq -e '.recovery.remaining == 1 and .received == []'
cp "examples/kad/$page" "$tmp/input/$page"
tick "2030-01-15T09:06:00Z restore $start" | jq -e '.paused_since == null and
    (.calls | length) == 1 and .cases[0].gap == null and (.alerts | length) == 1'
docker stop browser
tick 2030-01-15T15:00:00Z | jq -e '.cases[0].gap != null and
    .cases[0].mail_success == "2030-01-15T15:00:00Z"'

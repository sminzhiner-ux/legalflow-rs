#!/usr/bin/env bash
# Две независимые установки на стандартном сервере GitHub. Ни одного рабочего доступа.
set -euo pipefail
kit="$RUNNER_TEMP/kit"
sum=$(sha256sum "$kit/SHA256SUMS" | cut -d' ' -f1)
manage() {
    sudo sh "$root/release/manage.sh" "$sum" "$@"
}
reject() {
    if manage "$1"; then echo "Ошибочно разрешено действие $1" >&2; exit 1; fi
}
for mode in move orders; do
    root="$RUNNER_TEMP/trial-$mode"
    sudo mkdir -m 700 "$root" "$root/release"
    sudo cp -R "$kit/." "$root/release/"
    sudo chmod 700 "$root/release"
    sudo chmod -R go-w "$root/release"
    sudo chmod 755 "$root/release"/{examples,input,control}
    sudo find "$root/release/examples" "$root/release/input" "$root/release/control" -type f -exec chmod 644 {} +
    if [[ $mode == move ]]; then
        sudo touch "$root/release/.env"
        reject init
        sudo test ! -e "$root/data"
        sudo mv "$root/release/.env" "$root/unlisted"
        sudo cp "$root/release/input/source.json" "$root/saved"
        echo broken | sudo tee -a "$root/release/input/source.json" >/dev/null
        reject init
        sudo test ! -e "$root/data"
        sudo cp "$root/saved" "$root/release/input/source.json"
    fi
    manage init
    manage check
    sudo mkdir -p "$root/alternate/release"
    sudo env CDPATH="$root/alternate" sh -ec 'cd "$1" && sh release/manage.sh "$2" check' sh "$root" "$sum"
    reject init
    if [[ $mode == move ]]; then
        sudo mv "$root/data/archive" "$root/data/first"
        sudo ln -s inbox "$root/data/archive"
        reject start
        sudo unlink "$root/data/archive"
        sudo mkdir -m 700 "$root/data/archive"
        sudo chown 65532:65532 "$root/data/archive"
        reject start
        sudo rmdir "$root/data/archive"
        sudo mv "$root/data/first" "$root/data/archive"
        manage start
        project="lf-study-$(sudo sha256sum "$root/data/layout" | cut -c 1-16)"
        dc=(sudo env DOCKER_CONFIG="$root/release" docker compose --env-file /dev/null --profile '*' -p "$project" -f "$root/release/compose.yml")
        "${dc[@]}" create --no-build service
        for name in inbox service browser; do
            id=$("${dc[@]}" ps --all -q "$name")
            docker inspect "$id" | jq -e --arg name "$name" '.[0] |
                .HostConfig.ReadonlyRootfs and .Config.User=="65532:65532" and
                (.HostConfig.CapDrop | index("ALL")!=null) and
                (.HostConfig.SecurityOpt | any(startswith("no-new-privileges"))) and
                (.HostConfig.PortBindings|length)==0 and
                (.Config.Env | all(test("^(https?|all|ftp|no)_proxy=";"i") | not)) and
                ([.Mounts[]|select(.Type!="tmpfs")|.Destination]|sort) ==
                    (if $name=="browser" then ["/run/kad"] elif $name=="inbox" then ["/data"]
                     else ["/archive","/config","/input","/mail","/pages","/run/kad","/state"] end) and
                (if $name=="browser" then .HostConfig.NetworkMode=="none"
                 elif $name=="service" then
                   ([.Mounts[]|select(.Type!="tmpfs" and .RW)|.Destination]|sort) == ["/archive","/mail","/state"]
                 else true end)'
        done
        docker network inspect "${project}_study" | jq -e '.[0].Internal'
        manage stop
    fi
    manage "$mode"
    reject "$mode"
    manage start
    manage mail-status > "$RUNNER_TEMP/flags.before"
    jq -e --arg kind "$mode" '(.validity>0) and (.messages|map(.)|sort)==
        (if $kind=="move" then [[],["\\Flagged"],["\\Seen"]] else [[],["\\Seen"]] end)' "$RUNNER_TEMP/flags.before"
    manage stop
    manage start
    manage mail-status > "$RUNNER_TEMP/flags.after"
    cmp "$RUNNER_TEMP/flags.before" "$RUNNER_TEMP/flags.after"
    manage stop
    test "$(sudo find "$root/data/archive" -iname '*.pdf' -type f | wc -l)" = 1
    sudo test -s "$root/data/state/db"
done

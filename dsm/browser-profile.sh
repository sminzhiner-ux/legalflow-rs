#!/usr/bin/env bash
# Профиль Moby для amd64. Для песочницы Chromium нужны собственные пространства имён.
set -euo pipefail
original=$(mktemp)
trap 'rm -f "$original"' EXIT
curl -fsSL --retry 4 --retry-delay 3 --retry-max-time 48 \
    https://raw.githubusercontent.com/moby/moby/v27.4.0/profiles/seccomp/default.json -o "$original"
test "$(git hash-object --no-filters "$original")" = c4d91109c3a5b9be1a89d8fc8b0e820c9558c365
# Moby отфильтровывает chroot при cap-drop ALL. Chromium вызывает его уже
# внутри собственного пространства имён. Полномочий контейнеру не добавляем.
jq '.syscalls += [{"names":["clone","unshare","setns","chroot"],"action":"SCMP_ACT_ALLOW"}]' "$original"

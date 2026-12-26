#!/usr/bin/env bash
# Запускается на стандартном сервере GitHub после испытания всех трёх образов.
set -euo pipefail
[[ "$GITHUB_SHA" =~ ^[0-9a-f]{40}$ ]]
kit="$RUNNER_TEMP/kit"
mkdir -p "$kit"/{input,examples,control}
cp dsm/kit/{backup,inspect_trial}.py "$kit/control/"
cp dsm/kit/{manage.sh,README.md} "$kit/"
cp dsm/kit/page.py "$kit/examples/"
cp dsm/kit/check.py tools/{demo_scenario,demo_telegram,demo_ai,demo_ai_service}.py "$kit/input/"
cp "$RUNNER_TEMP/browser-check/browser.json" "$kit/"
sed "s/RELEASE/$GITHUB_SHA/g" dsm/kit/compose.yml > "$kit/compose.yml"
cp examples/kad/romashka11.first.demo.html "$kit/examples/initial.html"
# В короткой истории есть одно назначение a40. В отличие от примера
# с явным номером акта в 2.txt, письмо IMAP указывает предыдущую дату.
published="$RUNNER_TEMP/browser-check/input/romashka11.first.demo.html"
grep -Fq 'data-session="session" data-order="1"' "$kit/examples/initial.html"
sed '/<li id="a41"/,/<\/li>/ s/data-order="3"/data-order="2"/' "$published" > "$kit/examples/published.html"
grep -Fq 'data-session="session" data-order="2"' "$kit/examples/published.html"
printf '%s\n' '<form id="confirm"></form>' > "$kit/examples/challenge.html"
jq '.cards[0].deadlines=[]' examples/case.json > "$kit/input/source.json"
printf '%s\n' '[{"link":"https://kad.arbitr.ru/Card/romashka11.first.demo","directory":"/archive"}]' \
    > "$kit/input/folders.json"
PYTHONPATH=tools /usr/bin/python3 -B -c 'from demo_telegram import rights; from pathlib import Path; import sys; rights(Path(sys.argv[1]))' "$kit/input"
for kind in move orders; do
    flags=()
    if [[ "$kind" == orders ]]; then flags=(--deadlines); fi
    /usr/bin/python3 -B tools/pdf_study/demo.py --initial-eleven "${flags[@]}" > "$kit/examples/$kind.pdf"
done
tags=()
for name in service browser inbox; do
    source=$name
    if [[ $name == service ]]; then source=test; fi
    tag="legalflow-study-$name:$GITHUB_SHA"
    docker tag "legalflow:$source" "$tag"
    echo "$tag $(docker image inspect --format '{{.Id}}' "$tag")" >> "$kit/IMAGES"
    tags+=("$tag")
done
docker save -o "$kit/images.tar" "${tags[@]}"
docker image rm "${tags[@]}"
cd "$kit"
echo "$GITHUB_SHA" > REVISION
find . -type f ! -name SHA256SUMS -print0 | LC_ALL=C sort -z | xargs -0 sha256sum > SHA256SUMS
echo "Контрольная сумма описи для $GITHUB_SHA" >> "$GITHUB_STEP_SUMMARY"
sha256sum SHA256SUMS | tee -a "$GITHUB_STEP_SUMMARY"

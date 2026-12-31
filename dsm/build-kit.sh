#!/usr/bin/env bash
# Запускается на стандартном сервере GitHub после испытания всех трёх образов.
set -euo pipefail
[[ "$GITHUB_SHA" =~ ^[0-9a-f]{40}$ ]]
kit="$RUNNER_TEMP/kit"
mkdir -p "$kit"/{input,examples,control}
mkdir -p "$kit/watch"
cp dsm/watch/{watch,digest}.py dsm/watch/README.md "$kit/watch/"
cp dsm/kit/{backup,inspect_trial,run,daily}.py "$kit/control/"
cp dsm/kit/measure.py "$kit/control/"
/usr/bin/python3 -I -B dsm/kit/measure.py page > "$kit/WEEK.html"
cp dsm/kit/{manage.sh,README.md,WEEK.md} "$kit/"
cp dsm/kit/probe.yml "$kit/"
cp dsm/kit/page.py examples/mail/2.headers "$kit/examples/"
# В комплекте a40 — первое назначение, a41 — следующий акт.
sed 's/^Заседание: session | 3 | /Заседание: session | 2 | /' examples/mail/2.txt > "$kit/examples/2.txt"
grep -Fq 'Заседание: session | 2 | ' "$kit/examples/2.txt"
/usr/bin/python3 -B tools/pdf_study/demo.py > "$kit/examples/phone.pdf"
for mode in chat together; do
    sed "s/MODE/$mode/g" dsm/kit/linked.yml > "$kit/$mode.yml"
done
cp dsm/kit/{check,route}.py dsm/check-week.py tools/{demo_scenario,demo_telegram,demo_ai,demo_ai_service}.py "$kit/input/"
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
    sha256sum "$kit/examples/$kind.pdf" | cut -d' ' -f1 > "$kit/input/$kind.sha256"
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

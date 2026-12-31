"use strict";
const $ = id => document.getElementById(id);
const data = JSON.parse($("snapshot").textContent);
const labels = {added:"Добавлен", moved:"Переименован или перемещён",
  missing:"Не найден", returned:"Снова доступен", changed:"Содержимое изменилось"};
const warnings = {check_source:"Проверьте исходное дело и приём", check_target:"Проверьте целевое дело",
  file_missing:"Редакция не найдена", other_version:"В папке другая редакция"};
const leaf = path => path.split("/").at(-1);
const date = value => new Date(value).toLocaleString("ru-RU", {dateStyle:"short", timeStyle:"short"});
const local = location.protocol === "file:" && !location.hostname;
const inPlace = local && (!data.here ||
  decodeURIComponent(new URL(".", location.href).pathname).endsWith("/" + data.here + "/"));
if (data.target) {
  const title = data.target.client ? "Обзор клиента" : "Карточка дела";
  document.querySelector("h1").textContent = title;
  document.title = title + " | LegalFlow";
}

function relativeLink(path) {
  const from = data.here.split("/");
  const to = path.split("/");
  let start = 0;
  while (start < from.length && from[start] === to[start]) start++;
  return "../".repeat(from.length - start) + (to.slice(start).map(encodeURIComponent).join("/") || "./");
}

function display(path) {
  if (!data.here) return data.folder + (data.windows ? "\\" + path.replaceAll("/", "\\") : "/" + path);
  if (!inPlace) return path;
  const full = decodeURIComponent(new URL(relativeLink(path), location.href).pathname);
  return /^\/[a-z]:\//i.test(full) ? full.slice(1).replaceAll("/", "\\") : full;
}

function add(parent, tag, text = "", cls = "") {
  const child = document.createElement(tag);
  child.className = cls;
  child.textContent = text;
  parent.append(child);
  return child;
}

function button(parent, title, fn) {
  const b = add(parent, "button", title);
  b.addEventListener("click", fn);
  return b;
}

function fileState(file) {
  return Object.hasOwn(data.files, file.path) ? data.files[file.path] : "";
}

function openFile(parent, file, label) {
  const parts = file.path.split("/");
  if (!inPlace || !fileState(file) || fileState(file) === "pending" ||
      parts.some(p => !p || p.startsWith(".") || /[\\:\u202a-\u202e\u2066-\u2069]/u.test(p)) ||
      !/\.(pdf|txt|jpe?g|png|tiff?|docx|xlsx|odt|ods)$/iu.test(file.path)) return;
  const full = display(file.path);
  const normal = data.windows ? full.replaceAll("\\", "/") : full;
  const base = data.windows ? "file:///" + normal.slice(0, 2) : "file://";
  const path = data.windows ? normal.slice(2) : normal;
  if (!data.here && (!path.startsWith("/") || path.startsWith("//"))) return;
  const link = add(parent, "a", label);
  link.href = data.here ? relativeLink(file.path) : base + path.split("/").map(encodeURIComponent).join("/");
  link.target = "_blank";
  link.rel = "noopener noreferrer";
}

function copy(parent, field, title) {
  if (!inPlace) return;
  const notice = add(parent, "span", "", "muted");
  notice.role = "status";
  button(parent, title, async () => {
    try {
      await navigator.clipboard.writeText(field.textContent);
      notice.textContent = "Путь скопирован";
    } catch {
      const range = document.createRange();
      range.selectNodeContents(field);
      const selection = getSelection();
      selection.removeAllRanges();
      selection.addRange(range);
      notice.textContent = "Путь выделен. Нажмите Ctrl+C.";
    }
  });
  parent.append(notice);
}

function words(value) {
  return value.normalize("NFC").toLowerCase().replaceAll("ё", "е").match(/[\p{L}\p{N}]+/gu) || [];
}

// Только подсказка при поиске. Совпадение не связывает дела и не подтверждает источник.
function stem(word) {
  const short = word.replace(/(иями|ами|ями|ого|его|ому|ему|ых|их|ой|ый|ая|ое|ые|ую|ий|ом|ем|ов|ев|ах|ях|ам|ям|а|о|е|и|ы|у|ю|я)$/u, "");
  return short.length >= 4 ? short : word;
}

function matches(search, title, fields) {
  const terms = words(title);
  const skipped = (x, list) => list.some(t => t === x ||
    (x.length >= 3 && !/\d/u.test(x) && (t.startsWith(x) || stem(t) === stem(x))));
  const more = search.filter(x => !skipped(x, terms));
  return !more.length || fields.some(field => {
    const list = words(field);
    return more.every(x => skipped(x, list));
  });
}

function describe(c, position) {
  const links = data.links.filter(l => l.decision.target_case === c.id);
  const incoming = data.receipts.filter(r => r.case_id === c.id);
  const flags = [];
  if (c.missing_since) flags.push("Папка не найдена с " + date(c.missing_since));
  if (c.duplicate_code) flags.push("Код повторяется у клиента. Проверьте обе папки.");
  if (!c.code) flags.push("Уточните код дела.");
  if (data.confirmed && !data.confirmed.includes(c.id)) flags.push("Папка вне утверждённого списка дел.");
  if (incoming.some(r => r.pending)) flags.push("Не все поступления подтверждены.");
  const notes = [...flags];
  if (links.some(l => !l.current)) notes.push("Проверьте редакции в производствах.");
  if (c.files.some(d => d.current.kind === "missing" || d.current.kind === "changed")) {
    notes.push("Есть пропавшие или изменённые документы.");
  }
  const title = leaf(c.path);
  const fields = [
    ...c.previous_paths.map(leaf), ...c.folders.map(leaf),
    ...c.files.flatMap(d => [d.current, ...d.history].map(v => leaf(v.file.path))),
    ...links.map(l => l.decision.proceeding),
    ...incoming.flatMap(r => [r.form, ...(r.form.related || [])].map(input =>
      [r.form.source, input.title, input.file, r.form.id].join(" ")))
  ];
  return {c, client:c.client, title, fields, pair:data.pairs[position], notes, links, incoming};
}

function sources(parent, doc, incoming) {
  for (const r of incoming) {
    const forms = [r.form, ...(r.form.related || [])];
    [r, ...(r.parts || [])].forEach((part, i) => {
      if (part.document !== doc.id) return;
      const input = forms[i];
      const note = part.placed.sha256 === doc.current.file.sha256 ? "" : " · прежняя редакция";
      add(parent, "p", [r.form.id, r.form.received, r.form.source, input.file].join(" · ") + note);
      if (i) add(parent, "p", input.role + " к файлу «" + input.for + "» по бланку", "muted");
      add(parent, "div", part.placed.sha256, "fingerprint");
    });
  }
}

function documentRow(group, doc, incoming) {
  const {kind, file, at} = doc.current;
  const row = add(group, "details");
  const title = add(row, "summary");
  add(title, "span", leaf(file.path));
  const state = fileState(file);
  const pending = state === "pending";
  const issue = pending || kind === "missing" || kind === "changed";
  const status = pending ? "Приём прерван" : labels[kind];
  add(title, "span", status, issue ? "badge warn" : "badge");
  const body = add(row, "div");
  add(body, "div", [date(at), file.size.toLocaleString("ru-RU") + " Б", "Запись " + doc.id].join(" · "), "muted");
  if (state === "package") add(body, "p", "Экземпляр в комплекте. Факт отправки проверьте по подтверждению.", "muted");
  const field = add(body, "div", display(file.path), "path");
  add(body, "div", "SHA-256 " + file.sha256, "fingerprint");
  if (kind !== "missing" && !pending) {
    const actions = add(body, "div", "", "actions");
    openFile(actions, file, "Открыть файл");
    copy(actions, field, "Скопировать путь");
  }
  if (doc.candidates) {
    add(body, "p", "Возможных совпадений " + doc.candidates + ". Выберите после проверки.", "warning");
    for (const path of doc.verify) add(body, "div", path, "path");
  }
  sources(body, doc, incoming);
  if (doc.history.length) {
    const timeline = add(body, "ol", "", "timeline");
    for (const prev of [...doc.history].reverse()) {
      const entry = add(timeline, "li", labels[prev.kind] + " · " + date(prev.at));
      add(entry, "div", prev.file.path, "path");
      add(entry, "div", prev.file.sha256, "fingerprint");
    }
  }
}

function show(item) {
  const main = $("detail");
  main.replaceChildren();
  if (!inPlace) add(main, "p", "Страница открыта вне своей локальной папки. Сформируйте её заново.", "warning");
  if (data.target?.client) add(main, "p", "Только дела из утверждённого списка клиента", "muted");
  if (!item) {
    add(main, "h2", "Нет совпадений");
    add(main, "p", "Измените запрос или сбросьте фильтры.", "empty");
    return;
  }
  const {client, title, notes, c, incoming, links} = item;
  const intro = add(main, "div", "", "row");
  add(intro, "span", client);
  add(intro, "span", c ? "Запись " + c.id : "Без дела", "badge");
  add(main, "h2", title);
  for (const text of notes) add(main, "p", text, "warning");
  const field = add(main, "div", display(c ? c.path : item.file.path), "path");
  const controls = add(main, "div", "", "actions");
  if (!c) {
    openFile(controls, item.file, "Открыть файл");
    copy(controls, field, "Скопировать путь");
    add(main, "p", "SHA-256 " + item.file.sha256, "fingerprint");
    return;
  }
  if (!c.missing_since) copy(controls, field, "Скопировать путь к папке");
  for (const path of c.previous_paths) add(main, "p", "Прежняя папка · " + path, "muted");
  if (links.length) {
    add(main, "h3", "Производства");
    const group = add(main, "div", "", "group");
    for (const {decision, current, state} of links) {
      const line = add(group, "div", "", "item");
      const about = add(line, "div", decision.proceeding);
      add(about, "div", "Исходное дело " + decision.source_case + " · Документ " + decision.document, "muted");
      if (!current) add(line, "span", warnings[state], "badge warn");
      else {
        add(about, "div", current.path, "path");
        openFile(line, current, "Открыть редакцию");
      }
      add(about, "div", decision.sha256, "fingerprint");
    }
  }
  const present = c.files.filter(d => d.current.kind !== "missing").length;
  add(main, "h3", "Документы · " + present + " из " + c.files.length);
  if (!c.files.length) add(main, "p", "В описи пока нет документов по этому делу.", "empty");
  const group = add(main, "div", "", "group");
  for (const doc of c.files) documentRow(group, doc, incoming);
}

data.receipts.forEach((r, i) => {r.pending = data.pending[i];});
const all = data.cases.map(describe);
for (const file of data.loose) all.push({client:file.client, file, title:leaf(file.path),
  fields:[file.path], notes:["Файл без дела. Уточните принадлежность."]});
for (const name of new Set(data.clients)) add($("client"), "option", name).value = name;
add($("dates"), "div", "Проверено " + date(data.checked));
add($("dates"), "div", "Обзор создан " + date(data.created));
let selected;
function filter() {
  const search = words($("words").value);
  const results = all.filter(item => (!$("client").value || item.client === $("client").value)
    && (!$("review").checked || item.notes.length)
    && matches(search, item.client + " " + item.title, item.fields));
  if (!results.includes(selected)) selected = results[0];
  const cases = results.filter(item => item.c);
  const visible = cases.filter(item => !item.c.missing_since);
  const pairs = new Set(visible.filter(item => item.pair).map(item => JSON.stringify(item.pair)));
  const count = $("count");
  count.replaceChildren();
  add(count, "div", "Папки на месте · " + visible.length + " / Не найдены · " + (cases.length - visible.length));
  add(count, "div", "Пар клиент + код · " + pairs.size + " / Без дела · " + (results.length - cases.length));
  const list = $("list");
  list.replaceChildren();
  for (const item of results) {
    const row = button(list, "", () => {
      list.querySelector("[aria-current]")?.removeAttribute("aria-current");
      row.setAttribute("aria-current", "true");
      selected = item;
      show(item);
      if (matchMedia("(max-width:760px)").matches) $("detail").scrollIntoView();
    });
    if (item === selected) row.setAttribute("aria-current", "true");
    add(row, "small", item.client);
    add(row, "span", item.title);
    if (item.c?.missing_since) add(row, "span", "Папка не найдена", "flag");
    else if (item.notes.length) add(row, "span", item.c ? "Проверить" : "Без дела", "flag");
  }
  show(selected);
}
for (const id of ["words", "client", "review"]) $(id).addEventListener("input", filter);
$("reset").addEventListener("click", () => {
  $("words").value = $("client").value = "";
  $("review").checked = false;
  selected = undefined;
  filter();
  $("words").focus();
});
filter();

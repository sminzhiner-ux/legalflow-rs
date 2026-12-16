// Только DOM учебного формата. Содержимое шаблона не добавляем в активный документ.
const page = document.createElement("template");
page.innerHTML = html;

function requireField(value) {
    if (!value) throw new Error();
    return value;
}

function one(parent, selector) {
    const nodes = parent.querySelectorAll(":scope > " + selector);
    requireField(nodes.length === 1);
    return nodes[0];
}

function text(parent, selector) {
    const element = one(parent, selector);
    requireField(!element.childElementCount);
    return requireField(element.textContent.trim());
}

function number(value) {
    requireField(/^(0|[1-9]\d*)$/.test(value));
    const n = Number(value);
    requireField(Number.isSafeInteger(n));
    return n;
}

function children(parent, tag) {
    const nodes = Array.from(parent.children);
    requireField(nodes.every(element => element.matches(tag)));
    return nodes;
}

function profile(card) {
    const parties = children(one(card, "ul.parties"), "li").map(row => ({
        id: requireField(row.id), name: text(row, "b"), role: text(row, "span")
    }));
    return {
        link: requireField(one(card, "a").getAttribute("href")),
        binding: card.dataset.key,
        number: text(card, "a"), court: text(card, ".court"),
        stage: text(card, ".stage"), title: text(card, "h1"), parties,
        deadlines: []
    };
}

function hearing(section) {
    const id = requireField(section.dataset.session);
    const order = number(section.dataset.order);
    const status = text(section, "strong");
    let decision;
    if (status === "Отменено") {
        requireField(section.childElementCount === 1);
        decision = {kind: "cancelled"};
    } else if (status === "Время уточняется") {
        requireField(section.childElementCount === 1);
        decision = {kind: "unclear"};
    } else {
        requireField(status === "Назначено" || status === "Перенесено");
        const start = text(section, "time");
        requireField(/^\d{4}-\d\d-\d\d \d\d:\d\d$/.test(start));
        const room = section.querySelector("i") ? text(section, "i") : null;
        requireField(section.childElementCount === (room ? 4 : 3));
        decision = {kind: "scheduled", local: start.replace(" ", "T") + ":00",
            zone: text(section, "span"), room};
    }
    return {id, order, decision};
}

function eventRow(row) {
    const event = {id: requireField(row.id), date: text(row, "time"),
        title: text(row, "b"), published: text(row, "em"),
        pdfs: [...row.querySelectorAll(":scope > a[href]")].map(a => a.getAttribute("href"))};
    event.document_kind = event.title;
    if (row.matches(".hearing")) {
        event.document_kind = "Определение";
        requireField(row.childElementCount === 4 + event.pdfs.length);
        event.hearing = hearing(one(row, "section"));
    } else {
        requireField(!row.className && row.childElementCount === 3 + event.pdfs.length);
    }
    return event;
}

function history(card) {
    children(card, "a, h1, p.court, p.stage, ul.parties, p.caption, ol.history, footer");
    const list = one(card, "ol.history");
    const rows = children(list, "li");
    requireField(card.querySelectorAll("ol").length === 1);
    if (rows.length !== number(list.dataset.total) ||
        list.nextElementSibling !== card.lastElementChild ||
        card.lastElementChild?.tagName !== "FOOTER" ||
        text(card, "footer") !== "Конец истории") {
        return {complete: false, events: [], error: "история загружена не полностью"};
    }
    const events = rows.map(eventRow);
    requireField(new Set(events.map(event => event.id)).size === rows.length);
    return {complete: true, events};
}

function extract(root) {
    if (hasChallenge(root)) return {challenge: true};
    if (root.querySelector(".js-case-card-content")) return chronology(root);
    const main = root.querySelector("main");
    requireField(main && root.querySelectorAll("main").length === 1);
    requireField(Array.from(root.children).every(e => e === main || e.matches("meta[charset]")));
    const articles = children(main, "article");
    if (main.className === "results") {
        requireField(articles.length === number(main.dataset.total));
        return {results: articles.map(profile)};
    }
    requireField(main.className === "card" && articles.length === 1);
    const card = articles[0];
    const result = profile(card);
    try {
        result.kad = history(card);
    } catch {
        result.kad = {complete: false, events: [], error: "история не распознана"};
    }
    return {card: result};
}

let result;
try {
    result = extract(page.content);
} catch {
    result = null;
}
// Вывод через textContent. Не допускаем HTML-сущностей в JSON после сериализации DOM.
document.querySelector("pre").textContent = JSON.stringify(result)
    .replaceAll("&", "\\u0026").replaceAll("<", "\\u003c").replaceAll(">", "\\u003e");
document.currentScript.remove();

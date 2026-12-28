// Выполняется в странице. Вызов получает только ключ раздела и номер страницы.
// Возвращаем поля строки и ссылки на оригиналы, без HTML и реквизитов доступа.
module.exports = function inspect({ section, target, action, expected }) {
    const all = (parent, selector) => Array.from(parent.querySelectorAll(selector));
    const visible = node => node.getClientRects().length && node.checkVisibility({
        opacityProperty: true, visibilityProperty: true
    });
    const shown = (parent, selector) => all(parent, selector).filter(visible);
    const text = node => (node?.textContent || "").replace(/\s+/g, " ").trim();
    const fail = {status: "incomplete"};
    const loading = {status: "pending"};
    if (!document.body) return loading;
    const parts = [];
    const nodes = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
    while (nodes.nextNode()) {
        const node = nodes.currentNode;
        if (node.data.trim() && visible(node.parentElement) &&
            !node.parentElement.closest("script,style,noscript,template,[hidden]")) parts.push(node.data);
    }
    const challenge = /captcha|капч[аиу]|подтвердите,?\s+что\s+вы|не\s+робот|провер[кя][а-я]*\s+браузер|проверка\s+безопасности|введите\s+текст\s+с\s+картинки/i;
    const textParts = parts.join(" ");
    if (challenge.test(textParts) || challenge.test(parts.join("")) ||
        shown(document, "iframe, form, input, [role=dialog]").some(el =>
            /captcha|challenge|^confirm$/i.test([el.id, el.className,
                el.getAttribute("src"), el.getAttribute("action")].join(" ").trim()))) {
        return {status: "confirmation"};
    }
    if (/доступ\s+(ограничен|запрещ[её]н)/i.test(textParts)) return {status: "denied"};
    if (document.readyState !== "complete") return loading;
    const headers = all(document, ".js-chrono-item-header");
    if (!headers.length) return {...loading, absent: true};
    if (!headers.every(visible)) return fail;
    const caseNos = shown(document, ".js-case-header-case_num").map(text)
        .filter(s => /^[АA]\d{1,3}-\d{1,10}\/\d{4}$/i.test(s));
    const sameHost = link => link.origin === "https://kad.arbitr.ru";
    const print = shown(document, "a[href]").filter(a => sameHost(a) && /^\/PrintCard\//i.test(a.pathname));
    if (!caseNos.length) return {...loading, absent: true};
    if (!print.length) return loading;
    if (new Set(caseNos).size !== 1 || print.length !== 1) return fail;
    const card = print[0].pathname.match(/^\/PrintCard\/([a-f0-9-]{36})\/?$/i)?.[1]?.toLowerCase();
    const groups = headers.map(h => ({
        id: h.dataset.id?.toLowerCase(), code: h.dataset.court,
        court: text(h.querySelector(".instantion-name")), stage: text(h.querySelector(".l-col strong")),
        label: text(h.querySelector(".b-case-instance-number")),
        date: h.innerText.match(/\b\d\d\.\d\d\.\d{4}\b/)?.[0] || ""
    }));
    const parties = [];
    const table = document.querySelector("#gr_case_partps table.b-case-info");
    if (!card) return fail;
    if (!table) return loading;
    for (const cell of all(table, "tbody td")) {
        const role = text(table.tHead?.rows[0]?.cells[cell.cellIndex]);
        for (const item of all(cell, "li .js-rollover")) {
            const link = item.querySelector(":scope > a");
            const id = link && sameHost(link) ?
                link.pathname.match(/^\/SideCard\/([a-f0-9-]{36})\/?$/i)?.[1]?.toLowerCase() : null;
            const name = text(link) || Array.from(item.childNodes)
                .filter(n => n.nodeType === Node.TEXT_NODE).map(text).join(" ").trim();
            if (!role || !name) return fail;
            parties.push({id, role, name});
        }
    }
    if (!parties.length) return loading;
    const profile = {card, number: caseNos[0], groups, parties};
    if (expected && JSON.stringify(profile) !== expected) return fail;
    const snapshot = {status: "ok", profile};
    if (!section) return snapshot;
    const index = groups.findIndex(g => g.id === section);
    if (index < 0) return fail;
    const header = headers[index];
    const expanded = header.classList.contains("b-chrono-item-header-expanded");
    const click = control => {
        if (!control || !visible(control) ||
            control.closest("form, [disabled], [aria-disabled=true], [download], [target], input, select, textarea")) return fail;
        const href = control.closest("a")?.getAttribute("href");
        if (href && !/^#|^javascript:(;|void\(0\);?)$/i.test(href)) return fail;
        control.click();
        return snapshot;
    };
    if (action === "expand") {
        const toggles = shown(header, ".js-collapse");
        return expanded ? snapshot : toggles.length === 1 ? click(toggles[0]) : fail;
    }
    const box = header.nextElementSibling;
    if (!expanded || !box?.matches(".js-chrono-items-container")) return loading;
    if (box.querySelector(".js-chrono-item-header")) return fail;
    const pager = all(box, ".js-chrono-pagination-pager-item");
    const pages = pager.map(node => Number(node.dataset.page_num));
    const active = pager.filter(node => [...node.classList].some(c => c.endsWith("--active")));
    if (pager.length && (active.length !== 1 || new Set(pages).size !== pages.length ||
        pages.some(n => !Number.isSafeInteger(n) || n < 1 || n > 100))) return fail;
    if ((pager.length ? Number(active[0].dataset.page_num) : 1) !== target) return loading;
    if (action === "next") return click(pager[pages.indexOf(target + 1)]);
    const items = all(box, ".js-chrono-item");
    if (!items.length || shown(box, '[aria-busy="true"], .loading, .js-loading').length) return loading;
    const rows = [];
    for (const item of items) {
        const titles = shown(item, ".js-case-result-text");
        const kind = item.querySelector(".case-type");
        if (!visible(item) || !kind || !visible(kind) || titles.length !== 1 ||
            item.dataset.instance_id?.toLowerCase() !== section) return fail;
        const title = text(titles[0]).replace(/^\[Подписано\]\s*/i, "");
        const details = shown(item, ".additional-info").map(text).filter(Boolean);
        const publication = all(item, ".js-case-publish_info").map(text).filter(Boolean);
        const pdfs = all(item, "a[href]").filter(a => /\/PdfDocument\//i.test(a.pathname))
            .map(a => a.href);
        rows.push({id: item.dataset.id || "", date: item.dataset.date, kind: text(kind),
            title, details, publication, pdfs});
    }
    const observed = document[Symbol.for("legalflow.pages")]?.(section);
    if (observed === null) return fail;
    return {...snapshot, rows, pages, observed};
};

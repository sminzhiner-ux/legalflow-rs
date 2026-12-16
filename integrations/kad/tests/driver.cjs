// Только GitHub Actions. Все запросы этого браузера замкнуты на вымышленный сайт.
const { chromium } = require("playwright-core");
const id = "00000000-0000-4000-8000-000000000015";
const section = "00000000-0000-4000-8000-000000000016";
const prior = "00000000-0000-4000-8000-000000000017";
const buyer = "00000000-0000-4000-8000-000000000018";
const seller = "00000000-0000-4000-8000-000000000019";

function page(mode) {
    if (mode === "picture_timeout") return '<meta charset="utf-8"><p>Введите текст с картинки</p>';
    const header = (key, date) => `<div class="js-chrono-item-header" data-id="${key}" data-court="demo">
        <div class="js-collapse" onclick="expand(this.parentElement)"><div class="l-col">
        <strong>Первая инстанция</strong> ${date}</div>
        <span class="instantion-name">Учебный суд Москвы</span></div></div>`;
    return `<!doctype html><meta charset="utf-8">
    <a href="/PrintCard/${mode === "mismatch" ? prior : id}">Печать</a>
    <span class="js-case-header-case_num">А00-001/2030</span>
    <div id="gr_case_partps"><table class="b-case-info"><thead><tr><td>Истцы</td><td>Ответчики</td></tr></thead>
    <tbody><tr><td><ul><li><span class="js-rollover"><a href="/SideCard/${seller}">ООО «Ромашка»</a></span></li></ul></td>
    <td><ul><li><span class="js-rollover"><a href="/SideCard/${buyer}">ООО «Учебный покупатель»</a></span></li></ul></td></tr></tbody></table></div>
    <div class="b-case-chrono-content">${header(section,"10.01.2030")}${header(prior,"01.01.2030")}</div>
    <script>
    async function show(container, key, n) {
        const result = await fetch('/history/' + key + '/' + n);
        container.innerHTML = await result.text();
    }
    function expand(h) {
        h.classList.add('b-chrono-item-header-expanded');
        const box = document.createElement('div');
        box.className = 'js-chrono-items-container';
        h.after(box);
        show(box, h.dataset.id, 1);
    }
    </script>`;
}

function history(mode, key, n) {
    if (n === 2 && mode === "challenge") return '<form id="captcha">Подтвердите, что вы не робот</form>';
    if (n === 2 && mode === "busy") return '<form id="captcha"><img src="/ok" onerror="fetch(\'/wait\')">Подтвердите, что вы не робот</form>';
    const instance = n === 2 && mode === "wrong" ? prior : key;
    const row = (key, date, kind, title, detail = "") => `
        <div class="b-chrono-item js-chrono-item" data-id="${key}" data-instance_id="${instance}" data-date="${date}">
        <p class="case-type">${kind}</p><h2><span class="js-case-result-text">${title}</span></h2>
        <p class="additional-info">${detail}</p></div>`;
    if (key === prior) return row("", "01.01.2030", "Документ", "Пояснения стороны");
    const pager = [1, 2].map(i => `<span class="js-chrono-pagination-pager-item ${i === n ? "item--active" : ""}"
        data-page_num="${i}" onclick="show(this.parentElement, '${key}', ${i})">${i}</span>`).join("");
    if (n === 1) return row("", "11.01.2030", "Ходатайство", "Об отложении судебного заседания") + pager;
    const initial = row("00000000-0000-4000-8000-000000000040", "10.01.2030", "Определение",
        "О назначении судебного заседания", "Дата и время судебного заседания 28.01.2030, 11:00 МСК, Зал судебных заседаний № 7");
    const move = row("00000000-0000-4000-8000-000000000041", "14.01.2030", "Определение",
        "Об отложении судебного заседания", "Дата и время судебного заседания 30.01.2030, 11:00 МСК, Зал судебных заседаний № 7");
    const independent = move.replace("Об отложении", "О назначении");
    if (mode === "two_times") return initial.replace("</div>",
        '<p class="additional-info">Время судебного заседания 12:30 МСК</p></div>') + pager;
    if (mode === "two_dates") return initial.replace('<p class="additional-info">',
        '<p class="additional-info">Судебное заседание 30.01.2030 в 12:30, зал 7</p><p class="additional-info">') + pager;
    if (mode === "title_time") return initial.replace("О назначении судебного заседания",
        "О назначении судебного заседания на 28.01.2030 в 12:30 МСК") + pager;
    if (mode === "picture") return "<p>Введите текст с картинки</p>" + initial + pager;
    if (mode === "hidden_picture") return '<p hidden>Введите текст с картинки</p>' +
        '<div style="opacity:0"><span>Введите текст с картинки</span></div>' + initial + pager;
    if (mode.startsWith("revoked")) {
        const hearing = mode.endsWith("_hearing");
        const date = "Дата и время судебного заседания 30.01.2030, 11:00 МСК";
        const alternative = "Судебное заседание 30.01.2030 в 11:00, зал 7";
        const cancelled = "Судебное заседание отменено";
        let title = hearing && mode !== "revoked_conflict_hearing" ?
            "Судебное заседание" : "Об отмене судебного заседания";
        if (mode === "revoked_title_hearing") title = cancelled + ". " + alternative;
        const details = {
            revoked_conflict: date,
            revoked_conflict_hearing: alternative,
            revoked_title_hearing: "",
            revoked_combined_hearing: cancelled + ". " + alternative,
            revoked_split_hearing: cancelled + '.</p><p class="additional-info">' + date
        }[mode] ?? cancelled;
        return row("00000000-0000-4000-8000-000000000041", "14.01.2030",
            hearing ? "Судебное заседание" : "Определение", title, details) + initial + pager;
    }
    if (mode.startsWith("cancel_")) {
        const order = mode.startsWith("cancel_first") ? "039" : "041";
        const next = mode.endsWith("_new") ? independent.replace("000041", "000042") : "";
        return next + row("00000000-0000-4000-8000-000000000" + order, "10.01.2030",
            "Определение", "Об отмене судебного заседания") + initial + pager;
    }
    if (mode === "overlap") return independent + initial + pager;
    if (mode === "later") return independent + pager;
    if (mode === "mixed") return independent + initial.replace(" МСК", "") + pager;
    if (mode === "unknown_time") return independent + initial.replace("11:00 МСК", "время уточняется") + pager;
    if (mode === "negative") return initial.replace("О назначении судебного заседания", "Судебное заседание не состоится") + pager;
    if (mode === "negative_note") return initial.replace("</div>",
        '<p class="additional-info">Судебное заседание не состоится</p></div>') + pager;
    if (mode === "past" || mode === "separate") {
        return (mode === "separate" ? independent : "") + initial.replace("28.01", "11.01") + pager;
    }
    if (mode === "nozone" || mode === "configured") return initial.replace(" МСК", "").replace("</div>",
        '<p hidden class="js-case-publish_info">Дата публикации: 11.01.2030 г. 12:30:00 МСК</p></div>') + pager;
    if (mode.startsWith("pdf")) {
        const address = "/PdfDocument/" + id + "/00000000-0000-4000-8000-000000000040/order.pdf";
        return initial.replace("</div>", '<a href="' + address + '">PDF</a></div>') + pager;
    }
    return (mode === "moved" ? move : "") + initial + pager;
}

module.exports = mode => ({
    request: {
        async newContext() {
            return {
                dispose: async () => {},
                async get(url, options) {
                    const target = "https://kad.arbitr.ru/PdfDocument/" + id +
                        "/00000000-0000-4000-8000-000000000040/order.pdf";
                    if (url !== target || options.maxRedirects !== 0) throw Error();
                    return {status: () => 429};
                }
            };
        }
    },
    chromium: {
        async launch(options) {
            const browser = await chromium.launch({...options, args: ["--host-resolver-rules=MAP * ~NOTFOUND"]});
            const newContext = browser.newContext.bind(browser);
            browser.newContext = async options => {
                const context = await newContext(options);
                if (mode === "picture_timeout") {
                    // Подсказка уже видна, когда браузер сообщает о сбое навигации.
                    const newPage = context.newPage.bind(context);
                    context.newPage = async () => {
                        const tab = await newPage();
                        const goto = tab.goto.bind(tab);
                        tab.goto = async (...args) => { await goto(...args); throw Error(); };
                        return tab;
                    };
                }
                // Оставляем настоящую проверку каждого запроса. Подменяем только обмен с сервером.
                const register = context.route.bind(context);
                context.route = (glob, handle) => register(glob, route => handle({
                    request: () => route.request(),
                    abort: () => route.abort(),
                    fulfill: ({response}) => route.fulfill(response.payload),
                    fetch: async options => {
                        const url = new URL(route.request().url());
                        if (url.origin !== "https://kad.arbitr.ru" || options.maxRedirects !== 0) throw Error();
                        const [, path, key, n] = url.pathname.split("/");
                        if (path === "wait") return new Promise(() => {});
                        if (path === "ok") return {status: () => 200, dispose: async () => {}, payload: {body: "x"}};
                        if (path === "history") {
                            const status = n === "2" && mode === "limit" ? 429 : 200;
                            return {status: () => status, dispose: async () => {},
                                payload: {status, body: history(mode, key, Number(n))}};
                        }
                        if (url.href !== "https://kad.arbitr.ru/Card/" + id &&
                            url.href !== "https://kad.arbitr.ru/Card?number=A00-001/2030") throw Error();
                        return {status: () => 200, dispose: async () => {},
                            payload: {contentType: "text/html", body: page(mode)}};
                    }
                }));
                return context;
            };
            return browser;
        }
    }
});

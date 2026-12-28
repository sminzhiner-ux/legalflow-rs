// Только GitHub Actions. Все запросы этого браузера замкнуты на вымышленный сайт.
const { chromium } = require("playwright-core");
const id = "00000000-0000-4000-8000-000000000015";
const section = "00000000-0000-4000-8000-000000000016";
const prior = "00000000-0000-4000-8000-000000000017";
const buyer = "00000000-0000-4000-8000-000000000018";
const seller = "00000000-0000-4000-8000-000000000019";

function page(mode) {
    if (mode === "blank") return '<!doctype html><body><script>throw Error("sample")</script>';
    if (mode === "empty") return '<!doctype html><body><form><input type="hidden"></form>';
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

const fs = require("node:fs");
const join = require("node:path").join;

module.exports = (mode, root) => {
    const rounds = mode.startsWith("rounds");
    const count = name => {
        if (rounds) fs.appendFileSync(join(root, "counts"), name + "\n");
    };
    const step = () => fs.existsSync(join(root, "step")) ? fs.readFileSync(join(root, "step"), "utf8") : "first";
    const assets = '<script src="/pravocaptcha.js"></script><link rel="stylesheet" href="/style.css">' +
        '<template><form id="captcha">Подтвердите, что вы не робот</form></template>';
    async function pdf(route) {
        const request = route.request();
        const headers = await request.allHeaders();
        if (request.method() !== "GET" || !request.url().startsWith("https://kad.arbitr.ru/PdfDocument/"))
            throw Error();
        if (rounds || mode === "pdf") {
            count("pdf");
            if (rounds && !headers.cookie?.includes("sample=active")) return route.fulfill({status: 401});
            if (step() === "pdf-ok" || (rounds && step() !== "pdf-fail")) {
                return route.fulfill({contentType: "application/pdf", body: fs.readFileSync(join(root, "original.pdf"))});
            }
        }
        if (step() === "pdf-fail") {
            return route.fulfill({status: 200, body: '<script>document.cookie="unsafe=yes"</script>' +
                '<form action="/challenge">Проверка</form><img src="/foreign">'});
        }
        return route.fulfill({status: 429, body: "Доступ ограничен"});
    }
    async function install(context) {
        const open = context.newPage.bind(context);
        context.newPage = async () => {
            const tab = await open();
            const register = tab.route.bind(tab);
            tab.route = (url, handle, options) => register(url, route => handle({
                request: () => route.request(),
                abort: () => route.abort(),
                fulfill: data => route.fulfill(data),
                continue: () => pdf(route)
            }), options);
            return tab;
        };
        if (mode === "picture_timeout") {
            const newPage = context.newPage.bind(context);
            context.newPage = async () => {
                const tab = await newPage();
                const goto = tab.goto.bind(tab);
                tab.goto = async (...args) => { await goto(...args); throw Error(); };
                return tab;
            };
        }
        const register = context.route.bind(context);
        let current;
        context.route = (glob, handle) => register(glob, route => handle({
            request: () => route.request(),
            abort: () => route.abort(),
            fulfill: data => route.fulfill(data.response?.payload || data),
            fetch: async options => {
                const url = new URL(route.request().url());
                if (url.origin !== "https://kad.arbitr.ru" || options.maxRedirects !== 0) throw Error();
                const [, path, key, n] = url.pathname.split("/");
                function reply(body, status = 200, headers = {}) {
                    return {status: () => status, dispose: async () => {}, headers: () => headers,
                        body: async () => Buffer.from(body), payload: {status, body, headers}};
                }
                if (path === "foreign") fs.writeFileSync(join(root, "unsafe"), "request");
                if (path === "confirm") {
                    fs.appendFileSync(join(root, "confirmed"), route.request().method() + "\n");
                    if (step() === "redirect")
                        return reply("", 302, {"retry-after": "600", location: "/foreign"});
                    if (step() === "rate") {
                        await new Promise(resolve => setTimeout(resolve, 1000));
                        return reply("", 429, {"retry-after": "600"});
                    }
                    return reply("<p>OK</p>", 200, {"content-type": "text/html"});
                }
                if (path === "wait") {
                    await new Promise(resolve => setTimeout(resolve, 2500));
                    throw Error("timeout");
                }
                if (path === "ok") return reply("x");
                if (path === "image") return reply("", 403);
                if (path === "cold.js" && mode === "manual" && step() === "coldAssets") {
                    await new Promise(resolve => setTimeout(resolve, 11000));
                    return reply("/* asset */", 200, {"content-type": "application/javascript"});
                }
                if (path === "style.css" || path === "pravocaptcha.js") {
                    count("asset");
                    const ttl = step() === "short" ? 1 : 86400;
                    return reply("/* asset */", 200, {"cache-control": "public, max-age=" + ttl,
                        "content-type": path.endsWith(".css") ? "text/css" : "application/javascript"});
                }
                if (path === "history") {
                    count("history");
                    if (mode === "manual" && n === "2" && step().startsWith("slow")) {
                        await new Promise(resolve => setTimeout(resolve, 14000));
                        if (step() === "slowComplete") return reply(history(mode, key, 2));
                        if (step() === "slow200") return reply(history("challenge", key, 2));
                        if (step() === "slow503")
                            return reply(history("challenge", key, 2), 503, {"retry-after": "600"});
                        return reply("", 429, {"retry-after": "600"});
                    }
                    if (mode === "manual" && n === "2" && step() === "second")
                        return reply(history("challenge", key, 2));
                    if (n === "2" && mode === "temporary_prompt")
                        return reply("<form id='captcha'>Подтвердите, что вы не робот</form>", 503, {"retry-after": "600"});
                    if (n === "2" && mode === "temporary") return reply("", 503, {"retry-after": "600"});
                    if (n === "2" && mode === "rate") return reply("", 429, {
                        "date": "Tue, 15 Jan 2030 09:00:00 GMT", "retry-after": "Tue, 15 Jan 2030 09:10:00 GMT"
                    });
                    const status = n === "2" && mode === "limit" ? 429 : 200;
                    const variant = mode === "manual" && step() === "moved" ? "moved" :
                        rounds && current.endsWith("103") ? "pdf" : mode;
                    let body = history(variant, key, Number(n));
                    if (variant === "pdf" && rounds) {
                        body = body.replace(id, current);
                        if (step() === "moved" && n === "2") {
                            const moved = history("moved", key, 2);
                            body = moved.slice(0, moved.indexOf(history("first", key, 2))) + body;
                        }
                    }
                    if (rounds && current.endsWith("103") && n === "2") {
                        if (step() === "overlay") body += '<div style="position:fixed;top:0">Введите текст с картинки</div>';
                        if (step() === "missing") return reply("", 500);
                    }
                    return reply(body, status);
                }
                if (path !== "Card" || (!rounds && key !== id && url.search !== "?number=A00-001/2030")) throw Error();
                current = rounds ? key : id;
                count("card");
                if (mode === "manual" && fs.existsSync(join(root, "requests")))
                    fs.appendFileSync(join(root, "requests"), "card\n");
                if (mode === "manual" && step() === "opening")
                    return reply("<!doctype html><body></body>", 200, {"content-type": "text/html"});
                if (mode === "manual" && step() === "limited") return reply("", 429, {"retry-after": "600"});
                if (mode === "manual" && step() === "denied") return reply("", 403);
                if (mode === "manual" && ["delayed", "moved"].includes(step())) {
                    await new Promise(resolve => setTimeout(resolve, 14000));
                    const body = step() === "moved" ? page("moved") :
                        `<!doctype html><body><script>setTimeout(() => {
                            document.body.textContent = "Введите текст с картинки";
                        }, 800)</script>`;
                    return reply(body, 200, {"content-type": "text/html; charset=utf-8"});
                }
                if (mode === "manual" && step() === "broken") return reply("", 500);
                if (mode === "manual" && step() === "coldAssets") {
                    await new Promise(resolve => setTimeout(resolve, 11000));
                    return reply(page(mode) + '<script src="/cold.js"></script>', 200,
                        {"content-type": "text/html; charset=utf-8"});
                }
                if (mode === "manual" && ["late", "lost", "short", "replace", "all", "class", "number"].includes(step())) {
                    const whole = step() === "all";
                    const body = page("first").replace("container.innerHTML = await result.text();", whole || step() === "replace" ? `
                        container.innerHTML = await result.text();
                        const old = ${whole ? "container.parentElement" : "container"};
                        const copy = old.cloneNode(true);
                        copy.querySelectorAll('[data-page_num]').forEach(button => button.remove());
                        ${whole ? "old.replaceChildren(...copy.childNodes);" : "old.replaceWith(copy);"}` : `
                        container.innerHTML = await result.text();
                        const pager = [...container.querySelectorAll('[data-page_num]')];
                        ${step() === "class" ? "pager.forEach(b => b.removeAttribute('class'));" : ""}
                        ${step() === "number" ? "pager.forEach(b => b.removeAttribute('data-page_num'));" : ""}
                        pager.forEach(item => item.remove());
                        ${step() === "late" ? "setTimeout(() => container.append(...pager), 450);" :
                            step() === "lost" ? "if (pager.length) throw Error('sample');" : ""}`);
                    const single = "<script>document.querySelectorAll('.js-chrono-item-header')[1].remove()</script>";
                    return reply(step() === "late" ? body + single : body, 200,
                        {"content-type": "text/html; charset=utf-8"});
                }
                if (mode === "manual" && !step().startsWith("slow") && !["done", "second"].includes(step())) {
                    return reply(`<!doctype html><meta charset="utf-8">
                        <form id="captcha" action="/confirm"><p>Подтвердите, что вы не робот</p>
                        <button>Продолжить</button></form>`, 200, {"content-type": "text/html"});
                }
                if (mode === "card_prompt") {
                    return reply(`<!doctype html><body>Подождите<script>
                        setTimeout(() => { document.body.textContent = "Введите текст с картинки"; }, 800);
                    </script></body>`, 503, {"content-type": "text/html; charset=utf-8", "retry-after": "600"});
                }
                if (rounds && current.endsWith("103") && step() === "denied") return reply("", 403);
                const cookies = (await route.request().allHeaders()).cookie || "";
                if (cookies.includes("unsafe=")) fs.writeFileSync(join(root, "unsafe"), "cookie");
                if (mode === "rounds_restart") {
                    if (!cookies.includes("sample=active")) return reply("", 401);
                    count("retained");
                }
                if (mode === "rounds_expired" && cookies.includes("sample=active")) return reply("", 403);
                const cookie = mode === "rounds_restart" ? 'sample=; Max-Age=0' : 'sample=active; Max-Age=3600';
                const extra = rounds ? assets + '<script>document.cookie="' + cookie + '; Path=/";</script>' +
                    '<div style="opacity:0"><span>Пройдите капчу</span></div>' :
                    mode === "image" ? '<img src="/image">' : "";
                let body = page(mode).replace(id, current);
                if (mode === "window") {
                    // Разделы уже есть, номер появляется позднее. Раньше чтение обрывалось сразу.
                    body = body.replace("А00-001/2030", "") +
                        `<script>setTimeout(() => document.querySelector('.js-case-header-case_num')
                            .textContent = 'А00-001/2030', 950)</script>`;
                }
                if (mode === "temporary_prompt") {
                    body = body.replace("container.innerHTML =", "await new Promise(r => setTimeout(r, 270)); container.innerHTML =");
                }
                return reply(body + extra, 200, {"content-type": "text/html; charset=utf-8"});
            }
        }));
        return context;
    }
    return {chromium: {
        async launchPersistentContext(dir, options) {
            if (mode === "window" && (options.headless !== false || !options.env.DISPLAY ||
                options.chromiumSandbox !== true)) throw Error("Требуется окно Chromium с защитой");
            count("browser");
            const context = await chromium.launchPersistentContext(dir, {
                ...options, args: ["--host-resolver-rules=MAP * ~NOTFOUND"]
            });
            return install(context);
        }
    }};
};

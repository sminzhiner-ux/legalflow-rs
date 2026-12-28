const copyPrompt = require("./prompt.cjs");
// Один изолированный профиль на базу. Вкладка с проверкой остаётся в этом процессе.
const { chromium } = require(process.env.LEGALFLOW_PLAYWRIGHT);
const { install, restriction, pace, origin } = require("./network.cjs");
const windowMode = require("./window.cjs");
const { createHash } = require("node:crypto");
const fs = require("node:fs");
const { setTimeout: delay } = require("node:timers/promises");
const inspect = require("./page.cjs");
const { events, linkAppointments } = require("./events.cjs");
const { unclearAppointment } = require("./cancellation.cjs");
const uuid = /^[a-f\d]{8}-(?:[a-f\d]{4}-){3}[a-f\d]{12}$/i;
const hash = fields => createHash("sha256").update(JSON.stringify(fields)).digest("hex");
const requireValid = ok => { if (!ok) throw Error("incomplete"); };
let active;
let retained;

async function connect() {
    const screen = windowMode.screen();
    const context = await chromium.launchPersistentContext("profile", {
        executablePath: process.env.LEGALFLOW_CHROMIUM, chromiumSandbox: true, headless: !screen,
        acceptDownloads: false, serviceWorkers: "block", locale: "ru-RU",
        env: Object.fromEntries(["PATH", "HOME", "TEMP", "TMP", "TMPDIR", "SystemRoot", "WINDIR", ...(screen || [])]
            .filter(key => process.env[key]).map(key => [key, process.env[key]]))
    });
    await install(context, () => active, windowMode.owner(context));
    return context;
}

function observe(check) {
    if (check?.status === "denied" && active.block?.reason === "rate") return;
    if (check?.status === "confirmation" || check?.status === "denied") {
        active.block = {...active.block, stage: active.block?.stage || active.stage,
            reason: check.status === "confirmation" ? "challenge" : "denied"};
    }
}

// Загрузка ответа и появление строк в DOM - разные этапы. У запроса
// есть до 18 с. При медленной сети оставляем время и на сверку строк,
// но ни новые запросы, ни смена страниц не продлевают этот запас повторно.
function readingWindow() {
    const start = Date.now();
    return {end: start + 13000, limit: start + 31000};
}

async function snapshot(page, expected, section, target, action, clock = readingWindow()) {
    do {
        requireValid(!active.block && page.url() === active.address);
        const generation = active.committed;
        const waiting = active.loading || active.network || active.documents !== generation;
        if (active.loading && !active.network) {
            clock.end = Math.min(clock.limit, Date.now() + 13000);
        }
        let result;
        try {
            result = await page.evaluate(inspect, waiting ? {} : {section, target, action, expected});
        } catch (error) {
            // Только первое чтение без кликов. Не повторяем запрос и не
            // игнорируем ошибки сценария самой страницы.
            if (expected || generation !== 1 || active.documents !== 2 || active.network || active.block ||
                !/execution context was destroyed/i.test(error.message)) throw error;
            await delay(220);
            continue;
        }
        observe(result);
        requireValid(!active.block && !active.network);
        if (!waiting && active.documents === generation) {
            active.absent = result.absent;
            if (result.status !== "pending") {
                requireValid(result.status === "ok" && page.url() === active.address &&
                    (!expected || JSON.stringify(result.profile) === expected));
                active.profileReady = true;
                return result;
            }
        }
        await delay(220);
    } while (Date.now() < (expected ? clock.end : active.replacementEnd ?? clock.end));
    throw Error();
}

function profiles(profile) {
    const {card, groups, parties, number} = profile;
    requireValid(uuid.test(card) && groups.length > 0 && groups.length <= 100);
    const query = new URL(active.address);
    if (query.search) {
        requireValid(number.replace(/^А/i, "A").toUpperCase() === query.searchParams.get("number"));
    } else {
        requireValid(query.pathname === "/Card/" + card);
    }
    const people = parties.map(p => ({
        name: p.name, role: p.role, id: uuid.test(p.id) ? p.id : hash([p.name, p.role])
    }));
    requireValid(new Set(people.map(p => p.id)).size === people.length);
    requireValid(new Set(groups.map(g => g.id)).size === groups.length);
    return groups.map(group => {
        requireValid(uuid.test(group.id) && group.code && /^[A-Za-z0-9_-]+$/.test(group.code) &&
            group.court && group.stage);
        const title = [group.label || number, group.date, group.id.slice(-8)].filter(Boolean).join(" · ");
        return {
            link: origin + "/Card/" + card, binding: card + ".kad-" + group.id + "." + group.code,
            number, court: group.court, stage: group.stage, title, parties: people, deadlines: []
        };
    });
}

// Между двумя чтениями сайт может убрать уже показанные кнопки. Учитываем
// их только как нижнюю границу, без переходов по исчезнувшим элементам.
function watchPages() {
    if (window !== window.top) return;
    const seen = new Map();
    let unassigned = false;
    const selector = ".js-chrono-pagination-pager-item";
    Object.defineProperty(document, Symbol.for("legalflow.pages"), {
        value: section => unassigned ? null : seen.get(section) || 1
    });
    new MutationObserver(changes => {
        for (const change of changes) {
            if (change.type === "attributes") {
                // К моменту обработки удалённый узел уже мог потерять класс
                // кнопки или номер. Его прежнее положение не угадываем.
                const wasButton = change.attributeName === "class" &&
                    change.oldValue?.split(/\s+/).includes(selector.slice(1));
                const lostNumber = change.attributeName === "data-page_num" &&
                    Number(change.oldValue) > 1 &&
                    !(Number(change.target.dataset.page_num) >= Number(change.oldValue));
                if ((wasButton && !change.target.matches(selector)) ||
                    (lostNumber && change.target.matches(selector))) {
                    unassigned = true;
                    return;
                }
                continue;
            }
            const sibling = change.previousSibling;
            let previous = sibling?.nodeType === Node.ELEMENT_NODE ? sibling : sibling?.previousElementSibling;
            for (const node of change.removedNodes) {
                if (node.nodeType !== Node.ELEMENT_NODE) continue;
                const buttons = node.matches(selector) ? [node] : node.querySelectorAll(selector);
                for (const button of buttons) {
                    const n = Number(button.dataset.page_num);
                    if (n === 1) continue;
                    const box = button.closest(".js-chrono-items-container") ||
                        change.target.closest?.(".js-chrono-items-container");
                    // Заголовок могли удалить вместе с разделом в той же операции.
                    const header = box === node ? previous : box?.previousElementSibling;
                    const id = header?.matches(".js-chrono-item-header") && header.dataset.id?.toLowerCase();
                    if (!/^[a-f0-9-]{36}$/.test(id) || (!seen.has(id) && seen.size >= 100) ||
                        !Number.isSafeInteger(n) || n < 2 || n > 100) {
                        unassigned = true;
                        return;
                    }
                    if (n > (seen.get(id) || 1)) seen.set(id, n);
                }
                previous = node;
            }
        }
    }).observe(document, {
        childList: true, subtree: true, attributeOldValue: true, attributeFilter: ["class", "data-page_num"]
    });
}

// При первом чтении в базе может ещё не быть событий. До перехода дальше
// запоминаем, сколько страниц уже показал каждый раздел, даже при перезапуске.
function coverage(profile) {
    const file = "pages-" + hash(profile.card);
    let known = {};
    try {
        known = JSON.parse(fs.readFileSync(file, "utf8"));
    } catch (e) { if (e.code !== "ENOENT") throw e; }
    const ids = new Set(profile.groups.map(group => hash(group.id)));
    requireValid(Object.keys(known).every(id => ids.has(id)));
    return (section, result) => {
        if (!result.pages) return false;
        const key = hash(section);
        const minimum = known[key] ?? 1;
        const last = Math.max(1, ...result.pages);
        const observed = Math.max(last, result.observed || 1);
        if (observed <= minimum) return last === minimum;
        known[key] = observed;
        const temp = file + "-" + require("node:crypto").randomUUID();
        fs.writeFileSync(temp, JSON.stringify(known), {flag: "wx", mode: 0o600});
        fs.renameSync(temp, file);
        return last === observed;
    };
}

async function stablePage(page, expected, section, n, checkPages) {
    const clock = readingWindow();
    let previous, repeats = 0;
    do {
        const current = await snapshot(page, expected, section, n, "read", clock);
        const digest = hash(current);
        const enough = checkPages(section, current);
        repeats = enough && previous === digest ? repeats + 1 : 0;
        // Сначала могут появиться строки и только затем кнопки. Если уже видели
        // вторую страницу, ждём её указатель в пределах того же срока.
        if (repeats >= (current.pages.length ? 1 : 3)) return current;
        previous = enough ? digest : undefined;
        await delay(300);
    } while (Date.now() < clock.end);
    throw Error("incomplete");
}

async function load(page) {
    const {profile} = await snapshot(page);
    const expected = JSON.stringify(profile);
    await delay(300);
    await snapshot(page, expected);
    const options = profiles(profile);
    const groups = profile.groups;
    if (!active.selected && groups.length > 1) return options;
    const selected = active.selected || groups[0].id;
    const index = groups.findIndex(group => group.id === selected);
    requireValid(index >= 0);
    const card = options[index];
    active.checkedCard = card;
    active.stage = "history";
    const checkPages = coverage(profile);
    const history = [];
    const ends = [];
    let implicitEnd = false;
    const zones = active.zones;
    for (const group of groups) {
        await delay(250);
        await snapshot(page, expected, group.id, 1, "expand");
        let last;
        const seen = new Set();
        for (let n = 1; ; n++) {
            const current = await stablePage(page, expected, group.id, n, checkPages);
            if (!current.pages.length) implicitEnd = true;
            last ??= Math.max(1, ...current.pages);
            requireValid((!current.pages.length && last === 1) ||
                (current.pages.length === last && Math.max(...current.pages) === last));
            const part = events(current.rows, group, selected, zones[group.code], hash);
            for (const row of part) {
                requireValid(!seen.has(row.id) && history.length < 10000);
                seen.add(row.id);
                history.push(row);
            }
            if (n === last) {
                ends.push({section: group.id, n, digest: hash(current)});
                break;
            }
            await snapshot(page, expected, group.id, n, "next");
        }
    }
    // Пока читали следующий раздел, в предыдущем могли появиться новые страницы.
    for (const {section, n, digest} of ends) {
        const result = await page.evaluate(inspect, {section, target: n, action: "read", expected});
        observe(result);
        requireValid(checkPages(section, result) && hash(result) === digest);
    }
    requireValid(page.url() === active.address && !active.loading && !active.block && !active.network);
    // После ошибки сценария отсутствие переключателя не доказывает, что страница единственная.
    requireValid(!implicitEnd || !active.scriptError);
    linkAppointments(history);
    const sections = groups.map(({id, stage, court}) => ({id, stage, court})).reverse();
    card.kad = {complete: true, events: history, sections};
    return [card];
}

async function card(page) {
    const state = active;
    state.documents = state.committed = 0;
    page.on("framenavigated", frame => {
        if (frame !== page.mainFrame() || frame.url() !== state.address || state.committed === state.documents)
            return;
        state.committed = state.documents;
        // Срок ожидания загрузки меняем на срок сверки только один раз.
        if (state.committed === 2) state.replacementEnd = Date.now() + 13000;
    });
    try {
        await page.addInitScript(watchPages);
        try {
            // На первом открытии скрипты ещё не в кеше. Не вычитаем из
            // времени их загрузки ожидание начального документа.
            await page.goto(active.address, {waitUntil: "commit", timeout: 20000});
            await page.waitForLoadState("domcontentloaded", {timeout: 20000});
        } catch (error) {
            active.network = true;
            throw error;
        }
        const cards = await load(page);
        return {status: "ok", cards};
    } catch (cause) {
        // Статус виден до того, как fetch отдаст приложению тело. Пока
        // запросы уже запрещены, даём странице показать задание и при
        // первой навигации, и поверх истории. У 503 ищем подтверждение
        // дольше, поскольку только этот ответ разрешает продолжить без владельца.
        active.finished = true;
        const waiting = active.loading > 0;
        await active.settled;
        const until = Date.now() + 2000;
        if (waiting || active.block) await delay(350);
        for (;;) {
            observe(await page.evaluate(inspect, {}).catch(() => null));
            const possiblePrompt = active.block?.reason === "temporary" || (waiting && !active.block);
            if (!possiblePrompt || Date.now() >= until) break;
            await delay(150);
        }
        const {block, checkedCard, network, scriptError, absent} = active;
        if (block) return {status: "blocked", block, cards: checkedCard ? [checkedCard] : []};
        if (checkedCard) {
            const error = cause === unclearAppointment ? unclearAppointment.message :
                network ? "сайт КАД недоступен" : scriptError ? "ошибка сценария истории КАД" :
                    "не удалось проверить всю историю КАД";
            checkedCard.kad = {complete: false, events: [], error};
            return {status: "ok", cards: [checkedCard]};
        }
        return {status: network ? "network" : scriptError ? "script" : absent ? "absent" : "incomplete"};
    }
}

// В пустой служебной вкладке получаем один поток через сам Chromium.
// Cookies и их срок действия определяет браузер. Переход по Location запрещён.
async function stream() {
    const response = await fetch(location.href, {
        redirect: "manual", cache: "no-store", signal: AbortSignal.timeout(18000)
    });
    const status = response.status;
    const headers = {"retry-after": response.headers.get("retry-after"), date: response.headers.get("date")};
    if (!response.body) return {status, headers};
    const reader = response.body.getReader();
    let size = 0;
    try {
        for (;;) {
            const {done, value} = await reader.read();
            if (done) break;
            size += value.length;
            if (size > 32 * 1024 * 1024) return {status, headers, large: true};
            let binary = "";
            for (let i = 0; i < value.length; i += 16384)
                binary += String.fromCharCode(...value.subarray(i, i + 16384));
            await window.receivePiece(btoa(binary));
        }
    } catch {
        return {status, headers, broken: true};
    } finally {
        await reader.cancel().catch(() => {});
    }
    return {status, headers};
}

async function pdf(page, address, dir) {
    const url = new URL(address);
    requireValid(url.origin === origin && !url.username && !url.password && !url.search &&
        !url.hash && /^\/PdfDocument\/[^/]+\/[^/]+\/[^/]+\.pdf$/i.test(url.pathname));
    await pace();
    const chunks = [];
    await page.exposeFunction("receivePiece", data => { chunks.push(Buffer.from(data, "base64")); });
    // Страница и её единственный fetch создаются программой. Ничего из ответа
    // не исполняется. Из шаблона берём только видимый текст и признаки формы.
    await page.route(url.href, route => route.fulfill({
        body: "<!doctype html><body></body>", contentType: "text/html",
        headers: {"content-security-policy": "default-src 'none'; connect-src 'self'; base-uri 'none'; form-action 'none'"}
    }), {times: 1});
    await page.goto(url.href, {waitUntil: "domcontentloaded"});
    await page.route(url.href, route => {
        const req = route.request();
        return req.method() === "GET" && req.resourceType() === "fetch" && req.url() === url.href
            ? route.continue() : route.abort();
    }, {times: 1});
    const {status, headers, large, broken} = await page.evaluate(stream);
    active.block = restriction(status, headers, "pdf");
    const data = Buffer.concat(chunks);
    if (data.length <= 1024 * 1024 && !data.subarray(0, 5).equals(Buffer.from("%PDF-"))) {
        await page.evaluate(copyPrompt, data.toString("utf8"));
        observe(await page.evaluate(inspect, {}));
    }
    if (active.block) return {status: "blocked", block: active.block};
    if (status !== 200 || broken) return {status: "unavailable"};
    if (large) return {status: "large"};
    require("node:fs").writeFileSync(dir + "/original", data, {flag: "wx", mode: 0o600});
    return {status: "ok"};
}

async function read(context, input, dir) {
    const owner = windowMode.owner(context);
    const block = await owner.resume();
    if (block) return {status: "blocked", block};
    const page = await context.newPage();
    await owner.keepOpen();
    const state = active = {...input, page, stage: input.pdf ? "pdf" : "card", loading: 0};
    let answer;
    page.on("pageerror", () => { state.scriptError = true; });
    page.on("popup", popup => { state.network = true; void popup.close().catch(() => {}); });
    page.on("dialog", dialog => {
        state.block ??= {stage: state.stage, reason: "unknown"};
        void dialog.dismiss().catch(() => {});
    });
    try {
        answer = input.pdf ? await pdf(page, input.pdf, dir) : await card(page);
    } catch {
        answer = {status: "network"};
    } finally {
        // Новые обращения уже запрещены, но начатый запрос ещё может вернуть срок.
        state.finished = true;
        await state.settled;
        if (state.block) {
            answer = {status: "blocked", block: state.block, cards: state.checkedCard ? [state.checkedCard] : []};
        }
        active = null;
        await owner.keepOpen();
        const challenge = state.block?.reason === "challenge";
        const complete = answer?.status === "ok" && !answer.cards?.some(c => c.kad?.complete === false);
        if (challenge || complete) {
            if (retained) await retained.page.close().catch(() => {});
            retained = challenge ? {page, block: state.block} : null;
        }
        if (!challenge) await page.close().catch(() => {});
        if (retained && (challenge || !state.block)) await owner.offer(retained);
    }
    return answer;
}

module.exports = {connect, read};

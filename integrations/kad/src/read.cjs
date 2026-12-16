// Отдельный процесс с временным профилем. В stdout только результат протокола.
const { chromium } = require(process.env.LEGALFLOW_PLAYWRIGHT);
if (typeof chromium?.launch !== "function") throw Error("driver");
const { readFileSync } = require("node:fs");
const { createHash } = require("node:crypto");
const { setTimeout: delay } = require("node:timers/promises");
const inspect = require("./page.cjs");
const { events, linkAppointments } = require("./events.cjs");
const { unclearAppointment } = require("./cancellation.cjs");
const input = JSON.parse(readFileSync(0, "utf8"));
const uuid = /^[a-f\d]{8}-(?:[a-f\d]{4}-){3}[a-f\d]{12}$/i;
const hash = fields => createHash("sha256").update(JSON.stringify(fields)).digest("hex");
const requireValid = ok => { if (!ok) throw Error("incomplete"); };
const origin = "https://kad.arbitr.ru";
let browser;
let blocked = false;
let network = false;
let loading = 0;
let checkedCard;

async function connect() {
    browser = await chromium.launch({
        executablePath: process.env.LEGALFLOW_CHROMIUM, chromiumSandbox: true, headless: true,
        env: Object.fromEntries(["PATH", "HOME", "TEMP", "TMP", "TMPDIR", "SystemRoot", "WINDIR"]
            .filter(key => process.env[key]).map(key => [key, process.env[key]]))
    });
    const context = await browser.newContext({
        acceptDownloads: false, serviceWorkers: "block", locale: "ru-RU"
    });
    await context.routeWebSocket("**/*", socket => socket.close());
    await context.route("**/*", async route => {
        const request = route.request();
        const url = new URL(request.url());
        const type = request.resourceType();
        const top = type === "document" && request.url() === input.address;
        const read = ["xhr", "fetch"].includes(type);
        const asset = ["stylesheet", "script", "image", "font"].includes(type);
        if (blocked || url.origin !== origin || url.username || url.password ||
            !(top || read || asset) || request.method() !== "GET" ||
            /\/(?:PdfDocument|PrintCard|Download)\//i.test(url.pathname)) {
            return route.abort().catch(() => {});
        }
        if (read) loading++;
        let response;
        try {
            // Запрещаем следование редиректам ещё до запроса по новому адресу.
            response = await route.fetch({maxRedirects: 0, timeout: 18000});
            const status = response.status();
            if ([401, 403, 429].includes(status)) blocked = true;
            if (status >= 300 && !asset) network = true;
            if (blocked || (status >= 300 && status < 400)) return await route.abort();
            await route.fulfill({response});
        } catch {
            if (!asset) network = true;
            await route.abort().catch(() => {});
        } finally {
            if (read) loading--;
            if (response) await response.dispose().catch(() => {});
        }
    });
    const page = await context.newPage();
    page.on("popup", popup => { network = true; void popup.close().catch(() => {}); });
    page.on("dialog", dialog => { blocked = true; void dialog.dismiss().catch(() => {}); });
    return page;
}

async function snapshot(page, expected, section, target, action) {
    const end = Date.now() + 13000;
    do {
        requireValid(!blocked && page.url() === input.address);
        if (loading || network) {
            const check = await page.evaluate(inspect, {});
            if (check.status === "confirmation") blocked = true;
            requireValid(!blocked && !network);
            await delay(220);
            continue;
        }
        const result = await page.evaluate(inspect, {section, target, action, expected});
        if (result.status === "confirmation") blocked = true;
        if (result.status !== "pending") {
            requireValid(result.status === "ok" && page.url() === input.address &&
                (!expected || JSON.stringify(result.profile) === expected));
            return result;
        }
        await delay(220);
    } while (Date.now() < end);
    throw Error();
}

function profiles(profile) {
    const {card, groups, parties, number} = profile;
    requireValid(uuid.test(card) && groups.length > 0 && groups.length <= 100);
    const query = new URL(input.address);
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

async function load(page) {
    const {profile} = await snapshot(page);
    const expected = JSON.stringify(profile);
    await delay(300);
    await snapshot(page, expected);
    const options = profiles(profile);
    const groups = profile.groups;
    if (!input.selected && groups.length > 1) return options;
    const selected = input.selected || groups[0].id;
    const index = groups.findIndex(group => group.id === selected);
    requireValid(index >= 0);
    const card = options[index];
    checkedCard = card;
    const history = [];
    const zones = JSON.parse(process.env.LEGALFLOW_KAD_ZONES || "{}");
    for (const group of groups) {
        await delay(250);
        await snapshot(page, expected, group.id, 1, "expand");
        let last = 1;
        const seen = new Set();
        for (let n = 1; n <= last; n++) {
            const current = await snapshot(page, expected, group.id, n, "read");
            await delay(300);
            const check = await snapshot(page, expected, group.id, n, "read");
            requireValid(hash(current) === hash(check));
            last = Math.max(last, ...current.pages);
            requireValid(n === last || current.pages.includes(n + 1));
            const part = events(current.rows, group, selected, zones[group.code], hash);
            for (const row of part) {
                requireValid(!seen.has(row.id) && history.length < 10000);
                seen.add(row.id);
                history.push(row);
            }
            if (n !== last) await snapshot(page, expected, group.id, n, "next");
        }
    }
    await snapshot(page, expected);
    requireValid(!blocked && !network);
    linkAppointments(history);
    const sections = groups.map(({id, stage, court}) => ({id, stage, court})).reverse();
    card.kad = {complete: true, events: history, sections};
    return [card];
}

async function main() {
    let response;
    let page;
    const timer = setTimeout(() => { if (browser) void browser.close().catch(() => {}); }, 100000);
    try {
        page = await connect();
        // Сохраняем доступ к уже видимой странице даже при сбое навигации.
        await page.goto(input.address, {waitUntil: "domcontentloaded", timeout: 20000}).catch(error => {
            network = true;
            throw error;
        });
        const cards = await load(page);
        response = {status: "ok", cards};
    } catch (cause) {
        if (!blocked && page) {
            const last = await page.evaluate(inspect, {}).catch(() => null);
            if (last?.status === "confirmation") blocked = true;
        }
        if (checkedCard && !blocked) {
            const error = cause === unclearAppointment ? unclearAppointment.message :
                network ? "сайт КАД недоступен" : "не удалось проверить всю историю КАД";
            checkedCard.kad = {complete: false, events: [], error};
            response = {status: "ok", cards: [checkedCard]};
        } else {
            response = blocked ? {status: "confirmation", cards: checkedCard ? [checkedCard] : []}
                : {status: network ? "network" : "incomplete"};
        }
    } finally {
        clearTimeout(timer);
        if (browser) await browser.close().catch(() => {});
    }
    process.stdout.write(JSON.stringify(response));
}

// Отдельный запрос из проверенной строки. Страница не управляет загрузкой.
async function pdf() {
    const url = new URL(input.pdf);
    requireValid(url.origin === origin && !url.username && !url.password &&
        !url.search && !url.hash && /^\/PdfDocument\/[^/]+\/[^/]+\/[^/]+\.pdf$/i.test(url.pathname));
    const response = await fetch(url.href, {
        method: "GET", redirect: "manual", credentials: "omit", signal: AbortSignal.timeout(18000)
    });
    if ([401, 403, 429].includes(response.status)) return "confirmation";
    if (response.status !== 200) return "unavailable";
    const chunks = [];
    let size = 0;
    for await (const piece of response.body) {
        size += piece.length;
        if (size > 32 * 1024 * 1024) return "large";
        chunks.push(piece);
    }
    require("node:fs").writeFileSync("original", Buffer.concat(chunks), {flag: "wx"});
    return "ok";
}

const operation = input.pdf ? pdf().then(status => process.stdout.write(status)) : main();
operation.catch(() => { process.exitCode = 1; });

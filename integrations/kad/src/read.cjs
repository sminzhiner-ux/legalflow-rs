// Один изолированный профиль на базу. Вкладка с проверкой остаётся в этом процессе.
const { chromium } = require(process.env.LEGALFLOW_PLAYWRIGHT);
const { install, restriction, pace, origin } = require("./network.cjs");
const { createHash } = require("node:crypto");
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
    const context = await chromium.launchPersistentContext("profile", {
        executablePath: process.env.LEGALFLOW_CHROMIUM, chromiumSandbox: true, headless: true,
        acceptDownloads: false, serviceWorkers: "block", locale: "ru-RU",
        env: Object.fromEntries(["PATH", "HOME", "TEMP", "TMP", "TMPDIR", "SystemRoot", "WINDIR"]
            .filter(key => process.env[key]).map(key => [key, process.env[key]]))
    });
    await install(context, () => active);
    return context;
}

function observe(check) {
    if (check?.status === "confirmation" || check?.status === "denied") {
        active.block = {...active.block, stage: active.block?.stage || active.stage,
            reason: check.status === "confirmation" ? "challenge" : "denied"};
    }
}

async function snapshot(page, expected, section, target, action) {
    const end = Date.now() + 13000;
    do {
        requireValid(!active.block && page.url() === active.address);
        if (active.loading || active.network) {
            const check = await page.evaluate(inspect, {});
            observe(check);
            requireValid(!active.block && !active.network);
            await delay(220);
            continue;
        }
        const result = await page.evaluate(inspect, {section, target, action, expected});
        observe(result);
        if (result.status !== "pending") {
            requireValid(result.status === "ok" && page.url() === active.address &&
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
    const history = [];
    const zones = active.zones;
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
    requireValid(!active.block && !active.network);
    linkAppointments(history);
    const sections = groups.map(({id, stage, court}) => ({id, stage, court})).reverse();
    card.kad = {complete: true, events: history, sections};
    return [card];
}

async function card(page) {
    try {
        await page.goto(active.address, {waitUntil: "domcontentloaded", timeout: 20000}).catch(error => {
            active.network = true;
            throw error;
        });
        const cards = await load(page);
        return {status: "ok", cards};
    } catch (cause) {
        observe(await page.evaluate(inspect, {}).catch(() => null));
        const {block, checkedCard, network} = active;
        if (block) return {status: "blocked", block, cards: checkedCard ? [checkedCard] : []};
        if (checkedCard) {
            const error = cause === unclearAppointment ? unclearAppointment.message :
                network ? "сайт КАД недоступен" : "не удалось проверить всю историю КАД";
            checkedCard.kad = {complete: false, events: [], error};
            return {status: "ok", cards: [checkedCard]};
        }
        return {status: network ? "network" : "incomplete"};
    }
}

async function pdf(context, page, address, dir) {
    const url = new URL(address);
    requireValid(url.origin === origin && !url.username && !url.password && !url.search &&
        !url.hash && /^\/PdfDocument\/[^/]+\/[^/]+\/[^/]+\.pdf$/i.test(url.pathname));
    await pace();
    const response = await context.request.get(address, {maxRedirects: 0, timeout: 18000});
    try {
        const status = response.status();
        const headers = response.headers();
        active.block = restriction(status, headers, "pdf");
        if (status >= 300 && status < 400) return {status: "unavailable"};
        const data = await response.body();
        if (data.length <= 1024 * 1024 && !data.subarray(0, 5).equals(Buffer.from("%PDF-"))) {
            // Единственная уже проверенная ссылка. Не делаем повторный запрос за формой.
            await page.route(address, route => route.fulfill({
                status, body: data, contentType: "text/html; charset=utf-8"
            }), {times: 1});
            await page.goto(address, {waitUntil: "domcontentloaded", timeout: 5000}).catch(() => {});
            observe(await page.evaluate(inspect, {}).catch(() => null));
        }
        if (active.block) return {status: "blocked", block: active.block};
        if (status !== 200) return {status: "unavailable"};
        if (data.length > 32 * 1024 * 1024) return {status: "large"};
        require("node:fs").writeFileSync(dir + "/original", data, {flag: "wx", mode: 0o600});
        return {status: "ok"};
    } finally {
        await response.dispose().catch(() => {});
    }
}

async function read(context, input, dir) {
    const page = await context.newPage();
    const state = active = {...input, page, stage: input.pdf ? "pdf" : "card", loading: 0};
    page.on("popup", popup => { state.network = true; void popup.close().catch(() => {}); });
    page.on("dialog", dialog => {
        state.block = {stage: state.stage, reason: "unknown"};
        void dialog.dismiss().catch(() => {});
    });
    try {
        const answer = input.pdf ? await pdf(context, page, input.pdf, dir) : await card(page);
        if (state.block?.reason === "challenge") {
            if (retained) await retained.close().catch(() => {});
            retained = page;
        } else if (answer.status === "ok" && retained) {
            await retained.close().catch(() => {});
            retained = null;
        }
        return answer;
    } catch {
        return state.block ? {status: "blocked", block: state.block} : {status: "network"};
    } finally {
        active = null;
        if (page !== retained) await page.close().catch(() => {});
    }
}

module.exports = {connect, read};

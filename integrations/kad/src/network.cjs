// Перехват обязателен для проверки каждого адреса и запрета перенаправлений.
// Повторно используем только явно общедоступные свежие файлы оформления.
const fs = require("node:fs");
const {createHash} = require("node:crypto");
const {setTimeout: wait} = require("node:timers/promises");
const origin = "https://kad.arbitr.ru";
const assets = new Set(["stylesheet", "script", "image", "font"]);
const folder = "assets";
const limit = 2 * 1024 * 1024;

function cached(file) {
    try {
        const stat = fs.lstatSync(file);
        if (!stat.isFile() || stat.size > 3 * limit) return;
        const item = JSON.parse(fs.readFileSync(file, "utf8"));
        if (item.from <= Date.now() && Date.now() < item.until)
            return {body: Buffer.from(item.data, "base64"), headers: item.headers};
        fs.unlinkSync(file);
    } catch {}
}

async function remember(file, response, from) {
    const h = response.headers();
    const policy = (h["cache-control"] || "").toLowerCase().split(",").map(s => s.trim());
    const lifetime = policy.filter(s => /^max-age=\d+$/.test(s));
    if (response.status() !== 200 || lifetime.length !== 1 || !policy.includes("public") ||
        policy.some(s => /^(no-store|no-cache|private)\b/.test(s)) || h.vary || h["set-cookie"] ||
        h.pragma || h["clear-site-data"] || h["content-disposition"] || !h["content-type"]) return;
    const age = Number(h.age || 0);
    const date = h.date ? Date.parse(h.date) : from;
    const seconds = Math.min(Number(lifetime[0].slice(8)), 86400);
    const until = Math.min(date, from - age * 1000) + seconds * 1000;
    if (!(until > Date.now()) || !(age >= 0)) return;
    const data = await response.body();
    if (data.length > limit) return;
    if (!fs.existsSync(folder)) fs.mkdirSync(folder, {mode: 0o700});
    if (!fs.lstatSync(folder).isDirectory()) return;
    const files = fs.readdirSync(folder);
    if (files.length >= 128) {
        const entries = files.filter(f => /^[a-f0-9]{64}$/.test(f))
            .map(f => folder + "/" + f).filter(f => fs.lstatSync(f).isFile());
        if (!entries.length) return;
        entries.sort((a, b) => fs.statSync(a).mtimeMs - fs.statSync(b).mtimeMs);
        fs.unlinkSync(entries[0]);
    }
    const headers = {"content-type": h["content-type"]};
    for (const key of ["x-content-type-options", "cross-origin-resource-policy", "content-security-policy"])
        if (h[key]) headers[key] = h[key];
    fs.writeFileSync(file, JSON.stringify({data: data.toString("base64"), headers, from, until}),
        {flag: "wx", mode: 0o600});
}

function restriction(status, headers, stage, manual = false) {
    let reason = {401: "denied", 403: "denied", 429: "rate"}[status];

    const value = headers["retry-after"]?.trim() || "";
    const retry = /^\d+$/.test(value) ? Number(value) :
        Math.ceil((Date.parse(value) - (Date.parse(headers.date) || Date.now())) / 1000);
    if (Number.isSafeInteger(retry) && retry > 0) {
        if (status === 503) reason = "temporary";
        if (manual) reason ??= "challenge";
    }
    if (!reason) return;
    return {stage, reason, code: status, retry: Number.isSafeInteger(retry) && retry > 0 ? retry : null};
}

let previous = 0;
async function pace() {
    await wait(Math.max(0, previous + 250 - Date.now()));
    previous = Date.now();
}

async function install(context, current, owner) {
    await context.routeWebSocket("**/*", socket => socket.close());
    let queue = Promise.resolve();
    await context.route("**/*", async route => {
        const state = current();
        const request = route.request();
        const url = new URL(request.url());
        const type = request.resourceType();
        const top = type === "document" && url.href === state?.address;
        const read = ["xhr", "fetch"].includes(type);
        const asset = assets.has(type);
        const abort = () => route.abort().catch(() => {});
        if (url.origin !== origin || url.username || url.password ||
            /\/(?:PdfDocument|PrintCard|Download)(?:\/|$)/i.test(url.pathname)) return abort();
        if (!state) {
            try {
                if (type === "document" && await owner.manual(request, async remember => {
                    await queue;
                    await pace();
                    const response = await route.fetch({maxRedirects: 0, timeout: 18000});
                    try {
                        const status = response.status();
                        remember(restriction(status, response.headers(), "card", true));
                        if (status >= 300 && status < 400) return false;
                        await route.fulfill({response});
                        return true;
                    } finally { await response.dispose(); }
                })) return;
            } catch {}
            return abort();
        }
        if (state.finished || state.block || !(top || read || asset) || request.method() !== "GET") return abort();
        try {
            if (request.frame().page() !== state.page) return abort();
            if (top && request.frame() === state.page.mainFrame()) {
                // До появления номера сайт может заменить начальный документ.
                // После сверки реквизитов нельзя смешивать две истории.
                if (state.profileReady || ++state.documents > 2) {
                    state.network = true;
                    return abort();
                }
                if (state.documents === 2) state.replacementEnd = Date.now() + 20000;
            }
        } catch { return abort(); }
        if (read || top) state.loading++;
        async function handle() {
            let response;
            try {
                if (current() !== state || state.finished || state.block) return await abort();
                const file = folder + "/" + createHash("sha256").update(type + url.href).digest("hex");
                if (asset) {
                    const hit = cached(file);
                    if (hit) return await route.fulfill(hit);
                }
                await pace();
                if (current() !== state || state.finished || state.block) return await abort();
                const start = Date.now();
                response = await route.fetch({maxRedirects: 0, timeout: 18000});
                const status = response.status();
                if (!asset) {
                    const block = restriction(status, response.headers(), top ? "card" : "history");
                    if (block && state.block && state.block.reason !== "temporary") {
                        if (block.retry > (state.block.retry || 0)) state.block.retry = block.retry;
                    } else if (block) state.block = block;
                    if (status >= 300) state.network = true;
                } else {
                    await remember(file, response, start).catch(() => {});
                }
                if (status >= 300 && status < 400) return await abort();
                await route.fulfill({response});
            } catch {
                if (!asset) state.network = true;
                await abort();
            } finally {
                if (read || top) state.loading--;
                if (response) await response.dispose().catch(() => {});
            }
        }
        queue = queue.then(handle, handle);
        state.settled = queue;
        return queue;
    });
}

module.exports = {install, restriction, pace, origin};

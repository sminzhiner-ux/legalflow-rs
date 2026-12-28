// Владелец работает на отдельном локальном экране. Не открываем порт управления.
const fs = require("node:fs");
const {randomUUID} = require("node:crypto");
const {setTimeout: delay} = require("node:timers/promises");
const sessions = new WeakMap();
const hold = "owner-wait";

function screen() {
    const {LEGALFLOW_KAD_WINDOW: enabled, DISPLAY, XAUTHORITY} = process.env;
    if (enabled === undefined || enabled === "0") return null;
    if (enabled !== "1" || !/^:\d{1,5}(?:\.\d{1,3})?$/.test(DISPLAY) ||
        !XAUTHORITY?.startsWith("/")) throw Error();
    const auth = fs.lstatSync(XAUTHORITY);
    if (!auth.isFile() || auth.uid !== process.getuid() || (auth.mode & 0o077)) throw Error();
    return ["DISPLAY", "XAUTHORITY"];
}

// При ручном переходе сайт тоже может назначить срок. Сохраняем только
// ограничение в каталоге профиля до следующей команды, даже при смене режима.
function waitForSite(block) {
    if (!block?.retry) return fs.unlinkSync(hold);
    const temp = hold + "-" + randomUUID();
    fs.writeFileSync(temp, JSON.stringify({block, at: Date.now()}), {flag: "wx", mode: 0o600});
    fs.renameSync(temp, hold);
}

function remaining() {
    try {
        const {block, at} = JSON.parse(fs.readFileSync(hold, "utf8"));
        if (Number.isSafeInteger(at) && Number.isSafeInteger(block?.retry) && block.retry > 0) {
            const retry = block.retry - Math.floor((Date.now() - at) / 1000);
            if (retry > 0) return {...block, retry};
            return fs.unlinkSync(hold);
        }
    } catch (error) {
        if (error.code === "ENOENT") return;
    }
    return {reason: "interrupted", stage: "card"};
}

function owner(context) {
    if (sessions.has(context)) return sessions.get(context);
    const enabled = !!screen();
    let offered, pending, anchor;
    async function keepOpen() {
        if (!enabled || (anchor && !anchor.isClosed())) return;
        anchor = await context.newPage();
        await anchor.setContent(`<!doctype html><html lang="ru"><title>LegalFlow · КАД</title>
            <h1>Проверка доступа к КАД</h1>
            <p>Оставьте эту вкладку открытой. Если КАД попросит подтверждение,
            выполните его сами во вкладке КАД. Проверьте адрес kad.arbitr.ru.</p>
            <p>После подтверждения дайте команду «Проверить доступ» в LegalFlow.
            До успешного чтения очередь останется на паузе.</p></html>`);
    }
    async function approve(ticket, method) {
        // Решение принимается на новой локальной странице без opener, не в HTML сайта.
        const tab = await context.newPage();
        try {
            await tab.setContent(`<!doctype html><html lang="ru"><title>LegalFlow · Подтверждение</title>
                <h1>Разрешить один переход на kad.arbitr.ru (${method})?</h1>
                <p>Если вы не отправляли форму проверки, отмените переход.</p>
                <button disabled>Разрешить</button> <button disabled>Отменить</button></html>`);
            const decision = await tab.evaluateHandle(() => {
                let answer;
                document.querySelectorAll("button").forEach((button, i) => {
                    button.onclick = e => { if (e.isTrusted) answer ??= i === 0; };
                    button.disabled = false;
                });
                return () => answer;
            });
            await tab.bringToFront();
            const end = Date.now() + 60000;
            while (offered === ticket && !ticket.page.isClosed() && Date.now() < end) {
                const answer = await decision.evaluate(get => get());
                if (answer !== undefined) return answer;
                await delay(150);
            }
        } finally {
            await tab.close().catch(() => {});
        }
    }
    const session = {
        keepOpen,
        async offer(state) {
            const {page, block} = state;
            if (!enabled || page.isClosed() || state.sent) return;
            state.after ??= Date.now() + (block.retry || 0) * 1000;
            if (block.stage !== "pdf") offered = state;
            await page.bringToFront().catch(() => {});
        },
        async drain() {
            offered = null;
            await pending;
        },
        async resume() {
            await session.drain();
            return remaining();
        },
        async manual(request, send) {
            const ticket = offered;
            if (!ticket || pending || Date.now() < ticket.after || request.method() !== "GET" ||
                !request.isNavigationRequest() || request.frame() !== ticket.page.mainFrame()) return false;
            pending = (async () => {
                if (!await approve(ticket, request.method()) || offered !== ticket || ticket.page.isClosed())
                    return false;
                fs.writeFileSync(hold, "{}", {flag: "wx", mode: 0o600});
                ticket.sent = true;
                offered = null;
                return await send(waitForSite);
            })().catch(() => false);
            try { return await pending; } finally { pending = null; }
        }
    };
    sessions.set(context, session);
    return session;
}

module.exports = {screen, owner};

// Только вымышленная форма. Драйвер подменяет ответы, Chromium не разрешает имена.
const fs = require("node:fs");
const path = require("node:path");
const assert = require("node:assert/strict");
const dir = fs.mkdtempSync(path.join(require("node:os").tmpdir(), "kad-"));
const original = process.cwd();
process.chdir(dir);
process.env.HOME = dir;
process.env.LEGALFLOW_KAD_WINDOW = "1";
process.env.LEGALFLOW_PLAYWRIGHT = __filename;
module.exports = require("./driver.cjs")("manual", dir);
const reader = require("../src/read.cjs");
const {owner} = require("../src/window.cjs");
const {setTimeout: wait} = require("node:timers/promises");
const input = {
    address: "https://kad.arbitr.ru/Card/00000000-0000-4000-8000-000000000015",
    selected: "00000000-0000-4000-8000-000000000016", zones: {}
};

async function check() {
    const display = process.env.DISPLAY;
    process.env.DISPLAY = "elsewhere:0";
    await assert.rejects(reader.connect());
    process.env.DISPLAY = display;
    let context = await reader.connect();
    const read = () => reader.read(context, input, dir);
    const step = name => fs.writeFileSync(path.join(dir, "step"), name);
    async function challenge() {
        assert.equal((await read()).block.reason, "challenge");
        const tab = context.pages().find(page => page.url() === input.address);
        assert.ok(tab);
        return tab;
    }
    async function confirm(tab, drain = false) {
        const opening = context.waitForEvent("page", {timeout: 5000});
        const click = tab.locator("button").click({timeout: 10000});
        const local = await opening;
        await local.getByText("Разрешить", {exact: true}).waitFor({timeout: 5000});
        assert.equal(local.url(), "about:blank");
        assert.equal(fs.existsSync("confirmed"), false);
        await local.getByText("Разрешить", {exact: true}).click({timeout: 5000});
        if (drain) {
            for (let i = 0; i < 100 && !fs.existsSync("confirmed"); i++) await wait(25);
            assert.equal(fs.readFileSync("owner-wait", "utf8"), "{}");
            await owner(context).drain();
            assert.equal(JSON.parse(fs.readFileSync("owner-wait")).block.retry, 600);
        }
        await click;
        assert.equal(fs.readFileSync("confirmed", "utf8"), "GET\n");
        fs.unlinkSync("confirmed");
    }
    try {
        const other = await context.newPage();
        await other.setContent("<p>Другая вкладка</p>");
        async function cold(name) {
            // Проверяем каждый вариант без знания о страницах из других примеров.
            process.chdir(fs.mkdtempSync(path.join(dir, "cold-")));
            try { return (await replaceDuringRead(name)).cards[0].kad; }
            finally { process.chdir(dir); }
        }
        assert.equal((await cold("short")).complete, false);
        assert.equal((await cold("replace")).complete, false);
        assert.equal((await cold("all")).complete, false);
        assert.equal((await cold("class")).complete, false);
        assert.equal((await cold("number")).complete, false);
        const moved = await cold("moved");
        assert.ok(moved.complete && moved.sections.length === 2 && moved.events.length === 4);
        assert.ok(moved.events.some(event => event.hearing?.decision.local === "2030-01-30T11:00:00"));
        step("late");
        const late = (await read()).cards[0].kad;
        assert.ok(late.complete && late.events.length === 2);
        assert.deepEqual((await read()).cards[0].kad, late);
        step("short");
        assert.equal((await read()).cards[0].kad.complete, false);
        step("first");
        await (await challenge()).close();
        const tab = await challenge();
        step("broken");
        assert.equal((await read()).status, "network");
        assert.ok(!tab.isClosed());
        assert.ok(!other.isClosed());
        await tab.evaluate(() => Promise.all(["/foreign", "/confirm", "/PdfDocument/a"].map(url =>
            fetch(url).catch(() => {}))));
        assert.ok(!fs.existsSync("unsafe") && !fs.existsSync("confirmed"));
        await confirm(tab);
        assert.ok(!tab.isClosed());
        step("done");
        const result = await read();
        assert.equal(result.cards[0].kad.events.length, 3);
        assert.equal(result.cards[0].kad.sections.length, 2);
        assert.ok(tab.isClosed() && !other.isClosed());
        // У сети ещё есть время получить вторую страницу без повторного открытия.
        step("slowComplete");
        const requests = path.join(dir, "requests");
        fs.writeFileSync(requests, "");
        assert.deepEqual(await read(), result, "Пропущена страница, полученная за 14 секунд");
        assert.equal(fs.readFileSync(requests, "utf8"), "card\n");
        step("coldAssets");
        assert.deepEqual(await read(), result, "Документ и первый сценарий загружаются по 11 секунд");
        assert.equal(fs.readFileSync(requests, "utf8"), "card\ncard\n");
        fs.unlinkSync(requests);
        step("done");
        assert.deepEqual(await read(), result);
        // Сайт меняет документ ровно во время чтения. Chromium сам прерывает
        // старый вызов. Второй документ приходит с того же адреса.
        async function replaceDuringRead(...steps) {
            step("opening");
            const requests = path.join(dir, "requests");
            fs.writeFileSync(requests, "");
            context.once("page", page => {
                const evaluate = page.evaluate.bind(page);
                page.evaluate = async (...args) => {
                    if (!steps.length) return evaluate(...args);
                    step(steps.shift());
                    return evaluate(() => new Promise(resolve => {
                        setTimeout(() => resolve({status: "incomplete"}), 22000);
                        location.reload();
                    }));
                };
            });
            const answer = await read();
            assert.equal(steps.length, 0);
            assert.equal(fs.readFileSync(requests, "utf8"), "card\ncard\n");
            fs.unlinkSync(requests);
            return answer;
        }
        assert.deepEqual(await replaceDuringRead("done"), result);
        assert.equal((await replaceDuringRead("delayed")).block.reason, "challenge");
        assert.ok(context.pages().some(page => page.url() === input.address));
        const limited = await replaceDuringRead("limited");
        assert.equal(limited.block.reason, "rate");
        assert.equal(limited.block.retry, 600);
        assert.equal((await replaceDuringRead("denied")).block.reason, "denied");
        assert.equal((await replaceDuringRead("first")).block.reason, "challenge");
        assert.equal((await replaceDuringRead("broken")).status, "network");
        assert.equal((await replaceDuringRead("opening", "done")).status, "network");
        step("done");
        assert.deepEqual(await read(), result);
        step("lost");
        const lost = (await read()).cards[0].kad;
        assert.equal(lost.complete, false);
        assert.match(lost.error, /сценария/);
        step("second");
        await challenge();
        step("done");
        await read(); // ответ потерян до приёма приложением
        await context.close();
        context = await reader.connect();
        step("short");
        assert.equal((await read()).cards[0].kad.complete, false);
        step("done");
        assert.deepEqual(await read(), result);
        step("first");
        const originalTab = await challenge();
        step("slow");
        const delayed = await read();
        assert.equal(delayed.block.reason, "rate");
        assert.equal(delayed.block.retry, 600);
        assert.equal(delayed.cards[0].number, "А00-001/2030");
        assert.ok(!originalTab.isClosed());
        async function latePrompt(status) {
            step("slow" + status);
            const answer = await read();
            assert.equal(answer.block.reason, "challenge");
            assert.equal(answer.cards[0].number, "А00-001/2030");
            if (status === 503) assert.equal(answer.block.retry, 600);
            assert.ok(context.pages().some(page => page.url() === input.address));
        }
        await latePrompt(200);
        await latePrompt(503);
        step("rate");
        await confirm(await challenge(), true);
        await context.close();
        process.env.LEGALFLOW_KAD_WINDOW = "0";
        context = await reader.connect();
        step("done");
        const paused = await read();
        assert.equal(paused.block.reason, "rate");
        assert.ok(paused.block.retry > 0);
        fs.unlinkSync("owner-wait");
        await latePrompt(503);
        await latePrompt(200);
        step("slow");
        assert.equal((await read()).block.retry, 600);
        await context.close();
        process.env.LEGALFLOW_KAD_WINDOW = "1";
        context = await reader.connect();
        step("redirect");
        await confirm(await challenge());
        assert.ok((await read()).block.retry > 0);
        assert.ok(!fs.existsSync("unsafe"));
        fs.unlinkSync("owner-wait");
        step("rate");
        const rename = fs.renameSync;
        fs.renameSync = (from, to) => {
            if (to === "owner-wait") throw Error("Нет места");
            return rename(from, to);
        };
        try { await confirm(await challenge()); } finally { fs.renameSync = rename; }
        assert.equal((await read()).block.reason, "interrupted");
        await context.close();
        context = await reader.connect();
        assert.equal((await read()).block.reason, "interrupted");
    } finally {
        await context.close();
    }
}

check().finally(() => {
    process.chdir(original);
    fs.rmSync(dir, {recursive: true, force: true});
});

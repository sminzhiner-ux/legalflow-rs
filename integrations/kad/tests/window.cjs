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
    const step = name => fs.writeFileSync("step", name);
    async function challenge() {
        assert.equal((await read()).block.reason, "challenge");
        const tab = context.pages().find(page => page.url() === input.address);
        assert.ok(tab);
        return tab;
    }
    async function confirm(tab) {
        const opening = context.waitForEvent("page", {timeout: 5000});
        const click = tab.locator("button").click({timeout: 10000});
        const local = await opening;
        await local.getByText("Разрешить", {exact: true}).waitFor({timeout: 5000});
        assert.equal(local.url(), "about:blank");
        assert.equal(fs.existsSync("confirmed"), false);
        await local.getByText("Разрешить", {exact: true}).click({timeout: 5000});
        await click;
        assert.equal(fs.readFileSync("confirmed", "utf8"), "GET\n");
        fs.unlinkSync("confirmed");
    }
    try {
        const other = await context.newPage();
        await other.setContent("<p>Другая вкладка</p>");
        await (await challenge()).close();
        const tab = await challenge();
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
        assert.deepEqual(await read(), result);
        await context.close();
        context = await reader.connect();
        assert.deepEqual(await read(), result);
        step("rate");
        await confirm(await challenge());
        await context.close();
        context = await reader.connect();
        step("done");
        const paused = await read();
        assert.equal(paused.block.reason, "rate");
        assert.ok(paused.block.retry > 0);
    } finally {
        await context.close();
    }
}

check().finally(() => {
    process.chdir(original);
    fs.rmSync(dir, {recursive: true, force: true});
});

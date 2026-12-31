// Личный снимок учебного архива. На диск для просмотра выводятся только два снимка экрана.
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const {execFileSync} = require("node:child_process");
const {pathToFileURL} = require("node:url");
const {chromium} = require("../integrations/kad/node_modules/playwright-core");

const temp = process.argv[3];
const dir = fs.mkdtempSync(path.join(temp, "lf-overview-"));
const root = path.join(dir, "Работа");
const vault = path.join(dir, "Оригиналы");
const index = path.join(dir, "Личный индекс");
const source = "examples/archive/new.json";
const run = (cmd, ...args) => JSON.parse(execFileSync(process.argv[2],
  ["archive", cmd, root, source, "--db", index, ...args]));
const pageFile = name => pathToFileURL(path.join(dir, run("overview", "--out", name).report)).href;
const pages = [];

function office() {
  fs.mkdirSync(root);
  fs.mkdirSync(vault);
  run("create", "--approve", run("plan").approve);
  const form = JSON.parse(fs.readFileSync("examples/archive/receipt.json", "utf8"));
  const receipt = path.join(dir, "Приём.json");
  form.source = "Передача </script><img src=x> от клиента";
  fs.writeFileSync(receipt, JSON.stringify(form));
  fs.writeFileSync(path.join(dir, form.file), "abc");
  const entry = run("receive", "--originals", vault, receipt);
  run("links", "--apply", "examples/archive/link.json");
  const group = JSON.parse(fs.readFileSync("examples/archive/with-attachments.json", "utf8"));
  for (const item of group.related) fs.writeFileSync(path.join(dir, item.file), item.file);
  fs.writeFileSync(receipt, JSON.stringify(group));
  const bundle = run("receive", "--originals", vault, receipt);
  const attachment = path.join(root, bundle.related[2].current);
  const file = path.join(root, entry.current);
  const renamed = path.join(path.dirname(file), "Соглашение 100% #17.txt");
  fs.renameSync(file, renamed);
  fs.writeFileSync(path.join(path.dirname(file), "Черновик.html"), "Не открывать");
  run("sync");
  for (const choice of [["--case","2"], ["--case","3"], ["--client","Северная линия"]]) {
    const result = run("card", ...choice, "--publish");
    const file = path.join(root, result.path);
    const html = fs.readFileSync(file, "utf8");
    assert.ok(!html.includes("Маяк") && !html.includes(root));
    pages.push(pathToFileURL(file).href);
  }
  const before = fs.readFileSync(index);
  const fresh = pageFile("Обзор.html");
  fs.writeFileSync(renamed, "edited");
  const changed = pageFile("Изменения.html");
  fs.unlinkSync(renamed);
  const missing = pageFile("Проверить.html");
  fs.writeFileSync(renamed, "abc");
  fs.renameSync(path.join(root, "Маяк/Дела/Д-001 Претензия по аренде"), path.join(dir, "Отдельно"));
  const lost = pageFile("Поиск папки.html");
  fs.mkdirSync(path.join(root, "Северная линия/Дела/Д-001 Второй спор"));
  const duplicate = pageFile("Повтор кода.html");
  assert.deepEqual(fs.readFileSync(index), before);
  return {fresh, changed, missing, renamed, attachment, lost, duplicate};
}

async function check() {
  const {fresh, changed, missing, renamed, attachment, lost, duplicate} = office();
  const browser = await chromium.launch({executablePath:process.env.LEGALFLOW_CHROMIUM, chromiumSandbox:true});
  try {
    const context = await browser.newContext({offline:true, viewport:{width:1366,height:900}});
    const errors = [];
    context.on("request", r => {if (!r.url().startsWith("file:")) errors.push("сеть");});
    const page = await context.newPage();
    page.setDefaultTimeout(5000);
    page.on("pageerror", e => errors.push(e.message));
    page.on("console", m => {if (m.type() === "error") errors.push(m.text());});
    const count = () => page.locator("#list button").count();
    const search = word => page.getByLabel("Поиск").fill(word);
    const fits = () => page.evaluate(() => document.documentElement.scrollWidth <= innerWidth);
    await page.goto(fresh);
    assert.equal(await count(), 3);
    await search("Д-001");
    assert.equal(await count(), 2);
    await search("поставки долг северного причала");
    assert.equal(await count(), 2);
    assert.ok(await fits());
    await page.screenshot({path:path.join(temp, "archive-wide.png"), fullPage:true});
    await search("Договор 42");
    assert.equal(await count(), 1);
    const link = page.getByRole("link", {name:"Открыть редакцию"});
    const target = await link.evaluate(a => a.href);
    assert.equal(target, pathToFileURL(renamed).href);
    const opened = context.waitForEvent("page", {timeout:5000});
    await link.click();
    const viewer = await opened;
    await viewer.waitForLoadState();
    assert.equal(await viewer.locator("body").innerText(), "abc");
    await viewer.close();
    for (const value of ["Объём.pdf", "Объем.sig"]) {
      await search(value);
      assert.equal(await count(), 1);
    }
    await search("03 14 договор");
    assert.equal(await count(), 1);
    await page.locator("summary").filter({hasText:"100%"}).click();
    assert.ok((await page.locator(".timeline").innerText()).includes("2025-03-14"));
    assert.ok((await page.locator("main").innerText()).includes("<img src=x>"));
    assert.equal(await page.locator("img").count(), 0);
    await page.locator("summary").filter({hasText:"Черновик"}).click();
    const links = name => page.locator("details").filter({
      has:page.locator("summary").filter({hasText:name})
    }).locator("a");
    assert.equal(await links("Черновик").count(), 0);
    assert.equal(await links("100%").evaluate(a => a.href), target);
    assert.equal(await links("Спецификация к договору").evaluate(a => a.href), pathToFileURL(attachment).href);
    assert.equal(await page.locator("a").count(), 2);
    await page.setViewportSize({width:360,height:740});
    assert.ok(await fits());
    await page.screenshot({path:path.join(temp, "archive-small.png"), fullPage:true});
    await page.getByRole("button",{name:"Сбросить"}).click();
    await page.getByLabel("Клиент", {exact:true}).selectOption("Маяк");
    assert.equal(await count(), 1);
    for (const [url, reason] of [[changed,"В папке другая редакция"],[missing,"Редакция не найдена"]]) {
      await page.goto(url);
      await page.getByLabel("Требуют проверки").check();
      assert.equal(await count(), 2);
      await search("42");
      assert.ok((await page.locator("main").innerText()).includes(reason));
      assert.equal(await page.locator("a").count(), 0);
      assert.ok(await fits());
    }
    await page.goto(lost);
    assert.equal(await count(), 3);
    assert.match(await page.locator("#count").innerText(), /на месте · 2 \/ Не найдены · 1/);
    assert.ok(await page.locator("#list").getByText("Папка не найдена").isVisible());
    await page.goto(duplicate);
    const totals = await page.locator("#count").innerText();
    assert.match(totals, /на месте · 3 \/ Не найдены · 1/);
    assert.match(totals, /Пар клиент \+ код · 2/);
    await page.goto(pages[0]);
    assert.equal(await count(), 1);
    const direct = page.locator("details").filter({hasText:"100%"}).locator("a");
    assert.equal(await direct.evaluate(a => a.href), target);
    assert.ok(!(await direct.getAttribute("href")).startsWith("file:"));
    await page.goto(pages[1]);
    assert.equal(await count(), 1);
    assert.equal(await link.evaluate(a => a.href), target);
    assert.ok((await link.getAttribute("href")).startsWith("../"));
    await page.goto(pages[2]);
    assert.equal(await count(), 2);
    assert.ok(await fits());
    const loose = path.join(dir, "Отдельная копия.html");
    fs.copyFileSync(new URL(pages[1]), loose);
    await page.goto(pathToFileURL(loose).href);
    assert.equal(await page.locator("a").count(), 0);
    assert.match(await page.locator("main").innerText(), /вне своей локальной папки/);
    assert.deepEqual(errors, []);
    console.log("Опись без сети, поиск, история, предупреждения и переход к точной редакции проверены.");
  } finally { await browser.close(); }
}

check().catch(e => { console.error(e); process.exitCode = 1; });

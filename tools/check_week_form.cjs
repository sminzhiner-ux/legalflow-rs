// Стандартный сервер GitHub, существующий драйвер Chromium и вымышленный журнал.
const assert = require("node:assert/strict");
const fs = require("node:fs/promises");
const { execFileSync } = require("node:child_process");
const { pathToFileURL } = require("node:url");
const { chromium } = require("../integrations/kad/node_modules/playwright-core");

async function main() {
  const browser = await chromium.launch({executablePath:process.env.LEGALFLOW_CHROMIUM, chromiumSandbox:true});
  try {
    const context = await browser.newContext({offline:true, viewport:{width:380,height:770}});
    const page = await context.newPage();
    const failures = [];
    page.on("pageerror", error => failures.push(error.message));
    page.on("request", r => {if (!/^(file|blob):/.test(r.url())) failures.push("network");});
    const url = pathToFileURL(process.argv[2]).href;
    await page.goto(url);
    assert.equal(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), true);
    const save = async () => {
      const pending = page.waitForEvent("download", {timeout:7000});
      await page.getByRole("button",{name:"Сохранить файл"}).click();
      const result = await pending;
      assert.equal(result.suggestedFilename(), "week.json");
      return fs.readFile(await result.path(), "utf8");
    };
    const sample = JSON.parse(execFileSync("python3",["-I","-B","dsm/kit/measure.py","form"]));
    assert.deepEqual(JSON.parse(await save()), sample);
    await page.getByLabel("Перейти к разделу").selectOption({label:"День 8"});
    assert.ok(await page.locator("section").filter({hasText:"День 8"}).evaluate(s => s.contains(document.activeElement)));
    await page.getByLabel("Вид",{exact:true}).selectOption({label:"имитация"});
    await page.getByLabel("Получен один обновлённый файл на телефоне").selectOption({label:"Да"});
    const partial = JSON.parse(execFileSync("python3",["-I","-B","dsm/kit/measure.py","report"],{input:await save()}));
    assert.deepEqual(partial["До недели"]["Да"], ["Получен один обновлённый файл на телефоне"]);
    assert.ok(partial["До недели"]["Нет отметки"].includes("На телефоне открыт перенос на 30 января в 11:00 МСК"));
    await page.getByLabel("Дата начала МСК").fill("2027-01-15");
    const event = page.locator("section").filter({hasText:"Перенос из письма и КАД"});
    await event.getByLabel("Первый текст").fill("2027-01-15T10:03");
    await event.getByLabel("Сообщений").fill("1");
    await event.getByLabel("Часовой пояс верен").selectOption({label:"Нет"});
    await event.getByLabel("Источник файла").selectOption({label:"Программа"});
    const file = await save();
    const row = JSON.parse(file)["События"]["Перенос из письма и КАД"];
    assert.equal(row["Первый текст"], "2027-01-15 10:03");
    assert.equal(row["Сообщений"], 1);
    assert.equal(row["Часовой пояс верен"], false);
    assert.equal(row["Источник файла"], "Программа");
    const report = JSON.parse(execFileSync("python3",["-I","-B","dsm/kit/measure.py","report"],{input:file}));
    assert.equal(report["Итоги по делу"]["Без помощи, %"], 0);
    await page.getByRole("button",{name:"Открыть файл"}).click();
    await page.getByText(/Сначала сохраните записи/).waitFor();
    await page.reload();
    const open = async data => page.locator("#upload").setInputFiles({
      name:"week.json", mimeType:"application/json", buffer:Buffer.from(data)});
    await open(file.replace("Программа","<img src=x>"));
    await page.getByText(/Нужен файл/).waitFor();
    assert.deepEqual(JSON.parse(await save()), sample);
    await open(file);
    await page.getByText("Записи загружены").waitFor();
    assert.equal(await save(), file);
    assert.ok((await page.pdf({format:"A4"})).length > 10000);
    assert.deepEqual(failures, []);
    console.log("Бланк без сети, сохранение, повторное открытие и печать проверены.");
  } finally {await browser.close();}
}
main().catch(e => {console.error(e); process.exitCode = 1;});

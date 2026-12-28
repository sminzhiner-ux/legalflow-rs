// Локальный обмен через закрытый каталог одного профиля. Слушающих портов нет.
// Приложение держит очередь КАД до фиксации результата в базе.
const fs = require("node:fs");
const path = require("node:path");
const {setTimeout: wait} = require("node:timers/promises");
const {randomUUID} = require("node:crypto");
const home = process.env.HOME;
const marker = path.join(home, "active");
const inbox = path.join(home, "next");

function active() {
    try {
        const info = fs.statSync(marker);
        if (Math.abs(info.mtimeMs - Date.now()) < 5000) return fs.readFileSync(marker, "utf8");
    } catch {}
}

function atomic(file, contents) {
    const temp = file + "-" + randomUUID();
    fs.writeFileSync(temp, contents, {flag: "wx", mode: 0o600});
    fs.renameSync(temp, file);
}

async function client() {
    const input = JSON.parse(fs.readFileSync(0, "utf8"));
    input.zones = JSON.parse(process.env.LEGALFLOW_KAD_ZONES || "{}");
    // Меняется при обновлении драйвера или программы.
    const version = require("node:crypto").createHash("sha256");
    for (const key of ["LEGALFLOW_PLAYWRIGHT", "LEGALFLOW_CHROMIUM"]) version.update(process.env[key]);
    version.update(JSON.stringify(["LEGALFLOW_KAD_WINDOW", "DISPLAY", "XAUTHORITY"].map(k => process.env[k])));
    for (const file of ["session", "read", "page", "events", "cancellation", "network", "prompt", "window"])
        version.update(fs.readFileSync(file + ".cjs"));
    const build = version.digest("hex");
    let id = active();
    if (id && !id.startsWith(build + "-")) {
        atomic(inbox, JSON.stringify({id, stop: true}));
        for (let n = 0; n < 300 && active() === id; n++) await wait(100);
        id = active();
        if (id) throw Error();
    }
    if (!id) {
        id = build + "-" + randomUUID();
        const child = require("node:child_process").spawn(process.execPath, [__filename, id], {
            cwd: home, detached: true, windowsHide: true, stdio: "ignore"
        });
        child.unref();
        for (let n = 0; n < 300 && active() !== id; n++) {
            if (child.exitCode !== null) throw Error();
            await wait(50);
        }
        if (active() !== id) throw Error();
    }
    atomic(inbox, JSON.stringify({id, dir: path.basename(process.cwd()), input, at: Date.now()}));
    for (;;) {
        if (fs.existsSync("answer")) {
            process.stdout.write(fs.readFileSync("answer"));
            return;
        }
        if (active() !== id) throw Error();
        await wait(40);
    }
}

async function serve(id) {
    const reader = require("./read.cjs");
    const context = await reader.connect();
    let closed = false;
    let busy = false;
    function retire() {
        if (active() === id) fs.rmSync(marker, {force: true});
        process.exit();
    }
    async function stop() {
        if (closed) return;
        closed = true;
        await require("./window.cjs").owner(context).drain();
        await context.close().catch(() => {});
        retire();
    }
    context.on("close", () => { if (!closed) retire(); });
    for (const signal of ["SIGTERM", "SIGINT"]) process.on(signal, stop);
    atomic(marker, id);
    const heartbeat = setInterval(() => {
        if (active() !== id) return void stop();
        const now = new Date();
        try { fs.utimesSync(marker, now, now); } catch { void stop(); }
    }, 1000);
    async function next() {
        if (closed || busy || !fs.existsSync(inbox) || active() !== id) return;
        busy = true;
        try {
            const job = JSON.parse(fs.readFileSync(inbox, "utf8"));
            if (job.id !== id) return;
            fs.unlinkSync(inbox);
            if (job.stop) return await stop();
            if (Math.abs(Date.now() - job.at) > 5000 || !/^job-[a-zA-Z0-9_-]+$/.test(job.dir) ||
                !fs.lstatSync(job.dir).isDirectory()) return;
            const timer = setTimeout(stop, 95000);
            try {
                const result = await reader.read(context, job.input, job.dir);
                atomic(path.join(job.dir, "answer"), JSON.stringify(result));
            } finally {
                clearTimeout(timer);
            }
        } catch {
            clearInterval(heartbeat);
            await stop();
        } finally {
            busy = false;
        }
    }
    setInterval(next, 100);
}
const task = process.argv[2] ? serve(process.argv[2]) : client();
task.catch(() => process.exit(1));

// Только факты из видимых полей КАД. Позиция строки в выдаче не задаёт порядок актов.
function iso(value) {
    const match = /^(\d\d)\.(\d\d)\.(\d{4})$/.exec(value);
    if (!match) throw Error();
    const date = match[3] + "-" + match[2] + "-" + match[1];
    if (new Date(date).toISOString().slice(0, 10) !== date) throw Error();
    return date;
}

const transfer = /^(Об отложении|О переносе) судебного заседания(?: |$)/i;

function appointment(row, courtZone, event) {
    const filing = /^(Ходатайство|Заявление|Протокол|Жалоба)/i;
    if (filing.test(row.kind) || filing.test(row.title)) return;
    const lines = row.details.filter(t => /^Дата и время судебного заседания/i.test(t));
    const cancel = /^(Об отмене судебного заседания|Судебное заседание отменено)$/i.test(row.title);
    const move = transfer.test(row.title);
    const scheduled = /^О назначении судебного заседания/i.test(row.title);
    if (!lines.length && !cancel && !move && !scheduled && row.kind !== "Судебное заседание") return;
    const unclear = {kind: "unclear"};
    // Не теряем известную дату, когда часы или пояс ещё требуют сверки.
    const days = lines.flatMap(t => t.match(/\d\d\.\d\d\.\d{4}/g) || []).map(iso).sort();
    if (days.length) event.slot = {local: days.at(-1), zone: "время требует сверки"};
    if (!/^(Определение|Судебное заседание|Решение|Постановление)$/i.test(row.kind)) return unclear;
    const denial = /отмен|отказ|без удовлетворения|не состо|не назнач|уточня|не будет|не провод/i;
    const contrary = row.details.some(t => denial.test(t) || /перенос|отложен/i.test(t));
    if (cancel) return lines.length || contrary ? unclear : {kind: "cancelled"};
    if (contrary || lines.length !== 1 || denial.test(row.title)) return unclear;
    if (!scheduled && !move && !/^(Судебное заседание|О принятии.*(?:производств|назначени)|Перерыв в заседании)/i.test(row.title)) return unclear;
    const match = /^Дата и время судебного заседания:?\s+(\d\d\.\d\d\.\d{4}),?\s+([01]\d|2[0-3]):([0-5]\d)(?:\s+(МСК))?(?:,\s*(зал(?: судебных заседаний)?\s*(?:№\s*)?[\dа-яa-z.-]+))?$/i.exec(lines[0]);
    if (!match) return unclear;
    const [, day, hour, minute, msk, room] = match;
    const zone = msk ? "Europe/Moscow" : courtZone;
    const local = iso(day) + "T" + hour + ":" + minute + ":00";
    event.slot = {local, zone: zone || "пояс неизвестен"};
    if (typeof zone !== "string" || !zone) {
        event.note = "Не установлен часовой пояс суда";
        return unclear;
    }
    return {kind: "scheduled", local, room: room || null, zone};
}

function events(rows, group, selected, zone, hash) {
    const instance = {id: group.id, stage: group.stage, court: group.court};
    return rows.map(row => {
        const date = iso(row.date);
        if (!row.kind || !row.title) throw Error();
        const source = row.id || "text-" + hash([date, row.kind, row.title, row.details]);
        if (!/^[a-z0-9_-]+$/i.test(source)) throw Error();
        const title = [row.kind, row.title, ...row.details].join(" · ");
        const event = {id: group.id + ":" + source, date, title, instance};
        if (row.publication.length) {
            const dates = row.publication.map(line => iso(line.match(/\d\d\.\d\d\.\d{4}/)?.[0]));
            if (new Set(dates).size !== 1) throw Error();
            event.published = dates[0];
        }
        if (group.id === selected) {
            const decision = appointment(row, zone, event);
            if (decision) {
                event.hearing = {
                    id: "kad-" + hash(event.id), order: Number(date.replaceAll("-", "")), decision,
                    fingerprint: hash([row.date, row.kind, row.title, row.details])
                };
                event.transfer = transfer.test(row.title);
            }
        }
        return event;
    });
}

// На сайте нет ключа, связывающего два назначения. Если к дате нового
// акта ещё предстояло другое заседание, проверяем явное указание на перенос.
function linkAppointments(history) {
    const rows = history.filter(e => e.hearing).sort((a, b) =>
        a.date.localeCompare(b.date) || a.id.localeCompare(b.id));
    let pending = [];
    let key;
    let previous;
    for (const event of rows) {
        const {transfer: move, slot, note, hearing} = event;
        delete event.transfer;
        delete event.slot;
        delete event.note;
        const decision = hearing.decision;
        pending = pending.filter(d => d.local.slice(0, 10) >= event.date);
        if (pending.length > 32) throw Error();
        // Два акта за день не ранжируем по ключу сайта. Порядок проверит History.
        if (!key || (!pending.length && slot && !move && event.date !== previous)) key = hearing.id;
        previous = event.date;
        hearing.id = key;
        if (note) hearing.note = note;
        if (pending.length > 1 || (slot && !move &&
            pending.some(d => d.local !== slot.local || d.zone !== slot.zone))) {
            const dates = pending.map(d => [d.local.slice(0, 10).split("-").reverse().join("."),
                d.local.slice(11, 16), d.zone].filter(Boolean).join(" "));
            hearing.note = [note, "Связь с назначением " + dates.join(", ") + " требует сверки"]
                .filter(Boolean).join(" · ");
            hearing.decision = {kind: "unclear"};
            if (slot) pending.push(slot);
        } else if (slot || decision.kind === "cancelled") {
            pending = slot ? [slot] : [];
        }
    }
}

module.exports = {events, linkAppointments};

// Только факты из видимых полей КАД. Позиция строки в выдаче не задаёт порядок актов.
const { isCancellation } = require("./cancellation.cjs");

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
    const cancel = isCancellation(row.title, row.details);
    const move = transfer.test(row.title);
    const scheduled = /^О назначении судебного заседания/i.test(row.title);
    if (!lines.length && !cancel && !move && !scheduled && row.kind !== "Судебное заседание") return;
    const unclear = {kind: "unclear"};
    // Не теряем известную дату, когда часы или пояс ещё требуют сверки.
    const evidence = [row.title, ...row.details];
    const days = evidence.flatMap(t => t.match(/\d\d\.\d\d\.\d{4}/g) || []).map(iso).sort();
    if (days.length) event.slot = {local: days.at(-1), zone: "время требует сверки"};
    if (!/^(Определение|Судебное заседание|Решение|Постановление)$/i.test(row.kind)) return unclear;
    if (cancel) return {kind: "cancelled"};
    const denial = /отмен|отказ|без удовлетворения|не состо|не назнач|уточня|не будет|не провод/i;
    const contrary = row.details.some(t => denial.test(t) || /перенос|отложен/i.test(t));
    if (contrary || lines.length !== 1 || denial.test(row.title)) return unclear;
    if (!scheduled && !move && !/^(Судебное заседание|О принятии.*(?:производств|назначени)|Перерыв в заседании)/i.test(row.title)) return unclear;
    const match = /^Дата и время судебного заседания:?\s+(\d\d\.\d\d\.\d{4}),?\s+([01]\d|2[0-3]):([0-5]\d)(?:\s+(МСК))?(?:,\s*(зал(?: судебных заседаний)?\s*(?:№\s*)?[\dа-яa-z.-]+))?$/i.exec(lines[0]);
    if (!match) return unclear;
    const [, day, hour, minute, msk, room] = match;
    // Сверяем часы и в заголовке, и в дополнительных строках без подписи поля КАД.
    for (const line of evidence) {
        for (const time of line.matchAll(/\b(\d{1,2})\s*:\s*(\d\d)\b/g)) {
            if (Number(time[1]) !== Number(hour) || time[2] !== minute) return unclear;
        }
    }
    if (days[0] !== days.at(-1)) return unclear;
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
        const event = {id: group.id + ":" + source, date, title, instance, pdfs: row.pdfs};
        event.expects_pdf = /^(Определение|Решение|Постановление|Судебный приказ)$/i.test(row.kind);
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
    const days = new Map();
    for (const event of history) {
        if (!event.hearing) continue;
        if (!days.has(event.date)) days.set(event.date, []);
        days.get(event.date).push(event);
    }
    let pending = [];
    let key;
    for (const date of [...days.keys()].sort()) {
        const day = days.get(date);
        const slots = day.flatMap(e => e.slot ? [e.slot] : []);
        pending = pending.filter(d => d.local.slice(0, 10) >= date);
        if (pending.length + slots.length > 32) throw Error();
        // Идентификаторы нужны для устойчивого ключа, но не определяют порядок актов.
        if (!key || (!pending.length && slots.length && !day.some(e => e.transfer))) {
            key = day.map(e => e.hearing.id).sort()[0];
        }
        const ambiguous = day.length > 1;
        const overlap = pending.length > 1 || pending.some(d => d.disputed) ||
            day.some(e => e.slot && !e.transfer &&
                pending.some(d => d.local !== e.slot.local || d.zone !== e.slot.zone));
        const dates = pending.map(d => [d.local.slice(0, 10).split("-").reverse().join("."),
            d.local.slice(11, 16), d.zone].filter(Boolean).join(" ")).sort();
        for (const event of day) {
            event.hearing.id = key;
            const notes = [event.note];
            if (ambiguous) notes.push("Порядок актов за один день требует сверки");
            if (overlap) notes.push("Связь с назначением " + dates.join(", ") + " требует сверки");
            if (ambiguous || overlap) event.hearing.decision = {kind: "unclear"};
            if (notes.some(Boolean)) event.hearing.note = notes.filter(Boolean).join(" · ");
            delete event.transfer;
            delete event.slot;
            delete event.note;
        }
        if (ambiguous || overlap) {
            // Отмена в спорной группе не снимает ни одну из возможных дат.
            pending = pending.concat(slots).map(d => ({...d, disputed: true}));
        } else if (slots.length || day[0].hearing.decision.kind === "cancelled") {
            pending = slots;
        }
    }
}

module.exports = {events, linkAppointments};

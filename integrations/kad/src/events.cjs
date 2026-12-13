// Только факты из видимых полей КАД. Позиция строки в выдаче не задаёт порядок актов.
function iso(value) {
    const match = /^(\d\d)\.(\d\d)\.(\d{4})$/.exec(value);
    if (!match) throw Error();
    const date = match[3] + "-" + match[2] + "-" + match[1];
    if (new Date(date).toISOString().slice(0, 10) !== date) throw Error();
    return date;
}

function appointment(row, courtZone) {
    if (!/^(Определение|Судебное заседание|Решение|Постановление)$/i.test(row.kind) ||
        /^(Ходатайство|Заявление|Протокол|Жалоба)/i.test(row.title)) return;
    const lines = row.details.filter(t => /^Дата и время судебного заседания/i.test(t));
    const cancel = /^(Об отмене судебного заседания|Судебное заседание отменено)$/i.test(row.title);
    const move = /^(Об отложении|О переносе) судебного заседания/i.test(row.title);
    const scheduled = /^О назначении судебного заседания/i.test(row.title);
    if (!lines.length && !cancel && !move && !scheduled && row.kind !== "Судебное заседание") return;
    const unclear = {kind: "unclear"};
    if (cancel) return lines.length ? unclear : {kind: "cancelled"};
    if (lines.length !== 1 || /отмен|отказ|без удовлетворения/i.test(row.title)) return unclear;
    const match = /^Дата и время судебного заседания:?\s+(\d\d\.\d\d\.\d{4}),?\s+([01]\d|2[0-3]):([0-5]\d)(?:\s+(МСК))?(?:,\s*(зал(?: судебных заседаний)?\s*(?:№\s*)?[\dа-яa-z.-]+))?$/i.exec(lines[0]);
    if (!match) return unclear;
    const [, day, hour, minute, msk, room] = match;
    const zone = msk ? "Europe/Moscow" : courtZone;
    if (typeof zone !== "string" || !zone) return unclear;
    return {kind: "scheduled", local: iso(day) + "T" + hour + ":" + minute + ":00", room: room || null, zone};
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
            const decision = appointment(row, zone);
            if (decision) {
                event.hearing = {id: "kad", order: Number(date.replaceAll("-", "")), decision};
            }
        }
        return event;
    });
}

module.exports = {events};

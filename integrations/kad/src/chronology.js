// Изолированная модель КАД. Ответы на раскрытие и смену страницы лежат в template.
// Элементы источника остаются в неактивном документе, обработчики сайта не запускаются.
function hasChallenge(root) {
    const pending = [root];
    while (pending.length) {
        const fragment = pending.pop();
        if (fragment.querySelector("form#confirm")) return true;
        for (const template of fragment.querySelectorAll("template")) pending.push(template.content);
    }
    return false;
}

function token(value) {
    requireField(value && /^[a-zA-Z0-9-]+$/.test(value));
    return value;
}

function dateFromKad(value) {
    const [, day, month, year] = requireField(/^(\d\d)\.(\d\d)\.(\d{4})$/.exec(value));
    return year + "-" + month + "-" + day;
}

function appointment(row, details, instance, zone) {
    const id = instance + "_" + token(row.dataset.session);
    const order = number(row.dataset.order);
    if (details === "Судебное заседание отменено") return {id, order, decision: {kind: "cancelled"}};
    if (details === "Время заседания уточняется") return {id, order, decision: {kind: "unclear"}};
    const [, day, time, room] = requireField(
        /^Судебное заседание (\d\d\.\d\d\.\d{4}) в ([01]\d:\d\d|2[0-3]:\d\d)(?:, (зал [\dА-Яа-я-]+))?$/.exec(details)
    );
    requireField(zone && Number(time.slice(3)) < 60);
    return {id, order, decision: {
        kind: "scheduled", local: dateFromKad(day) + "T" + time + ":00", zone, room: room ?? null
    }};
}

const unclearAppointment = new Error("неполные или противоречивые сведения о заседании");
const schedulingTitle = /^(О назначении|Об отложении|О переносе) судебного заседания/i;
const cancellationTitle = /^(Об отмене судебного заседания|Судебное заседание отменено)$/i;

function courtAppointment(row, title, details, instance, zone) {
    try {
        const hearing = appointment(row, details, instance, zone);
        const cancelled = hearing.decision.kind === "cancelled";
        if (title !== "Судебное заседание") {
            requireField(cancelled ? cancellationTitle.test(title) :
                schedulingTitle.test(title) && !/отмен/i.test(title));
        }
        return hearing;
    } catch {
        throw unclearAppointment;
    }
}

function chronologyRow(row, section, current, zone) {
    requireField(row.dataset.instance_id === section.id);
    children(row, "p.case-type, h2, span.js-case-result-text, p.additional-info, p.js-case-publish_info");
    const kind = text(row, ".case-type");
    const results = row.querySelectorAll(".js-case-result-text");
    requireField(results.length === 1);
    const title = requireField(results[0].textContent.trim().replace(/\s+/g, " ").replace(/^\[Подписано\]\s*/, ""));
    const event = {
        id: section.id + ":" + token(row.dataset.id), date: dateFromKad(row.dataset.date),
        title, instance: section
    };
    if (row.querySelector(".js-case-publish_info")) {
        const publication = text(row, ".js-case-publish_info");
        const match = /^Дата публикации: (\d\d\.\d\d\.\d{4}) г\. \d\d:\d\d:\d\d МСК$/.exec(publication);
        event.published = dateFromKad(requireField(match)[1]);
    }
    const details = row.querySelector(".additional-info") ? text(row, ".additional-info") : "";
    // В этой карточке только выбранное рассмотрение связано с действующим
    // производством. Реквизиты других разделов и просьб сторон остаются в истории.
    const documentType = /^(Ходатайство|Заявление|Жалоба|Протокол)( |$)/i;
    const request = documentType.test(kind) || documentType.test(title);
    const ruling = kind === "Определение" &&
        (schedulingTitle.test(title) || cancellationTitle.test(title));
    if (request) {
        if (documentType.test(kind) && !title.startsWith(kind)) event.title = kind + " · " + title;
        if (details) event.title += " · В документе указано «" + details + "»";
    } else if (section.id === current.id && (ruling || kind === "Судебное заседание")) {
        event.hearing = courtAppointment(row, title, details, section.id, zone);
    } else {
        if (section.id === current.id && (row.hasAttribute("data-session") ||
            row.hasAttribute("data-order") || /заседани/i.test(details))) throw unclearAppointment;
        if (details) event.title += " · " + details;
    }
    return event;
}

function partyColumns(card) {
    const table = one(one(card, "#gr_case_partps"), "table.b-case-info");
    const roles = children(one(one(table, "thead"), "tr"), "td");
    const columns = children(one(one(table, "tbody"), "tr"), "td");
    requireField(columns.length === roles.length);
    return columns.flatMap((column, index) => {
        const role = requireField(roles[index].textContent.trim());
        return children(one(column, "ul"), "li").map(item => {
            const party = one(item, ".js-rollover");
            return {id: requireField(party.id), name: text(party, "a"), role};
        });
    });
}

function instanceInfo(header) {
    const toggle = one(header, "div.js-collapse");
    return {
        id: token(header.dataset.id), court: text(toggle, ".instantion-name"),
        stage: text(one(toggle, ".l-col"), "strong")
    };
}

function pageResponses(card) {
    const responses = new Map();
    for (const template of card.querySelectorAll("template")) {
        const key = token(template.dataset.instance) + ":" + number(template.dataset.page);
        requireField(!responses.has(key) && template.content.childElementCount === 1);
        const wrapper = template.content.firstElementChild;
        requireField(wrapper.matches(".js-chrono-items-wrapper"));
        responses.set(key, wrapper);
    }
    return responses;
}

function readInstance(header, responses, current, zone) {
    const section = instanceInfo(header);
    const container = header.nextElementSibling;
    requireField(container?.matches(".js-chrono-items-container") && !container.childElementCount);
    const rows = [];
    let pageCount;
    let control = one(header, "div.js-collapse");
    for (let index = 1; control; index++) {
        // Только переход по доступному элементу. Номер берём из указателя КАД.
        requireField(!control.matches("[disabled], [aria-disabled=true], [hidden]"));
        const requested = control.matches(".js-collapse") ? 1 : number(control.dataset.page_num);
        requireField(requested === index);
        const key = section.id + ":" + requested;
        const wrapper = requireField(responses.get(key));
        responses.delete(key);
        container.replaceChildren(wrapper);
        header.classList.add("b-chrono-item-header-expanded");
        children(wrapper, "div.js-chrono-item, span.js-chrono-pagination-pager-item");
        const pager = [...wrapper.querySelectorAll(".js-chrono-pagination-pager-item")];
        pageCount ??= pager.length;
        requireField(pager.length === pageCount);
        for (const [i, item] of pager.entries()) {
            requireField(item.parentElement === wrapper && number(item.dataset.page_num) === i + 1);
            const active = [...item.classList].some(name => name.endsWith("--active"));
            requireField(active === (index === i + 1));
        }
        const items = wrapper.querySelectorAll(".js-chrono-item");
        requireField(items.length || (!pager.length && header.dataset.total === "0"));
        for (const item of items) {
            requireField(item.parentElement === wrapper);
            rows.push(chronologyRow(item, section, current, zone));
        }
        control = pager[index];
    }
    requireField(rows.length === number(header.dataset.total));
    return rows;
}

function chronology(root) {
    const cards = children(root, "meta[charset], div.js-case-card-content")
        .filter(node => node.matches(".js-case-card-content"));
    requireField(cards.length === 1);
    const card = cards[0];
    children(card, "a.js-case-header-case_num, #case-category, #gr_case_partps, .b-case-chrono-content, template");
    const chrono = one(card, ".b-case-chrono-content");
    const headers = [...chrono.querySelectorAll(".js-chrono-item-header")];
    const active = headers.filter(h => h.dataset.id === chrono.dataset.current);
    requireField(active.length === 1);
    const current = instanceInfo(active[0]);
    const result = {
        link: requireField(one(card, "a.js-case-header-case_num").getAttribute("href")),
        binding: requireField(card.dataset.key), number: text(card, ".js-case-header-case_num"),
        court: current.court, stage: current.stage, title: text(card, "#case-category"),
        parties: partyColumns(card), deadlines: []
    };
    try {
        const total = number(chrono.dataset.total);
        requireField(headers.length === total && chrono.childElementCount === 2 * total);
        requireField(new Set(headers.map(h => h.dataset.id)).size === total);
        const responses = pageResponses(card);
        const events = [];
        for (const header of headers) {
            requireField(header.parentElement === chrono);
            const rows = readInstance(header, responses, current, chrono.dataset.zone);
            for (const row of rows) events.push(row);
        }
        requireField(!responses.size && new Set(events.map(e => e.id)).size === events.length);
        result.kad = {complete: true, events};
    } catch (cause) {
        const error = cause === unclearAppointment ? unclearAppointment.message :
            "проверьте разделы и страницы истории КАД";
        result.kad = {complete: false, events: [], error};
    }
    return {card: result};
}

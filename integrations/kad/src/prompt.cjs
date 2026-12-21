module.exports = function copyPrompt(html) {
    // Не вставляем ответ сервера в страницу. Передаём проверке карточки только
    // видимый текст и признаки требования подтверждения. Никаких переходов или форм.
    const source = document.createElement("template");
    source.innerHTML = html;
    function copyVisible(parent, target, depth) {
        if (depth > 100) throw Error();
        for (const node of parent.childNodes) {
            if (node.nodeType === Node.TEXT_NODE) {
                target.append(document.createTextNode(node.data));
                continue;
            }
            if (node.nodeType !== Node.ELEMENT_NODE || node.matches(
                "script, style, template, title, noscript, [hidden], input[type=hidden]")) continue;
            if (node.style?.display === "none" || node.style?.visibility === "hidden" ||
                node.style?.opacity === "0") continue;
            const child = document.createElement("span");
            child.id = node.id;
            child.className = node.getAttribute("class") || "";
            // На span атрибуты не вызывают загрузку и отправку данных.
            if (node.matches("form, iframe, [id], [class]")) {
                for (const name of ["src", "action"]) {
                    if (node.hasAttribute(name)) child.setAttribute(name, node.getAttribute(name));
                }
            }
            if (node.matches("form, iframe")) {
                child.setAttribute("role", "dialog");
                child.append("\u00a0");
            }
            target.append(child);
            copyVisible(node, child, depth + 1);
        }
    }
    const visible = document.createElement("div");
    copyVisible(source.content, visible, 0);
    document.body.append(visible);
};

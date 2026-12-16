// Одинаковая проверка заголовка и подробностей для обоих представлений карточки.
const cancellationTitle = /^(Об отмене судебного заседания|Судебное заседание отменено)\.?$/i;
const unclearAppointment = new Error("неполные или противоречивые сведения о заседании");

function isCancellation(title, details) {
    const heading = cancellationTitle.test(title);
    const mentionsCancellation = /(?:^Об отмене судебного заседания|Судебное заседание отменено)(?![а-яё])/i;
    if (![title, ...details].some(t => mentionsCancellation.test(t))) return false;
    // Нейтральный заголовок допускает отмену в подробностях. При расхождении
    // не закрепляем строку в истории, чтобы принять исправление с тем же ключом.
    if ((!heading && title !== "Судебное заседание") ||
        details.some(t => !/^Судебное заседание отменено\.?$/i.test(t))) {
        throw unclearAppointment;
    }
    return true;
}

// Учебный Chromium загружает этот код как часть сценария страницы.
if (typeof module !== "undefined") module.exports = {isCancellation, unclearAppointment};

"""Какое действие названо в отдельной фразе. Историю, просьбы и отказы не исполняем."""

from functools import cache
import re


HOUR = re.compile(
    r'(?<![\d./])[«"]?(\d{1,2})[»"]?\s*(?:ч(?:ас(?:а|ов)?)?\.?|[:.-])\s*'
    r'[«"]?(\d{2})[»"]?(?!\d|[./-]\d)'
)
CASE_NUMBER = re.compile(r"\b[аaд]\d*-\d+/\d{4}\b")
DISPUTE = re.compile(
    r"\b(?:заявлени\w*|жалоб\w*|спор\w*|иск[ау]?) "
    r"(?:(?:№|номер) *[\w./-]*\w|истца|ответчика|кредитора|должника|третьего лица|"
    r"(?:ооо|ао|ип|пао) [«\"]?[\w-]+)|\bпо (?:иному|другому) \w+|"
    r"\b(?:в рамках )?(?:(?:иного|другого) )?обособленн\w+ спор\w+(?: (?:№|номер) *[\w./-]*\w)?"
)
ACTION = {
    "назначить": "set", "отложить": "move", "перенести": "move",
    "изменить": "move", "отменить": "cancel", "объявить": "break", "объявлен": "break",
    "объявляется": "break", "объявляет": "break", "провести": "set",
}
OBJECTS = {"заседание", "слушание", "разбирательство", "рассмотрение"}
IGNORE = re.compile(
    r"\b(?:просит|просят|прошу|просил[аи]?|просим|просьб\w*|ходатайству(?:ет|ют|ем|ю|ешь|ете|я)|ходатайствовал[аи]?|"
    r"отказ\w*|отклон\w*|вправе|предлаг\w*|не\s+удовлетвор\w*)\b|"
    r"без\s+(?:удовлетворения|рассмотрения)|"
    r"\bне\s+(?:назнач|перен|отлож|отмен|объяв|измен|провести|продолж|известить)"
)


@cache
def vocabulary(dictionary):
    """Добавляем только словарные формы заданных лемм, без разбора имён и догадок."""
    actions = ACTION.copy()
    nouns = OBJECTS | {"заседания", "заседании", "заседанию", "разбирательству"}
    if dictionary:
        from pymorphy3 import MorphAnalyzer
        from pymorphy3.units import DictionaryAnalyzer

        morph = MorphAnalyzer(units=[DictionaryAnalyzer()], probability_estimator_cls=None)
        for lemma in OBJECTS | ACTION.keys():
            for parse in morph.parse(lemma):
                if parse.normal_form != lemma:
                    continue
                for form in parse.lexeme:
                    if form.tag.POS == "NOUN" and lemma in OBJECTS:
                        nouns.add(form.word)
                    elif form.tag.POS == "PRTS" and lemma in ACTION:
                        actions[form.word.replace("ё", "е")] = ACTION[lemma]
    return actions, nouns


def additional_forms(quote):
    """По каким группам слов отличается покрытие цитаты, без выдачи самих слов."""
    words = set(re.findall("[а-я]+", quote.lower().replace("ё", "е")))
    verbs, nouns = vocabulary(False)
    expanded_verbs, expanded_nouns = vocabulary(True)
    verb = bool(words & (expanded_verbs.keys() - verbs.keys()))
    noun = bool(words & (expanded_nouns - nouns))
    if verb:
        return "both" if noun else "participle"
    return "noun" if noun else "neither"


MINUTES = re.compile(
    r"^протокол(?:предварительного)?судебногозаседания|^протокольноеопределение"
)
REGISTER = re.compile(r"\bреестр перерывов,? объявленных\b")
RESUMED = re.compile(
    r"^(?:судебное )?(?:заседание|разбирательство) (?:по делу )?возобновится "
    r"в (?:судебном )?заседании\b"
)
ISSUED_SET = re.compile(
    r"\b(?:судом вынесено|суд (?:вынес|выносит)) протокольное определение "
    r"о назначении дела к судебному разбирательству на\b"
)
POST_NOTICE = re.compile(
    r"\b(?:судебное )?заседание,? состоявшееся [^;]{0,240}?\bотложено судом\b"
    r"(?: с учетом [^;]{1,120}?,)? на\b"
)
POST_PROTOCOL = re.compile(
    r"\b(?:заседание|разбирательство|слушание|рассмотрение дела) "
    r"(?:от \d{1,2} [а-я]+ \d{4} (?:года )?|от \d{1,2}[./-]\d{1,2}[./-]\d{4} )?"
    r"(?:по рассмотрению (?:искового заявления|иска|жалобы) "
    r"(?:(?!изготовление|исполнение|вынесение|оглашение|объявление)[^;]){1,720}? )?"
    r"отложено протокольным определением на\b"
)
PROTOCOL_NOTICE = re.compile(
    r"\b(?:предварительное )?судебное заседание (?:по делу (?:№ *)?[аaд]\d*-[\d/-]+ )?"
    r"протокольным определением отложено на\b"
)
SERVICE = re.compile(
    r"^(?:\d{1,2}[.)] *)?(?:[а-я-]+(?: [а-я-]+){0,4} суду (?:г\. )?[^,;:]{1,75} )?"
    r"известить лиц, участвующих в деле,? о назначении (?:предварительного )?судебного "
    r"заседания (?:по делу (?:№ *)?[аaд]\d*-[\d/-]+ )?на (?=[«“\"\d])"
)
FOOTNOTE = re.compile(
    r"(?<!\*)(\*+)\s*условием (?:для )?завершения предварительного "
    r"(?:судебного )?заседания и открытия (?:судебного )?заседания\b"
)

PROTOCOL = re.compile(
    r"\b(?:протокольное определение|определение \(протокольное\)|выписка из протокола|"
    r"(?:объявление|извещение|информация|уведомление|сообщение) "
    r"(?:о перерыве|об объявлении перерыва)|перерыв в заседании)\b"
)
ISSUED = re.compile(
    r"\b(?:судом (?:вынесено|объявлено)|суд (?:вынес|объявил|выносит)|"
    r"суд, совещаясь на месте, (?:на основании [^;]{1,360}? )?выносит) "
    r"(?:протокольное )?определение (?:об (отложении)(?=[.;]|$| "
    r"(?:предварительного )?(?:судебного )?(?:заседания|разбирательства|слушания|"
    r"дела|рассмотрения (?:дела|заявления|жалобы|иска))\b)|о (перерыве)\b)"
)
RECESS = re.compile(r"\b(?:объявлен|объявляется|объявляет|объявить) перерыв\b|\bперерыв объявлен\b")
AFTER = re.compile(
    r"\b(?:будет (?:продолжено|возобновлено)|продолжится|возобновится|"
    r"(?:продолжить|возобновить) (?:судебное )?(?:заседание|разбирательство|рассмотрение)|"
    r"после перерыва (?:продолжить|возобновить))\b"
)
PAST = re.compile(
    r"\b(?:ранее|прежде|был[оаи]?|уже)\b[^;]*?\b(?:объявлен\w*|отложен\w*|перенесен\w*)\b|"
    r"\b(?:объявлялся перерыв|перерыв был объявлен|после перерыва (?:суд|заседание продолжено))\b"
)
PERMISSION = re.compile(
    r"\bсуд вправе завершить предварительное (?:судебное )?заседание и открыть судебное заседание\b"
)
CONDITION = re.compile(
    PERMISSION.pattern + r"|\b(?:если|в (?:таком )?случае|при (?:условии|наличии|отсутствии|не ?явке|непоступлении|готовности|соблюдении условий))\b"
)
FIX = re.compile(r"\bисправить\b.{0,55}?\b(?:опечатк\w*|описку|ошибк\w*)\b")
WHEN = re.compile(
    r"\b(?:дат[аеуы]|врем(?:ени|я))(?: и (?:дат[аеуы]|врем(?:ени|я)))? "
    r"(?:проведения |начала |отложения |назначения )?(?:предварительного )?(?:судебного )?"
    r"(?:заседания|разбирательства|слушания)\b"
)
TYPO = re.compile(r"\b(?:опечатк\w*|описк\w*|ошибк\w*) в (?:указании )?")


EDITION = re.compile(
    r"\b(?:внести исправлени[ея]|определени[ея] о назначении (?:предварительного )?"
    r"(?:судебного )?заседания следует читать)\b"
)
INSTEAD = re.compile(r"\bвместо(?: слов)?\s*:?\s*$")
REVISION = re.compile(r"\b(?:следует )?читать(?: в следующей редакции)?\s*:? ")
DISPUTED_DATE = re.compile(r"\bдату определения\b.{0,160}?\bследует читать\b")
QUOTED_HEARING = re.compile(
    r"\b(?:назначить (?:судебное |предварительное )?(?:заседание|дело|разбирательство)|"
    r"(?:заседание|разбирательство) (?:[^;]{1,150} )?назначить)\b"
)


def different_subjects(text):
    return len(set(CASE_NUMBER.findall(text))) > 1 or len(set(DISPUTE.findall(text))) > 1


def revision_of_hearing(text):
    """Обе редакции должны содержать распоряжение о заседании."""
    left, sep, right = text.partition("вместо")
    if not sep:
        if "следует читать" not in text:
            return False
        right = text
    elif not (FIX.search(left) or "резолютивной части определения" in left or not left.strip()):
        return False
    if different_subjects(text):
        return False
    parts = REVISION.split(right, maxsplit=1)
    return len(parts) == 2 and all(QUOTED_HEARING.search(p) for p in parts)


def correction(text, context, replacement):
    if revision_of_hearing(text):
        return True
    if DISPUTED_DATE.search(text) and WHEN.search(context) and "опечатк" in context:
        return True
    if EDITION.search(text) and "редакции" in text:
        return bool(WHEN.search(text) or QUOTED_HEARING.search(text))
    fix = FIX.search(text)
    if not fix:
        return False
    # Номер дела и дата определения часто стоят между глаголом и исправляемым полем.
    subject = text[fix.end():].partition("вместо")[0]
    if WHEN.search(subject):
        return True
    if "вместо" not in text and not replacement:
        return False
    if re.search(r"\b(?:наименован|реквизит|сумм|дат|врем|адрес)", subject):
        return False
    return any(WHEN.match(context, m.end()) for m in TYPO.finditer(context))


OTHER_OBJECT = re.compile(
    r"\b(?:отменить|назначить|отложить|провести) (?:(?:ранее|вынесенное|судебн\w*) )*"
    r"(?:определение|постановление|решение|экспертизу|исполнение|приказ|проверку)\b|"
    r"\b(?:упрощенн\w* производств\w* без вызова|без (?:проведения )?(?:судебного )?заседания)\b|"
    r"\bпровести (?:сверку|экспертизу|осмотр|переговоры)\b|"
    r"\b(?:изготовление|исполнение|вынесение|оглашение|объявление) "
    r"(?:полного текста |резолютивной части )?(?:судебного )?"
    r"(?:решения|акта|постановления|определения) отложено\b"
)
CANCELLED_ACT = re.compile(
    r"\b(?:определение|постановление|решение|приказ)\b.{0,140}\b(?:отменен[оа]?|отменить)\b"
)
HEARING_ABOUT = re.compile(
    r"\b(?:заседание|разбирательство|слушание)\b.{0,80}\bпо (?:\w+ )?жалобе на (?:судебный )?$"
)
NEXT_HEARING = re.compile(
    r"\b(?:состоится|открыто|провести|назначить|назначается|начато рассмотрение|"
    r"будет рассмотрен[оа]?|может быть рассмотрено в судебном заседании|"
    r"(?:может быть |будет )?проведено|"
    r"рассмотрен[оа]? по существу|открыть судебное заседание)(?:\b|(?=\d))"
)
RECORD = re.compile(r"\bотложено на\b.{0,190}\bпротокольно\b")
POSTPONED = re.compile(
    r"\b(?:заседание|разбирательство|слушание|рассмотрение)\b.{0,820}?\bотложено на\b"
)
MERGED = re.compile(r"^рассмотрение объединенного дела состоится\b")
PLACEMENT = re.compile(
    r"^(?:после (?:перерыва|отложения) )?(?:судебное )?"
    r"(?:заседание|разбирательство|дело) (?:состоится|будет (?:продолжено|рассматриваться)) "
    r"(?:в |по адресу)"
)


def normalize(quote):
    return " ".join(quote.lower().replace("ё", "е").split())


def action(text, dictionary, protocol, context="", replacement=False, *, notice=False):
    actions, nouns = vocabulary(dictionary)
    words = re.findall("[а-я]+", text)
    # В названии предмета ходатайства отказ исходит от истца, не от суда.
    decision = text.replace("по ходатайству об отказе от иска", "по ходатайству")
    if PERMISSION.search(decision) and HOUR.search(decision):
        decision = PERMISSION.sub("суд", decision)
    if IGNORE.search(decision) or OTHER_OBJECT.search(text) or PAST.search(text):
        return None
    cancelled = CANCELLED_ACT.search(text)
    if cancelled and not HEARING_ABOUT.search(text[:cancelled.start()]):
        return None
    if "упрощенного производства" in text and not re.search(r"\b(?:заседани|слушани)", text):
        return None
    if CONDITION.search(text) and re.search(r"\b(?:заседани|разбирательств)", text):
        # У ссылки на закон тоже бывает дата. Она не назначает слушание.
        dated = re.sub(r"\b(?:закона|кодекса|постановления) от \d{1,2}[./-]\d{1,2}[./-]\d{4}", "", text)
        if NEXT_HEARING.search(text) and (HOUR.search(dated) or re.search(r"\d{4}", dated)):
            return "set"
    if "может" in words:
        return None
    issued = ISSUED.search(text)
    if issued:
        return "move" if issued[1] else "break"
    if notice and not re.search(r"\b(?:ранее|прежде|было)\b", text):
        if ISSUED_SET.search(text):
            return "set"
        if POST_NOTICE.search(text) or PROTOCOL_NOTICE.search(text):
            return "move"
    if context and SERVICE.match(text):
        return "set"
    if protocol and POST_PROTOCOL.search(text):
        return "move"
    if correction(text, context, replacement):
        return "move"
    if (protocol or RECORD.search(text)) and POSTPONED.search(text):
        return "move"
    if MERGED.match(text):
        return "set"
    if AFTER.search(text) and "после перерыва" in text:
        return "break"
    kinds = []
    for word in words:
        if word not in actions:
            continue
        if word not in ACTION and {"было", "были", "ранее", "прежде"}.intersection(words):
            continue
        if word == "изменить" and not re.search(r"\b(?:дату|время)\b", text):
            continue
        kind = actions[word]
        if kind == "break":
            if word == "объявляет" and not re.search(r"\bсуд объявляет\b", text):
                continue
            if "перерыв" not in words:
                continue
        elif not nouns.intersection(words) and not (
            word == "назначить" and re.search(r'\bназначить дело (?:на )?[«"]?\d', text)
        ):
            continue
        kinds.append(kind)
    if not kinds:
        return None
    if len(kinds) == 1:
        return kinds[0]
    if kinds == ["move", "set"] and " и назначить" in text:
        return "move"
    return "conflict"

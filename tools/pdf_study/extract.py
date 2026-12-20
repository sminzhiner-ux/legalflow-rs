"""Поддержка двух вариантов сравнения из исследования. Правила общие с приложением."""

import re

from language import vocabulary
from recognition import Finding, recognize

__all__ = ["Finding", "recognize", "additional_forms"]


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

"""Вымышленное письмо с одним определением для изолированной проверки."""
import base64
from pathlib import Path


def message(data):
    raw = Path("examples/eml/11.eml").read_text()
    start = raw.split("--sample-mixed\n", 1)[0]
    body = raw.split("--sample-alt\n", 1)[1].split("Скачать:", 1)[0]
    header = raw.rsplit("--sample-mixed\n", 1)[1].split("\n\n", 1)[0]
    pdf = header + "\n\n" + base64.encodebytes(data).decode() + "--sample-mixed--\n"
    return f"{start}--sample-mixed\n{body}Документ № a41\nВложение: Запрос.pdf\n--sample-mixed\n{pdf}"

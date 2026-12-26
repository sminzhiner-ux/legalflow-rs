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


if __name__ == "__main__":
    import sys
    from pdf_study.demo import demo

    # Только закрытый набор для одноразового IMAP без SMTP. Никаких
    # входящих писем, переданных путей к сообщениям или доменов.
    directory = Path(sys.argv[1])
    directory.mkdir()
    ordinary = "From: guard@arbitr.ru\nSubject: Д-011/2030\nContent-Type: text/plain\n\nPRIVATE-MARKER\n"
    samples = {"ordinary": ordinary, "move": message(demo(initial_eleven=True)),
               "orders": message(demo(deadlines=True, initial_eleven=True))}
    proof = "Authentication-Results: mx.study.invalid; dkim=pass header.d=arbitr.ru\n"
    for name, sample in samples.items():
        (directory / (name + ".eml")).write_bytes((proof + sample).replace("\n", "\r\n").encode())

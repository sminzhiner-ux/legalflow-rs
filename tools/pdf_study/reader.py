"""Извлечение страниц из байтов. Ни одна утилита не получает имя файла."""

import subprocess


def read_pdf(data: bytes) -> tuple[str, ...]:
    try:
        raw = subprocess.run(
            ["pdftotext", "-layout", "-enc", "UTF-8", "-", "-"],
            input=data, capture_output=True, check=True, timeout=20,
        ).stdout.decode()
    except (OSError, subprocess.SubprocessError, UnicodeError):
        return ()
    # Poppler завершает каждую страницу переводом формы. Пустые страницы сохраняем.
    pages = raw.removesuffix("\f").split("\f")
    if not all(page.strip() for page in pages):
        return ()
    return tuple(pages)

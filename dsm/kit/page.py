"""Один из трёх заранее известных ответов учебного КАД."""
from pathlib import Path
import shutil
import sys
from tempfile import NamedTemporaryFile

phase, variant = sys.argv[1:]
if phase not in ("initial", "published", "challenge"):
    raise ValueError
if phase == "published":
    if variant not in ("move", "orders"):
        raise ValueError
    path = Path("/pages/romashka11/a41")
    path.mkdir(parents=True)
    with (path / "move.pdf").open("xb") as out, Path("/control", variant + ".pdf").open("rb") as source:
        shutil.copyfileobj(source, out)
with NamedTemporaryFile(dir="/pages", delete=False) as page:
    page.write(Path("/control", phase + ".html").read_bytes())
Path(page.name).replace("/pages/romashka11.first.demo.html")

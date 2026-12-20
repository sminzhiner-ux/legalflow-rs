"""В журнал попадают только заранее выбранные счётчики, включая случай ошибки."""

from contextlib import redirect_stderr, redirect_stdout
from io import StringIO
from pathlib import Path
import sys
import unittest
from unittest.mock import patch

import study
from corpus import Copy
from test_example import pdf
from reader import read_pdf


class Privacy(unittest.TestCase):
    def test_untrusted_input_and_library_output(self):
        token = "НЕ-ПЕЧАТАТЬ"
        data = pdf("ОПРЕДЕЛИЛ:\nНазначить заседание на 30.01.2030 в 11:00, " + token + ".")
        doc = Copy(token, token, "digest", 1, read_pdf(data), ())

        def main(output):
            with patch.object(Path, "read_bytes", return_value=data):
                print(token)
                print(token, file=sys.stderr)
                study.compare("dev", [doc], Path("/not-used"), output)

        for task, status in ((main, 0), (ValueError(token), 1)):
            out = StringIO()
            with patch.object(study, "main", side_effect=task), redirect_stdout(out), redirect_stderr(out):
                self.assertEqual(study.run(), status)
            self.assertNotIn(token, out.getvalue())
            self.assertNotIn("30.01.2030", out.getvalue())
            if not status:
                self.assertIn("RESULT dev dictionary set", out.getvalue())

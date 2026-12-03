# SPDX-License-Identifier: GPL-3.0-or-later
import csv
import io
import subprocess
import unittest
from contextlib import redirect_stdout
from unittest.mock import patch

from report import classify_decoder_result, main


def result(stdout="", stderr="", returncode=0):
    return subprocess.CompletedProcess([], returncode, stdout, stderr)


class ReportTests(unittest.TestCase):
    def test_classifies_explicit_stage_results(self):
        decoded = "decoded=4 unknown=0\n"
        success = "ir=ok structure=ok\n"
        cases = [
            ("success", result(decoded + success), "decoded"),
            ("IR failure", result(decoded + "ir_error=unsupported\n"), "ir-failed"),
            (
                "structure failure",
                result(decoded + "ir=ok structure_error=unsupported\n"),
                "structure-failed",
            ),
            ("nonzero decode", result(stderr="decode error: bad word", returncode=1), "decode-failed"),
            ("nonzero with success", result(decoded + success, returncode=1), "decode-failed"),
            ("unknown with exit zero", result("decoded=4 unknown=1\n" + success), "invalid-report"),
            ("no decode count", result(success), "invalid-report"),
            ("no stage result", result(decoded), "invalid-report"),
            ("duplicate stage", result(decoded + success + success), "invalid-report"),
            (
                "conflicting stages",
                result(decoded + "ir_error=unsupported\n" + success),
                "invalid-report",
            ),
            (
                "contradictory decode stderr",
                result(decoded + success, stderr="decode error: bad word\n"),
                "invalid-report",
            ),
            (
                "contradictory IR stderr",
                result(decoded + success, stderr="ir_error=unsupported\n"),
                "invalid-report",
            ),
        ]
        for name, completed, expected in cases:
            with self.subTest(name=name):
                self.assertEqual(classify_decoder_result(completed), expected)

    def test_cli_reports_every_stream_and_fails_on_any_unsuccessful_case(self):
        with (
            patch("report.subprocess.run", side_effect=[
                result("decoded=1 unknown=0\nir=ok structure=ok\n"),
                result("decoded=1 unknown=0\nir_error=unsupported\n"),
                subprocess.TimeoutExpired("decode_raw", 60),
            ]) as run,
            redirect_stdout(io.StringIO()) as output,
        ):
            exit_code = main(["--decoder", "decode_raw", "ok.bin", "ir.bin", "timeout.bin"])

        self.assertEqual(exit_code, 1)
        self.assertEqual(run.call_count, 3)
        rows = list(csv.DictReader(io.StringIO(output.getvalue()), delimiter="\t"))
        self.assertEqual([row["case"] for row in rows], ["ok.bin", "ir.bin", "timeout.bin"])
        self.assertEqual([row["decode"] for row in rows], ["decoded", "ir-failed", "runner-error"])


if __name__ == "__main__":
    unittest.main()

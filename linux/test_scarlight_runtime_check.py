#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Offline CLI checks using temporary files; no Steam or Wine is invoked."""

import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


SCRIPT = Path(__file__).with_name("scarlight-runtime-check.py")


class RuntimeCheckTests(unittest.TestCase):
    def setUp(self):
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.directory = Path(scratch.name) / "runtime with spaces"
        self.directory.mkdir()
        self.runtime = self.directory / "vodka.exe"
        self.runtime.touch()

    def run_check(self, overrides=None, inherited="", runtime=None):
        cmd = [
            sys.executable, "-I", "-S", "-B", str(SCRIPT),
            "--runtime-exe", str(self.runtime if runtime is None else runtime),
        ]
        if overrides is not None:
            cmd.extend(["--dll-overrides", overrides])
        return subprocess.run(
            cmd, env={**os.environ, "WINEDLLOVERRIDES": inherited},
            capture_output=True, text=True, timeout=5, check=False,
        )

    def assert_missing_advisory(self, receipt):
        self.assertEqual(receipt.returncode, 0)
        self.assertIn("Warning:", receipt.stderr)
        self.assertIn("Wine prefix", receipt.stderr)
        self.assertIn("not a launch failure", receipt.stderr)

    def test_native_only_missing_is_advisory(self):
        self.assert_missing_advisory(self.run_check("d3dcompiler_47=n"))

    def test_grouped_native_name_and_inherited_value(self):
        self.assert_missing_advisory(
            self.run_check(inherited="foo=b;dxgi,D3DCompiler_47.DLL=native")
        )

    def test_present_filename_is_not_execution_or_validation(self):
        (self.directory / "D3DCompiler_47.DLL").touch()
        receipt = self.run_check("d3dcompiler_47=n")
        self.assertEqual(receipt.returncode, 0)
        self.assertIn("file found; loadability not checked", receipt.stdout)
        self.assertEqual(receipt.stderr, "")

    def test_same_named_directory_or_dangling_link_is_not_a_file(self):
        (self.directory / "d3dcompiler_47.dll").mkdir()
        (self.directory / "D3DCompiler_47.dll").symlink_to(self.directory / "not_here")
        self.assert_missing_advisory(self.run_check("d3dcompiler_47=n"))

    def test_builtin_fallback_and_last_occurrence_do_not_warn(self):
        for value in ("d3dcompiler_47=n,b", "d3dcompiler_47=n;d3dcompiler_47=b"):
            with self.subTest(value=value):
                receipt = self.run_check(value)
                self.assertEqual(receipt.returncode, 0)
                self.assertIn("DLL not checked", receipt.stdout)
                self.assertEqual(receipt.stderr, "")

    def test_explicit_value_wins_and_unrelated_override_does_not_warn(self):
        receipt = self.run_check("other=n", inherited="d3dcompiler_47=n")
        self.assertEqual(receipt.returncode, 0)
        self.assertIn("DLL not checked", receipt.stdout)
        self.assertEqual(receipt.stderr, "")

    def test_relative_or_missing_target_is_input_error(self):
        for value in ("runtime.exe", self.directory / "missing.exe"):
            with self.subTest(value=value):
                receipt = self.run_check("d3dcompiler_47=n", runtime=value)
                self.assertEqual(receipt.returncode, 2)
                self.assertIn("existing file by absolute Linux path", receipt.stderr)


if __name__ == "__main__":
    unittest.main()

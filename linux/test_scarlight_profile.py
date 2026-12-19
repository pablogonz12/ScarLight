# SPDX-License-Identifier: GPL-3.0-or-later
"""Black-box, offline tests. Only the Python profile generator is executed."""

import json
from pathlib import Path
import shlex
import subprocess
import sys
import unittest


SCRIPT = Path(__file__).with_name("scarlight-profile.py").resolve()


class ProfileTests(unittest.TestCase):
    def run_cli(self, *args):
        return subprocess.run(
            [sys.executable, "-I", "-S", "-B", str(SCRIPT), *args],
            env={"LARP_FRAME_GENERATION": "4x", "LARP_UPSCALER_SCALE": "0.25"},
            check=False, capture_output=True, text=True, timeout=5,
        )

    def assert_profile(self, args, name, reason, resolution, scale, fg, console):
        run = self.run_cli(*args)
        self.assertEqual(run.returncode, 0, run.stderr)
        self.assertEqual(run.stderr, "")
        self.assertEqual(json.loads(run.stdout), {
            "schema": 1,
            "upstream": "v0.8.1",
            "profile": name,
            "reason": reason,
            "env": {
                "LARP_RESOLUTION": resolution,
                "LARP_FRAME_RATE": "60",
                "LARP_UPSCALER": "fsr",
                "LARP_UPSCALER_SCALE": scale,
                "LARP_FRAME_GENERATOR": "fsr",
                "LARP_FRAME_GENERATION": fg,
            },
            "args": ["--console", console],
        })

    def test_auto_4k(self):
        self.assert_profile(
            ["--display", "3840x2160"], "4k", "output-mode",
            "3840x2160", "0.5", "off", "series-x",
        )

    def test_auto_qhd(self):
        self.assert_profile(
            ["--display", "2560x1440"], "1440p", "output-mode",
            "2560x1440", "0.75", "off", "series-s",
        )

    def test_no_display_data_uses_safe_profile(self):
        self.assert_profile(
            [], "safe", "no-output-mode", "1920x1080", "0.75", "off", "series-s",
        )

    def test_auto_checks_both_dimensions(self):
        for size in ("3840x1080", "1440x2560", "2560x1439"):
            with self.subTest(size=size):
                self.assert_profile(
                    ["--display", size], "safe", "output-below-1440p",
                    "1920x1080", "0.75", "off", "series-s",
                )
        self.assert_profile(
            ["--display", "3840x2159"], "1440p", "output-mode",
            "2560x1440", "0.75", "off", "series-s",
        )

    def test_explicit_profile_overrides_display(self):
        self.assert_profile(
            ["--display", "3840x2160", "--profile", "1440p"],
            "1440p", "explicit", "2560x1440", "0.75", "off", "series-s",
        )
        self.assert_profile(
            ["--display", "1920x1080", "--profile", "4k"],
            "4k", "explicit", "3840x2160", "0.5", "off", "series-x",
        )

    def test_explicit_frame_generation_override(self):
        self.assert_profile(
            ["--profile", "1440p", "--frame-generation", "off"],
            "1440p", "explicit", "2560x1440", "0.75", "off", "series-s",
        )

    def test_invalid_args_never_emit_configuration(self):
        for args in (
            ["--display", "0x0"],
            ["--display", "3840x2160; exit 0"],
            ["--display", "20000x2160"],
            ["--profile", "unknown"],
            ["--frame-generation", "4x"],
            ["--frame-generation", "2x"],
        ):
            with self.subTest(args=args):
                run = self.run_cli(*args)
                self.assertEqual(run.returncode, 2)
                self.assertEqual(run.stdout, "")

    def test_shell_output_has_only_expected_exports_and_comment(self):
        run = self.run_cli("--profile", "4k", "--format", "shell")
        self.assertEqual(run.returncode, 0, run.stderr)
        comment, *exports = run.stdout.splitlines()
        self.assertEqual(comment, "# VODKA v0.8.1 arguments: --console series-x")
        assignments = {}
        for line in exports:
            export, assignment = shlex.split(line)
            self.assertEqual(export, "export")
            key, value = assignment.split("=", 1)
            self.assertNotIn(key, assignments)
            assignments[key] = value
        self.assertEqual(assignments, json.loads(self.run_cli("--profile", "4k").stdout)["env"])


if __name__ == "__main__":
    unittest.main()

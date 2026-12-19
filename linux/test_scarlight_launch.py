# SPDX-License-Identifier: GPL-3.0-or-later
"""Offline CLI and exec tests: no Steam, Wine, real display, or game process."""

from contextlib import contextmanager
import json
from pathlib import Path
import runpy
import socket
import subprocess
import sys
import tempfile
import threading
import unittest


WRAPPER = Path(__file__).with_name("scarlight-launch.py").resolve()
CAPTURED = [
    "LARP_FRAME_GENERATION", "LARP_FRAME_GENERATOR", "LARP_FRAME_RATE",
    "LARP_LOG_FILE", "LARP_RESOLUTION", "LARP_UPSCALER", "LARP_UPSCALER_SCALE",
    "HOME", "XDG_DATA_HOME", "XDG_STATE_HOME", "XDG_CACHE_HOME", "STEAM_COMPAT_DATA_PATH",
    "LARP_DATA_DIR", "LARP_CACHE_DIR", "WINEDLLOVERRIDES", "VKD3D_CONFIG",
]
FAKE_RUNNER = """
import json
import os
import sys

print(json.dumps({
    "argv": sys.argv[1:],
    "cwd": os.getcwd(),
    "tiles_after_copies": os.environ.get("LARP_TILES_AFTER_COPIES"),
    "env": {key: os.environ.get(key) for key in CAPTURED},
}))
sys.exit(int(os.environ.get("MOCK_RC", "0")))
"""


class LauncherTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory(prefix="sl-test-")
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.logs = self.root / "private logs"
        self.runtime = self.root / "runtime"
        self.runtime.mkdir(mode=0o700)
        self.prefix = self.root / "compatdata"
        dos = self.prefix / "pfx/dosdevices"
        dos.mkdir(parents=True)
        (dos / "z:").symlink_to("/")
        self.runner = self.root / "fake Steam Runner.py"
        self.runner.write_text("CAPTURED = " + repr(CAPTURED) + "\n" + FAKE_RUNNER, encoding="utf-8")
        self.env = {
            "PATH": "/usr/bin:/bin",
            "XDG_RUNTIME_DIR": str(self.runtime),
            "HOME": str(self.root / "home"),
            "XDG_DATA_HOME": str(self.root / "xdg data"),
            "XDG_STATE_HOME": str(self.root / "xdg state"),
            "XDG_CACHE_HOME": str(self.root / "xdg cache"),
            "STEAM_COMPAT_DATA_PATH": str(self.prefix),
            "LARP_DATA_DIR": str(self.root / "data safe"),
            "LARP_CACHE_DIR": str(self.root / "cache safe"),
            "LARP_LOG_FILE": "already-used-shared-path",
            "LARP_FRAME_GENERATION": "4x",
            "LARP_FRAME_GENERATOR": "dlss",
            "LARP_UPSCALER_SCALE": "0.25",
            "LARP_RESOLUTION": "800x600",
            "LARP_FRAME_RATE": "30",
            "LARP_UPSCALER": "dlss",
            "WINEDLLOVERRIDES": "d3dcompiler_47=n,b",
            "VKD3D_CONFIG": "pipeline_library_app_cache",
        }
        self.prefix_argv = [
            sys.executable, "-I", "-S", "-B", str(self.runner),
            "steam fixture token", "--", r"Z:\Fake Install\vodka.exe", "run",
            "/path/to/authorized copy.exe",
        ]
        self.title_argv = ["--", "--console", "unrelated title option", "literal ; dollar $"]
        self.command = self.prefix_argv + [
            "--execute", "--console=series-s", "--stream-budget", "256",
        ] + self.title_argv

    def cli(self, options, *, env=None, command=()):
        all_args = [sys.executable, "-I", "-S", "-B", str(WRAPPER),
                    "--log-root", str(self.logs), *options]
        if command:
            all_args.extend(["--", *command])
        return subprocess.run(
            all_args, capture_output=True, text=True, timeout=8, cwd=self.root,
            env=self.env if env is None else env, check=False,
        )

    def preview(self, *args, env=None, command=()):
        run = self.cli(["--preview", *args], env=env, command=command)
        self.assertEqual(run.returncode, 0, run.stderr)
        self.assertEqual(run.stderr, "")
        self.assertFalse(self.logs.exists(), "preview created launch state")
        return json.loads(run.stdout)

    @contextmanager
    def niri(self, output):
        path = self.runtime / "niri.wayland-fixture.sock"
        response = json.dumps({"Ok": {"FocusedOutput": output}}).encode() + b"\n"
        requests = []
        errors = []
        with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as server:
            server.settimeout(4)
            server.bind(str(path))
            server.listen(1)

            def reply():
                try:
                    with server.accept()[0] as conn:
                        conn.settimeout(1)
                        with conn.makefile("rb") as stream:
                            requests.append(stream.readline(100))
                        conn.sendall(response)
                except OSError as error:
                    errors.append(error)

            worker = threading.Thread(target=reply, daemon=True)
            worker.start()
            try:
                yield {**self.env, "NIRI_SOCKET": str(path), "XDG_CURRENT_DESKTOP": "niri"}
                worker.join(timeout=5)
                self.assertFalse(worker.is_alive())
                self.assertEqual(errors, [])
                self.assertEqual(requests, [b'"FocusedOutput"\n'])
            finally:
                path.unlink()

    def test_scaled_niri_uses_current_physical_mode_not_logical_or_preferred(self):
        with self.niri({
            "current_mode": 1,
            "modes": [
                {"width": 2560, "height": 1440, "is_preferred": True},
                {"width": 3840, "height": 2160, "is_preferred": False},
            ],
            "logical": {"width": 2560, "height": 1440, "scale": 1.5},
        }) as env:
            plan = self.preview(env=env)
        self.assertEqual(plan["source"], "niri-focused-physical")
        self.assertEqual(plan["physical_mode"], "3840x2160")
        self.assertEqual(plan["profile"], "4k")
        self.assertEqual(plan["env"]["LARP_FRAME_GENERATION"], "off")

    def test_no_focused_output_cannot_award_any_physical_mode(self):
        with self.niri(None) as env:
            plan = self.preview(env=env)
        self.assertEqual(plan["source"], "physical-output-unknown")
        self.assertIsNone(plan["physical_mode"])
        self.assertEqual(plan["profile"], "safe")

    def test_ambiguous_ipc_sockets_never_choose_a_monitor(self):
        with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as one:
            with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as two:
                one.bind(str(self.runtime / "niri.wayland-a.sock"))
                two.bind(str(self.runtime / "niri.wayland-b.sock"))
                plan = self.preview(env={**self.env, "XDG_CURRENT_DESKTOP": "niri"})
        self.assertEqual(plan["source"], "physical-output-unknown")
        self.assertEqual(plan["env"]["LARP_RESOLUTION"], "1920x1080")
        self.assertEqual(plan["env"]["LARP_FRAME_GENERATION"], "off")

    def test_gamescope_virtual_mode_without_outer_target_falls_back(self):
        env = {**self.env, "WAYLAND_DISPLAY": "gamescope-fixture"}
        virtual = ["gamescope", "-w", "1920", "-h", "1080", "--", *self.command]
        # Both environment-based and argv-based recognition avoid host focus.
        for marker, inner in ((env, ()), (self.env, virtual)):
            with self.subTest(argv=bool(inner)):
                plan = self.preview(env=marker, command=inner)
                self.assertEqual(plan["source"], "gamescope-output-unverified")
                self.assertEqual(plan["profile"], "safe")
                self.assertEqual(plan["env"]["LARP_FRAME_GENERATION"], "off")

    def test_known_outer_target_and_override_in_gamescope(self):
        env = {**self.env, "XDG_SESSION_DESKTOP": "gamescope"}
        plan = self.preview("--target-mode", "2560x1440", env=env)
        self.assertEqual(plan["source"], "explicit-physical-target")
        self.assertEqual(plan["profile"], "1440p")
        self.assertEqual(plan["env"]["LARP_UPSCALER_SCALE"], "0.75")
        self.assertEqual(plan["env"]["LARP_FRAME_GENERATION"], "off")
        self.assertEqual(plan["args"], ["--console", "series-s"])
        plan = self.preview("--target-mode", "2560x1440", "--profile", "4k", env=env)
        self.assertEqual(plan["source"], "explicit-profile")
        self.assertEqual(plan["profile"], "4k")

    def checked_child(self, args, command, env=None, rc=0):
        before = set(self.logs.glob("*"))
        run = self.cli(args, env=env, command=command)
        self.assertEqual(run.returncode, rc, run.stderr)
        self.assertEqual(run.stdout, "")
        self.assertIn("ScarLight:", run.stderr)
        created = set(self.logs.glob("*")) - before
        self.assertEqual(len(created), 1)
        directory = created.pop()
        self.assertEqual(directory.stat().st_mode & 0o777, 0o700)
        report = json.loads((directory / "selection.json").read_text())
        record = json.loads((directory / "runner.log").read_text())
        return directory, report, record

    def test_three_launches_keep_commands_settings_paths_and_logs_separate(self):
        sessions = set()
        wine_logs = set()
        for profile, resolution, scale, fg, console in [
            ("4k", "3840x2160", "0.5", "off", "series-x"),
            ("1440p", "2560x1440", "0.75", "off", "series-s"),
            ("4k", "3840x2160", "0.5", "off", "series-x"),
        ]:
            with self.subTest(profile=profile):
                folder, receipt, record = self.checked_child(["--profile", profile], self.command)
                self.assertNotIn(folder, sessions)
                sessions.add(folder)
                self.assertEqual(receipt["profile"], profile)
                self.assertTrue(receipt["runtime_log_mapped"])
                self.assertEqual(record["argv"], self.prefix_argv[5:] + [
                    "--execute", "--stream-budget", "256", "--console", console,
                ] + self.title_argv)
                self.assertEqual(record["cwd"], str(self.root))
                env = record["env"]
                self.assertEqual(env["LARP_FRAME_RATE"], "60")
                self.assertEqual(env["LARP_FRAME_GENERATOR"], "fsr")
                self.assertEqual(env["LARP_UPSCALER"], "fsr")
                self.assertEqual(env["LARP_RESOLUTION"], resolution)
                self.assertEqual(env["LARP_UPSCALER_SCALE"], scale)
                self.assertEqual(env["LARP_FRAME_GENERATION"], fg)
                self.assertEqual(env["LARP_LOG_FILE"], "Z:" + str(folder / "vodka.log").replace("/", "\\"))
                self.assertNotIn(env["LARP_LOG_FILE"], wine_logs)
                wine_logs.add(env["LARP_LOG_FILE"])
                for key in CAPTURED[7:]:
                    self.assertEqual(env[key], self.env[key], key)
        self.assertEqual(len(sessions), 3)
        self.assertEqual(len(wine_logs), 3)
        self.assertEqual(self.env["LARP_FRAME_GENERATION"], "4x")
        self.assertEqual(set(self.prefix.rglob("*")), {
            self.prefix / "pfx", self.prefix / "pfx/dosdevices", self.prefix / "pfx/dosdevices/z:",
        })
        for key in ("HOME", "XDG_DATA_HOME", "XDG_STATE_HOME", "XDG_CACHE_HOME", "LARP_DATA_DIR", "LARP_CACHE_DIR"):
            self.assertFalse(Path(self.env[key]).exists(), key)

    def test_played_4k_policy_is_scoped_and_transmitted_to_child(self):
        flag = "--tested-4k-policy"
        key = "LARP_TILES_AFTER_COPIES"
        opts = ["--profile", "4k", "--target-mode", "3840x2160", flag]
        for opt in (["--profile", "4k"], ["--target-mode", "2560x1440"],
                    ["--profile", "safe", "--target-mode", "3840x2160"]):
            self.assertNotIn(key, self.preview(*opt, flag)["env"])
        _, plan, child = self.checked_child(opts, self.command)
        self.assertEqual((plan["env"][key], child["tiles_after_copies"]), ("0", "0"))
        for opt, env in ((["--frame-generation", "2x"], self.env),
                         (["--radv-sparse-maps", "ordered"], self.env),
                         ([], {**self.env, key: "1"})):
            with self.subTest(extra=opt, inherited=key in env):
                self.assertEqual(self.cli([*opts, *opt], env=env, command=self.command).returncode, 2)

    def test_sparse_trial_only_changes_the_sparse_ordering_env(self):
        key = "LARP_TILES_AFTER_COPIES"
        normal = self.preview("--profile", "4k")
        control, candidate = [self.checked_child(
            ["--profile", "4k", "--radv-sparse-maps", arm], self.command
        ) for arm in ("ordered", "relaxed")]
        for (_, receipt, record), value in ((control, "1"), (candidate, "0")):
            self.assertEqual(receipt["env"], {**normal["env"], key: value})
            self.assertEqual(record["tiles_after_copies"], value)
            self.assertEqual(record["cwd"], str(self.root))
        self.assertEqual(control[2]["argv"], candidate[2]["argv"])
        for key in CAPTURED:
            if key != "LARP_LOG_FILE":
                self.assertEqual(control[2]["env"][key], candidate[2]["env"][key], key)

    def test_no_trial_leaves_an_absent_or_inherited_setting_alone(self):
        key = "LARP_TILES_AFTER_COPIES"
        for value in (None, "0", "1", ""):
            with self.subTest(value=value):
                env = self.env if value is None else {**self.env, key: value}
                _, receipt, record = self.checked_child(["--profile", "4k"], self.command, env)
                self.assertNotIn(key, receipt["env"])
                self.assertEqual(record["tiles_after_copies"], value)

    def test_sparse_trial_rejects_conflicts_before_launch(self):
        opts = ["--radv-sparse-maps", "relaxed"]
        for options, env in (
            (["--profile", "4k", *opts], {**self.env, "LARP_TILES_AFTER_COPIES": "1"}),
            (["--profile", "4k", *opts], {**self.env, "LARP_TILES_AFTER_COPIES": ""}),
            (["--profile", "1440p", *opts], self.env),
            (["--profile", "4k", "--frame-generation", "2x", *opts], self.env),
            (["--profile", "4k", "--radv-sparse-maps", "ordered", *opts], self.env),
            (["--profile", "4k", "--radv-sparse-maps", "auto"], self.env),
        ):
            with self.subTest(options=options, inherited=env.get("LARP_TILES_AFTER_COPIES")):
                result = self.cli(options, env=env, command=self.command)
                self.assertEqual(result.returncode, 2, result.stderr)
                self.assertFalse(self.logs.exists())
        select = runpy.run_path(str(WRAPPER))["sparse_maps_plan"]
        wrong_pin = {**self.preview("--profile", "4k"), "upstream": "v0.7.6"}
        with self.assertRaisesRegex(ValueError, "v0.8.1"):
            select(wrong_pin, ["relaxed"], {})

    def test_missing_proton_mapping_disables_shared_runtime_log_and_propagates_child_exit(self):
        env = {**self.env, "STEAM_COMPAT_DATA_PATH": str(self.root / "new-prefix"), "MOCK_RC": "23"}
        _, receipt, record = self.checked_child(["--profile", "safe"], self.command, env=env, rc=23)
        self.assertFalse(receipt["runtime_log_mapped"])
        self.assertEqual(record["env"]["LARP_LOG_FILE"], "")
        self.assertFalse(Path(env["STEAM_COMPAT_DATA_PATH"]).exists())

    def test_preview_with_command_does_not_run_child_or_create_state(self):
        self.assertEqual(self.preview("--profile", "1440p", command=self.command)["profile"], "1440p")

    def test_invalid_or_ambiguous_commands_do_not_start_or_create_state(self):
        for command in [
            ["unrelated.exe", "run", "fixture", "--execute"],
            self.prefix_argv + ["--console", "series-s"],
            self.prefix_argv + ["--execute", "--console=series-s", "--console", "series-s"],
            self.prefix_argv + ["--execute", "--console"],
            self.prefix_argv + ["--execute", "--", "vodka.exe", "run"],
        ]:
            with self.subTest(argv=command):
                run = self.cli(["--profile", "4k"], command=command)
                self.assertEqual(run.returncode, 2, run.stderr)
                self.assertFalse(self.logs.exists())
                self.assertEqual(run.stdout, "")


if __name__ == "__main__":
    unittest.main()

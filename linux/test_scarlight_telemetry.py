# SPDX-License-Identifier: GPL-3.0-or-later
"""Temporary fixtures only: no real sensor, runtime, Steam or display access."""
import csv
import importlib.util
import os
from pathlib import Path
import stat
import tempfile
import unittest


SPEC = importlib.util.spec_from_file_location(
    "telemetry", Path(__file__).with_name("scarlight-telemetry.py")
)
T = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(T)
BDF = "0000:03:00.0"
NS = T.NS


class Clock:
    def __init__(self):
        self.wall = 1_800_000_000 * NS
        self.mono = 10 * NS
        self.after_sleep = lambda: None

    def time_ns(self):
        return self.wall

    def monotonic_ns(self):
        return self.mono

    def sleep(self, seconds):
        self.wall += round(seconds * NS)
        self.mono += round(seconds * NS)
        self.after_sleep()


class CaptureTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.run = self.root / "4k-trial"
        self.run.mkdir()
        self.out = self.run / "telemetry"
        self.clock = Clock()
        self.log = self.run / "scarlight.log"
        self.log.write_text("fixture, not an installed runtime\n")
        os.utime(self.log, ns=(self.clock.wall, self.clock.wall))
        self.sysfs = self.root / "fake-pci"
        self.device = self.sysfs / BDF
        self.hw = self.device / "hwmon/hwmon17"
        self.hw.mkdir(parents=True)
        (self.hw / "name").write_text("amdgpu\n")
        (self.device / "vendor").write_text("0x1002\n")
        self.cap = self.hw / "power1_cap"
        self.cap.write_text("250000000\n")
        self.avg = self.hw / "power1_average"
        self.avg.write_text("200000000\n")
        self.busy = self.device / "gpu_busy_percent"
        self.busy.write_text("90\n")

    def capture(self, duration=4):
        return T.capture(self.run, BDF, duration, pci_root=self.sysfs, clock=self.clock)

    def rows(self):
        with (self.out / "gpu.csv").open(newline="", encoding="utf-8") as file:
            return list(csv.DictReader(file))

    def test_complete_run_writes_only_private_output(self):
        before = {p: p.read_bytes() for p in self.root.rglob("*") if p.is_file()}
        state = self.capture()
        self.assertEqual((state["status"], state["samples"], state["paired_samples"]), ("complete", 3, 3))
        self.assertEqual(state, T.status(self.run, clock=self.clock))
        self.assertEqual([row["monotonic_ns"] for row in self.rows()],
                         [str(x * NS) for x in (10, 12, 14)])
        self.assertEqual(self.rows()[0]["utc"], T.utc_stamp(1_800_000_000 * NS))
        after = {p: p.read_bytes() for p in self.root.rglob("*") if p.is_file()}
        self.assertEqual({p: after[p] for p in before}, before)
        self.assertEqual(after.keys() - before.keys(), {self.out / "state.json", self.out / "gpu.csv"})
        self.assertEqual(stat.S_IMODE(self.out.stat().st_mode), 0o700)
        for file in ("state.json", "gpu.csv"):
            self.assertEqual(stat.S_IMODE((self.out / file).stat().st_mode), 0o600)

    def test_running_then_stale_without_rewriting_snapshot(self):
        class ObserverLost(BaseException):
            pass

        def observe():
            self.assertEqual(T.status(self.run, clock=self.clock)["status"], "recording")
            raise ObserverLost

        self.clock.after_sleep = observe
        with self.assertRaises(ObserverLost):
            self.capture()
        file = self.out / "state.json"
        contents = file.read_bytes()
        self.clock.after_sleep = lambda: None
        self.clock.sleep(7)
        observed = T.status(self.run, clock=self.clock)
        self.assertEqual((observed["status"], observed["reason"], observed["samples"]),
                         ("partial", "stale_capture", 1))
        self.assertEqual(file.read_bytes(), contents)

    def test_one_capture_per_run(self):
        attempts = 0

        def lock_test():
            nonlocal attempts
            attempts += 1
            with self.assertRaises(FileExistsError):
                self.capture()

        self.clock.after_sleep = lock_test
        self.assertEqual(self.capture()["samples"], 3)
        self.assertEqual(attempts, 2)

    def test_symlink_output_is_not_followed(self):
        outside = self.root / "untouched"
        outside.mkdir()
        self.out.symlink_to(outside, target_is_directory=True)
        with self.assertRaises(FileExistsError):
            self.capture()
        self.assertFalse(list(outside.iterdir()))

    def test_changed_power_cap_is_not_appended(self):
        self.clock.after_sleep = lambda: self.cap.write_text("251000000\n")
        state = self.capture()
        self.assertEqual((state["status"], state["reason"], state["observed_changed_cap_uw"]),
                         ("partial", "power_cap_changed", 251000000))
        self.assertEqual([row["power1_cap_uw"] for row in self.rows()], ["250000000"])

    def test_clock_jump_stops_before_mismatched_row(self):
        def jump():
            self.clock.wall += 5 * NS

        self.clock.after_sleep = jump
        state = self.capture()
        self.assertEqual((state["reason"], state["samples"]), ("clock_discontinuity", 1))

    def test_scheduler_gap_is_not_filled_by_fake_samples(self):
        def delay():
            self.clock.wall += 2 * NS
            self.clock.mono += 2 * NS

        self.clock.after_sleep = delay
        state = self.capture()
        self.assertEqual((state["reason"], state["samples"]), ("sample_gap", 1))

    def test_missing_metric_does_not_replace_valid_zero(self):
        self.avg.write_text("0\n")
        self.busy.write_text("0\n")
        self.clock.after_sleep = lambda: self.avg.unlink(missing_ok=True)
        state = self.capture()
        self.assertEqual((state["status"], state["reason"], state["paired_samples"]),
                         ("partial", "missing_metrics", 1))
        self.assertEqual([row["power1_average_uw"] for row in self.rows()], ["0", "", ""])
        self.assertEqual([row["gpu_busy_pct"] for row in self.rows()], ["0", "0", "0"])

    def test_missing_cap_records_no_unverifiable_samples(self):
        self.cap.unlink()
        state = self.capture()
        self.assertEqual((state["status"], state["reason"], state["samples"]),
                         ("unavailable", "power_cap_unavailable", 0))
        self.assertEqual(self.rows(), [])

    def test_ctrl_c_preserves_committed_sample(self):
        def interrupt():
            raise KeyboardInterrupt

        self.clock.after_sleep = interrupt
        state = self.capture()
        self.assertEqual((state["status"], state["reason"], state["samples"]),
                         ("partial", "interrupted", 1))

    def test_missing_or_unlogged_run_is_not_started(self):
        self.log.unlink()
        self.assertEqual(T.status(self.run, clock=self.clock)["reason"], "not_started")
        with self.assertRaises(ValueError):
            self.capture()
        self.assertFalse(self.out.exists())

    def test_game_log_stops_growing(self):
        state = self.capture(duration=30)
        self.assertEqual((state["status"], state["reason"]), ("partial", "runtime_log_idle"))
        self.assertEqual(state["samples"], 13)


if __name__ == "__main__":
    unittest.main()

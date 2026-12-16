# SPDX-License-Identifier: GPL-3.0-or-later
"""Offline tests using invented log lines, with no Steam, runtime or game."""

from contextlib import redirect_stdout
from datetime import datetime, timedelta, timezone
from importlib.util import module_from_spec, spec_from_file_location
from io import StringIO
import json
from pathlib import Path
from statistics import mean
import sys
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch


PATH = Path(__file__).with_name("scarlight-present-summary.py")
SPEC = spec_from_file_location("present_summary", PATH)
TOOL = module_from_spec(SPEC)
SPEC.loader.exec_module(TOOL)
BASE = datetime(2030, 1, 2, 12, 0, 0, tzinfo=timezone.utc)


def line(time, body, newline=True):
    return f"{time.isoformat()}  INFO larp_gpu::host: {body}" + ("\n" if newline else "")


def present(end, frames=300, us=5_000_000, p95=17.8, longest=31.0):
    return line(end, f"times between presents over {frames} frames: shortest 10.1 ms, "
                f"median 16.7, 95th percentile {p95}, 99th 22.0, longest {longest}; "
                f"change from one to the next: median 0.1 ms, 95th percentile 1.0, "
                f"largest 5.0; total interval {us} us")


def host(end, fps=60.0, draws=3400, lag_us=10):
    return line(end + timedelta(microseconds=lag_us),
                f"{fps} fps, 16.7 ms/frame (2.1 ms preparing: copies 0.0 ms 0.9 MB; "
                f"0.0 ms on the GPU; 0.0 ms copying back 0.0 MB), {draws} draws/frame; "
                "dropped per frame: 0 without a host pipeline (0 being made), 0 indirect executions")


class PresentSummary(unittest.TestCase):
    def report(self, lines, **kwargs):
        return TOOL.summarize(lines, include_windows=True, **kwargs)

    def test_present_count_and_host_sample_are_different_metrics(self):
        t1 = BASE + timedelta(microseconds=5_042_487)
        t2 = t1 + timedelta(seconds=7)
        t3 = t2 + timedelta(seconds=6)
        result = self.report([
            present(t1, 278, 5_042_487, p95=20.1), host(t1, 60.3),
            present(t2, 294, 5_042_138, p95=19.8), host(t2, 52.5),
            present(t3, 225, 5_350_644, p95=17.9, longest=1499.2), host(t3, 60.0),
        ])
        rows = result["windows"]
        self.assertAlmostEqual(rows[0]["window_fps"], 278_000_000 / 5_042_487)
        self.assertEqual(rows[0]["host_sample_fps"], 60.3)
        self.assertGreater(rows[1]["window_fps"], 58.3)
        self.assertEqual(rows[1]["host_sample_fps"], 52.5)
        self.assertAlmostEqual(rows[2]["window_fps"], 42.0510133, places=5)
        self.assertEqual(rows[2]["host_sample_fps"], 60.0)
        summary = result["summary"]
        self.assertEqual(summary["covered_interval_us"], 15_435_269)
        self.assertAlmostEqual(summary["weighted_window_fps"], 797_000_000 / 15_435_269)
        self.assertNotAlmostEqual(summary["weighted_window_fps"],
                                  mean(row["window_fps"] for row in rows), places=3)
        self.assertEqual(summary["median_of_window_p95_ms"], 19.8)
        self.assertEqual(summary["longest_present_gap_ms"], 1499.2)
        self.assertNotIn("p95_ms", summary)
        self.assertNotIn("global_p95_ms", summary)

    def test_missing_and_misaligned_samples_do_not_award_draws(self):
        t1 = BASE + timedelta(seconds=5)
        t2 = t1 + timedelta(seconds=5)
        t3 = t2 + timedelta(seconds=5)
        result = self.report([present(t1), present(t2), host(t2, lag_us=150_000),
                              present(t3), host(t3, lag_us=-10)], min_draws=1000)
        self.assertEqual(result["complete_windows_in_bounds"], 3)
        self.assertEqual(result["windows_without_aligned_host"], 3)
        self.assertEqual(result["draw_classes"]["unknown"], 3)
        self.assertEqual(result["input_issues"]["misaligned_host_records"], 2)
        self.assertIsNone(result["summary"])
        self.assertEqual(result["status"], "no_data")
        self.assertTrue(all(row["host_sample_fps"] is None for row in result["windows"]))

    def test_truncated_host_never_becomes_a_sample(self):
        t1 = BASE + timedelta(seconds=5)
        t2 = t1 + timedelta(seconds=5)
        result = self.report([present(t1), host(t1).split("dropped per frame")[0] + "\n",
                              present(t2), host(t2).rstrip("\n")])
        self.assertEqual(result["input_issues"]["invalid_host_records"], 2)
        self.assertEqual(result["windows_without_aligned_host"], 2)
        # Present lines remain valid for an unfiltered count.
        self.assertEqual(result["summary"]["covered_interval_us"], 10_000_000)
        self.assertEqual(result["summary"]["weighted_window_fps"], 60.0)

    def test_invalid_present_report_breaks_pairing_and_partial_final_is_excluded(self):
        t1 = BASE + timedelta(seconds=5)
        t2 = t1 + timedelta(seconds=5)
        t3 = t2 + timedelta(seconds=5)
        result = self.report([present(t1), line(t1 + timedelta(microseconds=1),
                              "times between presents over 300 frames:"),
                              host(t1, lag_us=15), present(t2, us=0), host(t2),
                              present(t3).rstrip("\n")])
        self.assertEqual(result["input_issues"]["invalid_present_records"], 3)
        self.assertEqual(result["input_issues"]["unpaired_host_records"], 2)
        self.assertEqual(result["complete_windows_in_bounds"], 1)
        self.assertIsNone(result["windows"][0]["host_sample_fps"])

    def test_draw_threshold_is_a_proxy_and_unmatched_is_unknown(self):
        t1 = BASE + timedelta(seconds=5)
        t2 = t1 + timedelta(seconds=5)
        t3 = t2 + timedelta(seconds=5)
        result = self.report([present(t1, 200), host(t1, draws=999),
                              present(t2, 230), host(t2, draws=1000),
                              present(t3, 300)], min_draws=1000)
        self.assertEqual(result["draw_classes"], dict(
            unfiltered=0, at_or_above_min=1, below_min=1, unknown=1))
        self.assertEqual(result["summary"]["weighted_window_fps"], 46.0)

    def test_duplicate_overlap_and_ordering_do_not_inflate_coverage(self):
        t1 = BASE + timedelta(seconds=5)
        t2 = t1 + timedelta(seconds=5)
        result = self.report([present(t1), host(t1), present(t1), host(t1),
                              present(t2 - timedelta(milliseconds=10)),
                              present(t1 - timedelta(seconds=1)), present(t2)])
        self.assertEqual(result["input_issues"]["duplicate_overlapping_or_out_of_order_windows"], 3)
        self.assertEqual(result["summary"]["presents"], 600)
        self.assertEqual(result["summary"]["covered_interval_us"], 10_000_000)

    def test_small_wall_timestamp_jitter_is_reported(self):
        t1 = BASE + timedelta(seconds=5)
        t2 = t1 + timedelta(seconds=5, microseconds=-500)
        result = self.report([present(t1), present(t2)])
        self.assertEqual(result["input_issues"]["accepted_wall_clock_slop_windows"], 1)
        self.assertEqual(result["summary"]["windows"], 2)

    def test_only_complete_windows_inside_utc_range_contribute(self):
        t1 = BASE + timedelta(seconds=5)
        t2 = t1 + timedelta(seconds=5)
        t3 = t2 + timedelta(seconds=5)
        start = TOOL.parse_utc("2030-01-02T13:00:05+01:00")
        end = TOOL.parse_utc("2030-01-02T12:00:12Z")
        result = self.report([present(t1), present(t2, 250), present(t3)],
                             start=start, end=end)
        self.assertEqual(result["input_issues"]["outside_utc_bounds_windows"], 2)
        self.assertEqual(result["summary"]["first_start_utc"], "2030-01-02T12:00:05Z")
        self.assertEqual(result["summary"]["last_end_utc"], "2030-01-02T12:00:10Z")
        self.assertEqual(result["summary"]["weighted_window_fps"], 50.0)
        with self.assertRaises(ValueError):
            TOOL.parse_utc("2030-01-02T12:00:05")
        with self.assertRaises(ValueError):
            self.report([], start=end, end=start)

    def cli(self, path, *options):
        with patch.object(sys, "argv", [str(PATH), str(path), *options]), redirect_stdout(StringIO()) as output:
            code = TOOL.main()
        return code, json.loads(output.getvalue())

    def test_cli_snapshot_does_not_consume_a_live_append(self):
        t1 = BASE + timedelta(seconds=5)
        t2 = t1 + timedelta(seconds=5)
        with TemporaryDirectory() as root:
            log = Path(root) / "host.log"
            log.write_text(present(t1) + host(t1), encoding="utf-8")
            parse = TOOL.summarize

            def append_after_snapshot(lines, *args, **kwargs):
                with log.open("a", encoding="utf-8") as writer:
                    writer.write(present(t2) + host(t2))
                return parse(lines, *args, **kwargs)

            with patch.object(TOOL, "summarize", append_after_snapshot):
                code, result = self.cli(log)
            self.assertEqual(code, 0)
            self.assertEqual(result["summary"]["windows"], 1)
            code, result = self.cli(log)
            self.assertEqual(code, 0)
            self.assertEqual(result["summary"]["windows"], 2)

    def test_cli_partial_boundary_is_visible_and_retry_can_pair(self):
        t1 = BASE + timedelta(seconds=5)
        timing = host(t1)
        split_at = timing.index(" fps")
        with TemporaryDirectory() as root:
            log = Path(root) / "host.log"
            log.write_text(present(t1) + timing[:split_at], encoding="utf-8")
            code, result = self.cli(log, "--min-draws", "1000")
            self.assertEqual(code, 1)
            self.assertEqual(result["status"], "no_data")
            self.assertEqual(result["input_issues"]["incomplete_final_lines"], 1)
            self.assertEqual(result["draw_classes"]["unknown"], 1)
            with log.open("a", encoding="utf-8") as writer:
                writer.write(timing[split_at:])
            code, result = self.cli(log, "--min-draws", "1000")
            self.assertEqual(code, 0)
            self.assertEqual(result["input_issues"]["incomplete_final_lines"], 0)

    def test_open_snapshot_stays_on_old_inode_after_rotation(self):
        t1 = BASE + timedelta(seconds=5)
        t2 = t1 + timedelta(seconds=5)
        with TemporaryDirectory() as root:
            log = Path(root) / "host.log"
            log.write_text(present(t1) + host(t1), encoding="utf-8")
            with log.open("rb") as stream:
                snapshot = TOOL.snapshot_lines(stream)
                log.rename(log.with_name("old.log"))
                log.write_text(present(t2) + host(t2), encoding="utf-8")
                result = self.report(snapshot)
            self.assertEqual(result["summary"]["last_end_utc"], TOOL.utc_text(t1))
            _, result = self.cli(log)
            self.assertEqual(result["summary"]["last_end_utc"], TOOL.utc_text(t2))

    def test_snapshot_rejects_detectable_truncation(self):
        with TemporaryDirectory() as root:
            log = Path(root) / "host.log"
            log.write_text(present(BASE) + host(BASE), encoding="utf-8")
            with log.open("rb") as stream:
                snapshot = TOOL.snapshot_lines(stream)
                log.write_text("", encoding="utf-8")
                with self.assertRaisesRegex(OSError, "truncated"):
                    self.report(snapshot)

    def test_cli_empty_file_keeps_no_data_exit_and_no_truncation(self):
        with TemporaryDirectory() as root:
            log = Path(root) / "host.log"
            log.write_bytes(b"")
            code, result = self.cli(log)
        self.assertEqual(code, 1)
        self.assertEqual(result["status"], "no_data")
        self.assertIsNone(result["summary"])
        self.assertEqual(result["input_issues"]["incomplete_final_lines"], 0)

    def test_empty_is_not_a_zero_fps_measurement(self):
        result = self.report(["unrelated log line\n"])
        self.assertEqual(result["status"], "no_data")
        self.assertIsNone(result["summary"])
        self.assertEqual(result["windows"], [])


if __name__ == "__main__":
    unittest.main()

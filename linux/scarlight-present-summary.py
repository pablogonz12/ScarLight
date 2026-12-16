#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Read ScarLight/VODKA host timing logs without launching or changing anything."""

import argparse
from datetime import datetime, timedelta, timezone
import json
import os
from math import isfinite
from pathlib import Path
import re
import stat
from statistics import median
from typing import NamedTuple, Optional


NUMBER = r"[0-9]+(?:\.[0-9]+)?"
RECORD = re.compile(r"(\S+)\s+INFO\s+larp_gpu::host:\s+(.*)")
PRESENT = re.compile(
    rf"times between presents over ([0-9]{{1,20}}) frames: "
    rf"shortest {NUMBER} ms, median {NUMBER}, 95th percentile ({NUMBER}), "
    rf"99th {NUMBER}, longest ({NUMBER}); change from one to the next: "
    rf"median {NUMBER} ms, 95th percentile {NUMBER}, largest {NUMBER}; "
    r"total interval ([0-9]{1,20}) us"
)
HOST = re.compile(
    rf"({NUMBER}) fps, {NUMBER} ms/frame \(.*\), ([0-9]{{1,20}}) draws/frame; "
    r"dropped per frame: [0-9]+ without a host pipeline "
    r"\([0-9]+ being made\), [0-9]+ indirect executions"
)
HOST_START = re.compile(rf"{NUMBER} fps\b")
HOST_LAG = timedelta(milliseconds=100)
# Duration uses a monotonic timer; emission uses a separate wall clock.
WALL_CLOCK_SLOP = timedelta(milliseconds=1)


def parse_utc(value):
    """Require an explicit timezone and normalize to UTC (including Python 3.8)."""
    try:
        if value.endswith("Z"):
            value = value[:-1] + "+00:00"
        stamp = datetime.fromisoformat(value)
        if stamp.tzinfo is None:
            raise ValueError
        return stamp.astimezone(timezone.utc)
    except (ValueError, OverflowError) as error:
        raise ValueError("use an ISO 8601 timestamp with an explicit UTC offset") from error


def utc_text(stamp):
    return stamp.isoformat().replace("+00:00", "Z")


class HostSample(NamedTuple):
    time: datetime
    fps: float
    draws: int


class Window(NamedTuple):
    start: datetime
    end: datetime
    presents: int
    interval_us: int
    p95_ms: float
    longest_ms: float
    host: Optional[HostSample] = None

    @property
    def fps(self):
        return self.presents * 1_000_000 / self.interval_us


def read_window(stamp_text, message):
    record = PRESENT.fullmatch(message)
    if not record:
        raise ValueError("incomplete present report")
    count, p95, longest, duration = record.groups()
    count, p95, longest, duration = int(count), float(p95), float(longest), int(duration)
    if not (count > 0 and duration > 0 and isfinite(longest) and 0 <= p95 <= longest):
        raise ValueError("invalid present report")
    end = parse_utc(stamp_text)
    return Window(end - timedelta(microseconds=duration), end, count, duration, p95, longest)


def read_host(stamp_text, message):
    record = HOST.fullmatch(message)
    if not record or not isfinite(float(record[1])):
        raise ValueError("incomplete host sample")
    return HostSample(parse_utc(stamp_text), float(record[1]), int(record[2]))


def draw_class(window, min_draws):
    if min_draws is None:
        return "unfiltered"
    if window.host is None:
        return "unknown"
    return "at_or_above_min" if window.host.draws >= min_draws else "below_min"


def window_report(window, min_draws):
    return {
        "start_utc": utc_text(window.start),
        "end_utc": utc_text(window.end),
        "presents": window.presents,
        "interval_us": window.interval_us,
        "window_fps": window.fps,
        "window_p95_ms": window.p95_ms,
        "longest_present_gap_ms": window.longest_ms,
        "host_sample_utc": utc_text(window.host.time) if window.host else None,
        "host_sample_fps": window.host.fps if window.host else None,
        "host_sample_draws_per_frame": window.host.draws if window.host else None,
        "draw_class": draw_class(window, min_draws),
    }


def summarize(lines, start=None, end=None, min_draws=None, *, include_windows=False):
    """Select complete timing windows, optionally using aligned draws as a proxy."""
    if start is not None and end is not None and start >= end:
        raise ValueError("start must precede end")
    if min_draws is not None and min_draws < 0:
        raise ValueError("min draws must be non-negative")
    pending, last_end = None, None
    windows = []
    issues = dict.fromkeys((
        "incomplete_final_lines", "invalid_present_records", "invalid_host_records",
        "unpaired_host_records",
        "misaligned_host_records", "duplicate_overlapping_or_out_of_order_windows",
        "accepted_wall_clock_slop_windows", "outside_utc_bounds_windows",
    ), 0)

    def finish(window):
        nonlocal last_end
        if window is None:
            return
        if last_end is not None:
            overlap = last_end - window.start
            if window.end <= last_end or overlap > WALL_CLOCK_SLOP:
                issues["duplicate_overlapping_or_out_of_order_windows"] += 1
                return
            if overlap > timedelta(0):
                issues["accepted_wall_clock_slop_windows"] += 1
        last_end = window.end
        if (start is not None and window.start < start) or (end is not None and window.end > end):
            issues["outside_utc_bounds_windows"] += 1
        else:
            windows.append(window)

    for line in lines:
        if not line.endswith("\n"):
            issues["incomplete_final_lines"] += 1
        record = RECORD.fullmatch(line.rstrip("\r\n"))
        if not record:
            continue
        stamp_text, message = record.groups()
        if message.startswith("times between presents"):
            finish(pending)
            pending = None
            try:
                if not line.endswith("\n"):
                    raise ValueError("partial final line")
                pending = read_window(stamp_text, message)
            except (ValueError, OverflowError):
                issues["invalid_present_records"] += 1
        elif HOST_START.match(message):
            try:
                if not line.endswith("\n"):
                    raise ValueError("partial final line")
                host = read_host(stamp_text, message)
            except ValueError:
                issues["invalid_host_records"] += 1
            else:
                if pending is None:
                    issues["unpaired_host_records"] += 1
                elif not timedelta(0) <= host.time - pending.end <= HOST_LAG:
                    issues["misaligned_host_records"] += 1
                else:
                    pending = pending._replace(host=host)
            finish(pending)
            pending = None
    finish(pending)

    classes = dict.fromkeys(("unfiltered", "at_or_above_min", "below_min", "unknown"), 0)
    selected = []
    for window in windows:
        label = draw_class(window, min_draws)
        classes[label] += 1
        if label in ("unfiltered", "at_or_above_min"):
            selected.append(window)

    result = {
        "status": "ok" if selected else "no_data",
        "min_draws": min_draws,
        "complete_windows_in_bounds": len(windows),
        "windows_without_aligned_host": sum(window.host is None for window in windows),
        "draw_classes": classes,
        "input_issues": issues,
        "summary": None,
    }
    if selected:
        duration = sum(window.interval_us for window in selected)
        count = sum(window.presents for window in selected)
        result["summary"] = {
            "windows": len(selected),
            "first_start_utc": utc_text(selected[0].start),
            "last_end_utc": utc_text(selected[-1].end),
            "covered_interval_us": duration,
            "presents": count,
            "weighted_window_fps": count * 1_000_000 / duration,
            "minimum_window_fps": min(window.fps for window in selected),
            "median_window_fps": median(window.fps for window in selected),
            "median_of_window_p95_ms": median(window.p95_ms for window in selected),
            "longest_present_gap_ms": max(window.longest_ms for window in selected),
        }
    if include_windows:
        result["windows"] = [window_report(window, min_draws) for window in windows]
    return result


def snapshot_lines(stream):
    """Bound a regular append-only file at its initial size; never follow its path."""
    initial = os.fstat(stream.fileno())
    if not stat.S_ISREG(initial.st_mode):
        raise ValueError("timing input must be a regular log file")

    def read():
        remaining = initial.st_size
        while remaining:
            line = stream.readline(remaining)
            if not line:
                raise OSError("timing log truncated while reading; retry")
            remaining -= len(line)
            yield line.decode("utf-8", errors="replace")
        final = os.fstat(stream.fileno())
        if final.st_size < initial.st_size or (
            final.st_size == initial.st_size and final.st_mtime_ns != initial.st_mtime_ns
        ):
            raise OSError("timing log changed in place while reading; retry")

    return read()


def main():
    parser = argparse.ArgumentParser(
        description=__doc__,
        epilog="Draws are a load proxy, not a gameplay label. Window p95s do not yield a session p95.",
    )
    parser.add_argument("log", type=Path, help="host log (read-only)")
    parser.add_argument("--start-utc", help="include only windows beginning at or after this time")
    parser.add_argument("--end-utc", help="include only windows ending at or before this time")
    parser.add_argument("--min-draws", type=int, help="include only aligned host samples with this many draws")
    parser.add_argument("--windows", action="store_true", help="include individual window and host-sample timing")
    args = parser.parse_args()
    try:
        start = parse_utc(args.start_utc) if args.start_utc else None
        end = parse_utc(args.end_utc) if args.end_utc else None
        with args.log.open("rb") as stream:
            result = summarize(snapshot_lines(stream), start, end, args.min_draws, include_windows=args.windows)
    except (OSError, ValueError) as error:
        parser.error(str(error))
    print(json.dumps(result, indent=2, allow_nan=False))
    return 0 if result["status"] == "ok" else 1


if __name__ == "__main__":
    raise SystemExit(main())

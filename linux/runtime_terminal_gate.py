#!/usr/bin/env python3
"""Read-only, run-scoped terminal screening for ScarLight benchmarks.

Exit 0 means no terminal marker was found in the bound interval, NOT that the
game exited cleanly or passed acceptance. Exit 1 means a terminal marker was
found. Exit 2 means the evidence could not be tied to the requested run.
The tool never prints raw log lines, paths, dump contents, or upload URLs.
"""
import argparse
from datetime import datetime, timezone
from enum import Enum
import re
import sys


class Status(str, Enum):
    NO_TERMINAL_MARKER = "no_terminal_marker"
    GPU_DEVICE_LOSS = "gpu_device_loss"
    TITLE_CRASH_ATTACHMENT = "title_crash_attachment"
    INCONCLUSIVE = "inconclusive"


# Require a runtime startup record, not another component quoting the marker.
BUILD = re.compile(r'\bINFO\s+vodka:\s+vodka build\b.*\bbuild="VODKA-BUILD-ID:([A-Za-z0-9._-]+);"')
LOSS = re.compile(r'\bERROR\b.*(?:\bdevice removed\b|\bDXGI_ERROR_DEVICE_REMOVED\b|\b0x887a0005\b)', re.I)
REPORT = re.compile(r"\btitle:.*\bBacktraceBreakpad:.*Added file '(?:crashcontext\.log|upload_file_minidump)'", re.I)
MARKER = re.compile(r'[A-Za-z0-9._-]+')


STAMP = re.compile(
    r"([0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2})"
    r"(?:\.([0-9]{1,9}))?(Z|[+-][0-9]{2}:[0-9]{2})"
)


def utc(value):
    """Normalize RFC 3339 whole seconds; keep the fractional nanoseconds."""
    match = STAMP.fullmatch(value)
    if not match:
        raise ValueError("RFC 3339 timestamp with at most nine fractional digits required")
    seconds, digits, offset = match.groups()
    stamp = datetime.fromisoformat(seconds + ("+00:00" if offset == "Z" else offset))
    return stamp.astimezone(timezone.utc), int((digits or "").ljust(9, "0"))


def screen(lines, marker, launch, cutoff):
    """Screen a single bounded segment; launch must match its build line."""
    if launch > cutoff or not MARKER.fullmatch(marker):
        return Status.INCONCLUSIVE
    bound = False
    previous = None
    outcome = Status.NO_TERMINAL_MARKER

    def incomplete():
        # A definitely attributed terminal event is not cleared by a
        # later damaged or ambiguous record.
        return outcome if outcome is not Status.NO_TERMINAL_MARKER else Status.INCONCLUSIVE

    for line in lines:
        build = BUILD.search(line)
        loss = LOSS.search(line)
        report = REPORT.search(line)
        prefix = line.split(maxsplit=1)
        try:
            occurred = utc(prefix[0])
        except (ValueError, IndexError, OverflowError):
            if build or loss or report or (bound and not line.endswith("\n")):
                return incomplete()
            # Unstamped continuation lines are not chronology evidence.
            continue
        if previous is not None and occurred < previous:
            if bound or previous >= launch:
                return incomplete()
        previous = occurred
        if occurred < launch:
            continue
        if occurred > cutoff:
            # Do not stop scanning: a later record may return inside the interval.
            continue
        if not line.endswith("\n"):
            return incomplete()
        if build:
            if bound:
                # A nested run's crash cannot be inherited.
                return incomplete()
            if occurred != launch or build.group(1) != marker:
                return Status.INCONCLUSIVE
            bound = True
        elif bound:
            if loss:
                outcome = Status.GPU_DEVICE_LOSS
            elif report and outcome is Status.NO_TERMINAL_MARKER:
                outcome = Status.TITLE_CRASH_ATTACHMENT
        elif loss or report:
            return Status.INCONCLUSIVE
    return outcome if bound else Status.INCONCLUSIVE


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("log", help="a local, preferably closed log")
    parser.add_argument("--marker", required=True, help="exact build marker, without prefix or semicolon")
    parser.add_argument("--launch", required=True, help="UTC build-line timestamp from the run receipt")
    parser.add_argument("--cutoff", required=True, help="UTC cutoff from the same receipt")
    args = parser.parse_args()
    try:
        with open(args.log, encoding="utf-8", errors="replace") as log:
            result = screen(log, args.marker, utc(args.launch), utc(args.cutoff))
    except (OSError, ValueError, OverflowError):
        result = Status.INCONCLUSIVE
    print(result.value)
    if result is Status.NO_TERMINAL_MARKER:
        return 0
    return 2 if result is Status.INCONCLUSIVE else 1


if __name__ == "__main__":
    sys.exit(main())

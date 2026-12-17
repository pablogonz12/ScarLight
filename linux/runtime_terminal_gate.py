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


def utc(value):
    stamp = datetime.fromisoformat(value)
    if stamp.tzinfo is None:
        raise ValueError("timezone required")
    return stamp.astimezone(timezone.utc)


def screen(lines, marker, launch, cutoff):
    """Screen a single bounded segment; launch must match its build line."""
    if launch > cutoff or not MARKER.fullmatch(marker):
        return Status.INCONCLUSIVE
    bound = False
    previous = None
    outcome = Status.NO_TERMINAL_MARKER
    for line in lines:
        build = BUILD.search(line)
        loss = LOSS.search(line)
        report = REPORT.search(line)
        if not (build or loss or report):
            continue
        if not line.endswith("\n"):
            return Status.INCONCLUSIVE
        try:
            occurred = utc(line.split(maxsplit=1)[0])
        except (ValueError, IndexError, OverflowError):
            return Status.INCONCLUSIVE
        if occurred < launch:
            if bound:
                return Status.INCONCLUSIVE
            continue
        if occurred > cutoff:
            # Keep scanning for a later line whose timestamp returns into
            # this interval. That ordering cannot safely attest a run.
            previous = occurred
            continue
        if previous is not None and occurred < previous:
            return Status.INCONCLUSIVE
        previous = occurred
        if build:
            if bound:
                # A second launch within a purported single-run interval
                # is ambiguous. A nested run's crash cannot be inherited.
                return outcome if outcome is not Status.NO_TERMINAL_MARKER else Status.INCONCLUSIVE
            if occurred != launch or build.group(1) != marker:
                return Status.INCONCLUSIVE
            bound = True
        elif bound:
            if loss:
                outcome = Status.GPU_DEVICE_LOSS
            elif report and outcome is Status.NO_TERMINAL_MARKER:
                outcome = Status.TITLE_CRASH_ATTACHMENT
        else:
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

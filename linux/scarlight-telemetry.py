#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Optional observer for one existing ScarLight run on Linux/AMDGPU.

Use capture in a terminal after the run has started logging, or status from
another terminal. Ctrl-C stops only this observer. One private telemetry/
directory per run; nothing is installed or run automatically. The capture
never changes the device, the game, Steam, or the runtime log.

gpu.csv uses UTC timestamps for matching the log and monotonic timestamps
for detecting gaps. Power columns are raw Linux hwmon microwatts, not total
system power. Blank cells mean unavailable, not zero. Treat state.json's
samples count as the committed CSV prefix. A crash may leave an extra line
after that prefix, and status can detect an interrupted capture. This is
two-second sampling, not attribution of individual stutters.

See https://docs.kernel.org/gpu/amdgpu/thermal.html for sensor semantics.
"""
import argparse
import csv
from datetime import datetime, timezone
import json
import os
from pathlib import Path
import re
import stat
import tempfile
import time


NS = 1_000_000_000
INTERVAL_NS = 2 * NS
MAX_GAP_NS = 3 * NS
FRESH_NS = 6 * NS
CLOCK_TOLERANCE_NS = NS
LOG_IDLE_NS = 25 * NS
PCI_ROOT = Path("/sys/bus/pci/devices")
PCI_BDF = re.compile(r"[0-9a-f]{4}:[0-9a-f]{2}:[01][0-9a-f]\.[0-7]")
LOG_NAMES = ("scarlight.log", "vodka.log")
CSV_FIELDS = ("utc", "monotonic_ns", "power1_cap_uw", "power1_average_uw", "gpu_busy_pct")
DURATION_MIN = 2
DURATION_MAX = 600


def utc_stamp(ns):
    return datetime.fromtimestamp(ns // NS, timezone.utc).replace(
        microsecond=ns % NS // 1000
    ).isoformat(timespec="microseconds")


def private_run(run):
    meta = run.lstat()
    if not stat.S_ISDIR(meta.st_mode) or meta.st_uid != os.geteuid() or meta.st_mode & 0o022:
        raise ValueError("the run must be your non-shared directory, not a symlink")
    return run


def integer_sensor(path, low=0, high=None):
    try:
        value = int(path.read_text(encoding="ascii").strip())
    except (OSError, ValueError):
        return None
    if value < low or (high is not None and value > high):
        return None
    return value


class Sensors:
    def __init__(self, pci, pci_root):
        if not PCI_BDF.fullmatch(pci):
            raise ValueError("use a complete lowercase PCI address, e.g. 0000:03:00.0")
        self.device = pci_root / pci
        if (self.device / "vendor").read_text(encoding="ascii").strip() != "0x1002":
            raise ValueError("the PCI device is not AMD")
        candidates = [
            d for d in (self.device / "hwmon").iterdir()
            if d.name.startswith("hwmon") and (d / "name").read_text(encoding="ascii").strip() == "amdgpu"
        ]
        if len(candidates) != 1:
            raise ValueError("need exactly one AMDGPU hwmon device for that PCI address")
        self.hwmon = candidates[0]

    def read(self):
        return (
            integer_sensor(self.hwmon / "power1_cap", low=1),
            integer_sensor(self.hwmon / "power1_average"),
            integer_sensor(self.device / "gpu_busy_percent", high=100),
        )


class RuntimeLog:
    def __init__(self, run, utc_ns, mono_ns):
        candidates = []
        for name in LOG_NAMES:
            path = run / name
            try:
                meta = path.lstat()
            except FileNotFoundError:
                continue
            if (stat.S_ISREG(meta.st_mode) and meta.st_size > 0
                    and -CLOCK_TOLERANCE_NS <= utc_ns - meta.st_mtime_ns < LOG_IDLE_NS):
                candidates.append((path, meta))
        if len(candidates) != 1:
            raise ValueError("need exactly one nonempty, recently updated ScarLight/VODKA runtime log")
        self.path, meta = candidates[0]
        self.device_inode = (meta.st_dev, meta.st_ino)
        self.size = meta.st_size
        self.last_growth_ns = mono_ns - max(0, utc_ns - meta.st_mtime_ns)

    def stop_reason(self, mono_ns):
        try:
            meta = self.path.lstat()
        except OSError:
            return "runtime_log_unavailable"
        if (not stat.S_ISREG(meta.st_mode) or (meta.st_dev, meta.st_ino) != self.device_inode
                or meta.st_size < self.size):
            return "runtime_log_replaced"
        if meta.st_size > self.size:
            self.size = meta.st_size
            self.last_growth_ns = mono_ns
        if mono_ns - self.last_growth_ns >= LOG_IDLE_NS:
            return "runtime_log_idle"
        return None


def write_state(output, state):
    # Rename within the same private directory: readers see a whole old or new snapshot.
    with tempfile.NamedTemporaryFile(mode="w", encoding="utf-8", dir=output,
                                     prefix=".state-", delete=False) as file:
        temporary = Path(file.name)
        try:
            json.dump(state, file, indent=2)
            file.write("\n")
            file.close()
            os.replace(temporary, output / "state.json")
        finally:
            temporary.unlink(missing_ok=True)


def owner_open(path, flags):
    return os.open(path, flags, 0o600)


def capture(run, pci, duration, *, pci_root=PCI_ROOT, clock=time):
    if not DURATION_MIN <= duration <= DURATION_MAX:
        raise ValueError("capture must be 2–600 seconds")
    run = private_run(run)
    sensors = Sensors(pci, pci_root)
    started_mono = clock.monotonic_ns()
    started_utc = clock.time_ns()
    runtime = RuntimeLog(run, started_utc, started_mono)
    output = run / "telemetry"
    output.mkdir(mode=0o700)  # Atomic, exclusive, never claim an existing file/directory.

    state = {
        "schema": 1, "status": "recording", "reason": None,
        "runtime_log": runtime.path.name,
        "runtime_log_identity": list(runtime.device_inode), "pci": pci,
        "requested_duration_s": duration, "sample_interval_s": INTERVAL_NS // NS,
        "started_utc": utc_stamp(started_utc),
        "heartbeat_utc_ns": started_utc, "heartbeat_monotonic_ns": started_mono,
        "samples": 0, "paired_samples": 0, "power1_cap_uw": None,
    }
    write_state(output, state)
    deadline = started_mono + duration * NS
    reason, changed_cap = "duration_elapsed", None
    try:
        with open(output / "gpu.csv", "x", newline="", encoding="utf-8", opener=owner_open) as file:
            csv_writer = csv.writer(file)
            csv_writer.writerow(CSV_FIELDS)
            file.flush()
            while True:
                cap, average, busy = sensors.read()
                mono, utc = clock.monotonic_ns(), clock.time_ns()
                if abs((utc - started_utc) - (mono - started_mono)) > CLOCK_TOLERANCE_NS:
                    reason = "clock_discontinuity"
                    break
                if mono - state["heartbeat_monotonic_ns"] > MAX_GAP_NS:
                    reason = "sample_gap"
                    break
                if (reason := runtime.stop_reason(mono)) is not None:
                    break
                if cap is None:
                    reason = "power_cap_unavailable"
                    break
                if state["power1_cap_uw"] not in (None, cap):
                    reason, changed_cap = "power_cap_changed", cap
                    break
                csv_writer.writerow((utc_stamp(utc), mono, cap, average, busy))
                file.flush()
                state = dict(
                    state, samples=state["samples"] + 1,
                    paired_samples=state["paired_samples"] + int(average is not None and busy is not None),
                    heartbeat_utc_ns=utc, heartbeat_monotonic_ns=mono, power1_cap_uw=cap,
                )
                write_state(output, state)
                if mono >= deadline:
                    reason = "duration_elapsed"
                    break
                clock.sleep(min(INTERVAL_NS, deadline - mono) / NS)
    except KeyboardInterrupt:
        reason = "interrupted"
    except OSError:
        reason = "capture_io_error"

    if reason == "duration_elapsed" and state["samples"] != state["paired_samples"]:
        reason = "missing_metrics"
    complete = reason == "duration_elapsed" and state["samples"] >= 2
    state.update(status="complete" if complete else ("partial" if state["samples"] else "unavailable"),
                 reason=reason, ended_utc=utc_stamp(clock.time_ns()))
    if changed_cap is not None:
        state["observed_changed_cap_uw"] = changed_cap
    write_state(output, state)
    return state


def status(run, *, clock=time):
    output = private_run(run) / "telemetry"
    try:
        private_run(output)
    except FileNotFoundError:
        return {"status": "unavailable", "reason": "not_started", "samples": 0}
    snapshot = output / "state.json"
    try:
        if not stat.S_ISREG(snapshot.lstat().st_mode):
            raise ValueError("state must be a regular file")
        state = json.loads(snapshot.read_text(encoding="utf-8"))
        if state["schema"] != 1 or state["status"] not in ("recording", "complete", "partial", "unavailable"):
            raise ValueError("unknown capture state")
        if state["status"] != "recording":
            return state
        elapsed = clock.monotonic_ns() - state["heartbeat_monotonic_ns"]
        wall_elapsed = clock.time_ns() - state["heartbeat_utc_ns"]
        if elapsed < 0 or wall_elapsed < 0 or abs(wall_elapsed - elapsed) > CLOCK_TOLERANCE_NS:
            reason = "clock_discontinuity"
        elif max(elapsed, wall_elapsed) > FRESH_NS:
            reason = "stale_capture"
        else:
            return state
        return dict(state, status="partial" if state["samples"] else "unavailable",
                    reason=reason, recorded_status="recording")
    except (OSError, ValueError, KeyError, TypeError):
        return {"status": "unavailable", "reason": "missing_or_invalid_state", "samples": 0}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="action", required=True)
    recording = commands.add_parser("capture", help="observe a live local run; Ctrl-C to stop")
    inspect = commands.add_parser("status", help="read the current or final capture state")
    for command in (recording, inspect):
        command.add_argument("--run", required=True, type=Path, help="exact existing runtime-log directory")
    recording.add_argument("--pci", required=True, help="complete PCI address of the observed AMDGPU")
    recording.add_argument("--duration", default=180, type=int, help="seconds, 2–600 (default 180)")
    args = parser.parse_args()
    try:
        if args.action == "capture":
            result = capture(args.run, args.pci, args.duration)
        else:
            result = status(args.run)
    except (OSError, ValueError) as err:
        parser.exit(2, f"ScarLight telemetry: {err}\n")
    print(json.dumps(result, indent=2))
    return 0 if args.action == "status" or result["status"] == "complete" else 2


if __name__ == "__main__":
    raise SystemExit(main())

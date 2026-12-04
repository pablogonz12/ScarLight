# SPDX-License-Identifier: GPL-3.0-or-later
"""Report the outcomes of the decode_raw example for local test streams."""

import argparse
import csv
import re
import subprocess
import sys
from pathlib import Path


def classify_decoder_result(result):
    # The decoder exits nonzero for read/decode errors. IR and structure
    # failures use diagnostic records even when the process exits cleanly.
    if result.returncode != 0:
        return "decode-failed"

    lines = result.stdout.splitlines()
    if len(lines) != 2 or not re.fullmatch(r"decoded=[1-9][0-9]* unknown=0", lines[0]):
        return "invalid-report"

    report_prefixes = (
        "read error:",
        "decode error:",
        "unknown offset=",
        "decoded=",
        "ir_error=",
        "ir=",
    )
    if any(line.startswith(report_prefixes) for line in result.stderr.splitlines()):
        return "invalid-report"

    if lines[1] == "ir=ok structure=ok":
        return "decoded"
    if re.fullmatch(r"ir_error=.*\S.*", lines[1]):
        return "ir-failed"
    if re.fullmatch(r"ir=ok structure_error=.*\S.*", lines[1]):
        return "structure-failed"
    return "invalid-report"


def report_stream(decoder, stream):
    try:
        result = subprocess.run(
            [str(decoder), str(stream)],
            capture_output=True,
            encoding="utf-8",
            errors="replace",
            timeout=60,
            check=False,
        )
    except (OSError, subprocess.TimeoutExpired) as error:
        return "runner-error", str(error)

    detail = "; ".join((result.stdout + "\n" + result.stderr).strip().splitlines())
    return classify_decoder_result(result), detail


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--decoder", type=Path, required=True, help="path to decode_raw")
    parser.add_argument("streams", type=Path, nargs="+", help="local raw GFX10 streams")
    args = parser.parse_args(argv)
    decoder = args.decoder.resolve(strict=False)

    writer = csv.writer(sys.stdout, delimiter="\t", lineterminator="\n")
    writer.writerow(("case", "decode", "detail"))
    failed = False
    for stream in args.streams:
        status, detail = report_stream(decoder, stream)
        writer.writerow((str(stream), status, detail))
        failed |= status != "decoded"
    return int(failed)


if __name__ == "__main__":
    sys.exit(main())

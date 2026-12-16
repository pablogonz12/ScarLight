#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""One-shot read-only ScarLight log reader for a private coordinator.

Give it one explicitly selected regular log file. Persist a proposed cursor
only after saving the analysis and any unfinished parser state. A cursor marks
the byte after the last complete LF record, not a time or the observed EOF.
It carries no log text or path. The CLI only reports metadata; consumers may
read complete bytes in-process. This module never schedules or persists.
"""

import argparse
from dataclasses import asdict, dataclass
import hashlib
import json
import os
import re
import stat
from typing import Optional

DEFAULT_LIMIT = 1024 * 1024
MAX_LIMIT = 2 * DEFAULT_LIMIT
ANCHOR = 128
SCHEMA = 1


def _digest(data):
    return hashlib.sha256(data).hexdigest()


@dataclass(frozen=True)
class Cursor:
    device: int
    inode: int
    offset: int
    anchor: str

    def __post_init__(self):
        if (any(type(n) is not int or n < 0 for n in
                (self.device, self.inode, self.offset))
                or not isinstance(self.anchor, str)
                or re.fullmatch(r"[0-9a-f]{64}", self.anchor) is None):
            raise ValueError("invalid log cursor")

    def record(self):
        return {"schema": SCHEMA, **asdict(self)}

    @classmethod
    def from_record(cls, record):
        if (type(record) is not dict
                or set(record) != {"schema", "device", "inode", "offset", "anchor"}
                or type(record["schema"]) is not int or record["schema"] != SCHEMA):
            raise ValueError("invalid log cursor schema")
        return cls(**{k: v for k, v in record.items() if k != "schema"})


@dataclass(frozen=True)
class Batch:
    status: str
    continuity: str
    snapshot_size: int
    read_bytes: int
    data_start: Optional[int] = None
    skipped_prefix_bytes: int = 0
    proposal: Optional[Cursor] = None
    complete: bytes = b""

    def metadata(self):
        return dict(status=self.status, continuity=self.continuity,
                    snapshot_size=self.snapshot_size, read_bytes=self.read_bytes,
                    data_start=self.data_start, complete_bytes=len(self.complete),
                    skipped_prefix_bytes=self.skipped_prefix_bytes,
                    proposed_cursor=self.proposal.record() if self.proposal else None)


def _anchor_at(fd, offset):
    count = min(offset, ANCHOR)
    return os.pread(fd, count, offset - count) if count else b""


def read_delta(path, after=None, *, limit=DEFAULT_LIMIT, initial="tail"):
    """Read at most limit body bytes plus fixed-size boundary probes.

    'tail' bootstraps the recent bounded suffix, reporting the aligned prefix
    omitted; 'head' allows deliberate oldest-first backfill. Neither changes
    how a valid cursor resumes. Replacements, shrink and changed anchors are
    distinct discontinuities, never continuations of the old session. The
    anchor detects common same-inode rewrites, not arbitrary in-place edits.
    A concurrent append belongs to a later batch, even if it completes a line.
    """
    if type(limit) is not int or not 1 <= limit <= MAX_LIMIT:
        raise ValueError("invalid read budget")
    if initial not in ("head", "tail"):
        raise ValueError("initial must be head or tail")
    if after is not None and not isinstance(after, Cursor):
        raise ValueError("after must be a cursor")

    fd = os.open(path, os.O_RDONLY | os.O_CLOEXEC | os.O_NOFOLLOW | os.O_NONBLOCK)
    try:
        before = os.fstat(fd)
        if not stat.S_ISREG(before.st_mode):
            raise ValueError("log must be a regular file")
        identity = before.st_dev, before.st_ino
        size = before.st_size

        transition = "bootstrap"
        prefix = None
        if after is not None:
            if identity != (after.device, after.inode):
                transition = "replaced_inode"
            elif after.offset > size:
                transition = "truncated"
            else:
                prior = _anchor_at(fd, after.offset)
                if len(prior) != min(after.offset, ANCHOR):
                    return Batch("retry_snapshot", "unstable", size, 0)
                if _digest(prior) != after.anchor or (after.offset and not prior.endswith(b"\n")):
                    transition = "changed_frontier"
                else:
                    transition = "resumed"
                    start = after.offset
                    prefix = prior
        if prefix is None:
            start = max(0, size - limit) if initial == "tail" else 0
            prefix = _anchor_at(fd, start)
            if len(prefix) != min(start, ANCHOR):
                return Batch("retry_snapshot", "unstable", size, 0)

        want = min(limit, size - start)
        raw = os.pread(fd, want, start) if want else b""
        if len(raw) != want:
            return Batch("retry_snapshot", "unstable", size, len(raw))

        # In a tail bootstrap, skip the first fragment if the start falls
        # inside a line. No new frontier can be proven without a terminator.
        skip = 0
        if start and not prefix.endswith(b"\n"):
            skip = raw.find(b"\n") + 1
            if not skip:
                return Batch("need_line_boundary", transition, size, len(raw))
        end = raw.rfind(b"\n") + 1
        frontier = start + end
        anchor = (prefix + raw[max(0, end - ANCHOR):end])[-ANCHOR:]
        if (_anchor_at(fd, start) != prefix or _anchor_at(fd, frontier) != anchor):
            return Batch("retry_snapshot", "unstable", size, len(raw))
        later = os.fstat(fd)
        if (later.st_size < size
                or (later.st_size == size and later.st_mtime_ns != before.st_mtime_ns)):
            return Batch("retry_snapshot", "unstable", size, len(raw))

        if not end and len(raw) == limit:
            status = "line_limit"
        elif start + len(raw) < size:
            status = "backlog"
        elif frontier < size:
            status = "partial_line"
        else:
            status = "caught_up"

        return Batch(status, transition, size, len(raw), start + skip,
                     start + skip if transition != "resumed" else 0,
                     Cursor(*identity, frontier, _digest(anchor)), raw[skip:end])
    finally:
        os.close(fd)


def main(argv=None):
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("log", help="explicit local path, not a path taken from log text")
    cli.add_argument("--after-json", help="previously committed cursor JSON")
    cli.add_argument("--limit", type=int, default=DEFAULT_LIMIT, help="byte budget")
    cli.add_argument("--initial", choices=("tail", "head"), default="tail")
    args = cli.parse_args(argv)
    try:
        after = (Cursor.from_record(json.loads(args.after_json))
                 if args.after_json is not None else None)
        result = read_delta(args.log, after, limit=args.limit, initial=args.initial)
    except OSError as err:
        cli.error("log could not be opened/read (errno {})".format(err.errno))
    except ValueError as err:
        cli.error(str(err))
    print(json.dumps(result.metadata(), sort_keys=True))
    return 2 if result.status == "retry_snapshot" else 0


if __name__ == "__main__":
    raise SystemExit(main())

#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Synthetic append/rotation fixtures only; does not open live game data."""

import importlib.util
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

SOURCE = Path(__file__).with_name("scarlight_log_cursor.py")
SPEC = importlib.util.spec_from_file_location("scarlight_log_cursor", SOURCE)
MOD = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = MOD
SPEC.loader.exec_module(MOD)


class CursorTests(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.log = Path(folder.name) / "fixture.log"

    def append(self, data):
        with self.log.open("ab") as stream:
            stream.write(data)

    def test_partial_utf8_is_retried_and_not_duplicated(self):
        self.log.write_bytes(b"first\ncaf\xc3")
        one = MOD.read_delta(self.log)
        self.assertEqual((one.complete, one.proposal.offset, one.status),
                         (b"first\n", 6, "partial_line"))
        pending = MOD.read_delta(self.log, one.proposal)
        self.assertEqual((pending.complete, pending.proposal), (b"", one.proposal))
        self.append(b"\xa9\nlater\n")
        two = MOD.read_delta(self.log, MOD.Cursor.from_record(one.proposal.record()))
        self.assertEqual((two.complete.decode(), two.data_start, two.status),
                         ("caf\u00e9\nlater\n", 6, "caught_up"))
        self.assertEqual(MOD.read_delta(self.log, two.proposal).complete, b"")

    def test_bounded_head_backlog_resumes_without_losing_split_lines(self):
        source = b"aaa\nbbbbb\ncc\n"
        self.log.write_bytes(source)
        first = MOD.read_delta(self.log, limit=7, initial="head")
        second = MOD.read_delta(self.log, first.proposal, limit=7)
        third = MOD.read_delta(self.log, second.proposal, limit=7)
        self.assertEqual([x.status for x in (first, second, third)],
                         ["backlog", "backlog", "caught_up"])
        self.assertEqual([x.data_start for x in (first, second, third)], [0, 4, 10])
        self.assertEqual(first.complete + second.complete + third.complete, source)
        self.assertTrue(all(x.read_bytes <= 7 for x in (first, second, third)))

    def test_tail_bootstrap_omits_start_fragment_and_reports_gap(self):
        self.log.write_bytes(b"old-line\nnew\nrest")
        batch = MOD.read_delta(self.log, limit=10)
        self.assertEqual((batch.complete, batch.data_start, batch.skipped_prefix_bytes,
                          batch.proposal.offset, batch.status),
                         (b"new\n", 9, 9, 13, "partial_line"))
        self.append(b"\n")
        again = MOD.read_delta(self.log, batch.proposal)
        self.assertEqual((again.complete, again.skipped_prefix_bytes), (b"rest\n", 0))

    def test_tail_bootstrap_on_exact_line_boundary_is_not_discarded(self):
        self.log.write_bytes(b"old\nnew\n")
        batch = MOD.read_delta(self.log, limit=4)
        self.assertEqual((batch.complete, batch.skipped_prefix_bytes), (b"new\n", 4))

    def test_tail_without_alignment_and_long_head_do_not_skip_silently(self):
        self.log.write_bytes(b"a" * 20)
        tail = MOD.read_delta(self.log, limit=8)
        head = MOD.read_delta(self.log, limit=8, initial="head")
        self.assertEqual((tail.status, tail.proposal), ("need_line_boundary", None))
        self.assertEqual((head.status, head.proposal.offset), ("line_limit", 0))
        self.append(b"\n")
        backfill = MOD.read_delta(self.log, head.proposal, limit=21)
        self.assertEqual(backfill.complete, b"a" * 20 + b"\n")

    def test_rotation_does_not_merge_old_and_new_inode(self):
        self.log.write_bytes(b"old\n")
        prev = MOD.read_delta(self.log)
        archived = self.log.with_suffix(".old")
        self.log.rename(archived)
        self.log.write_bytes(b"replacement\n")
        current = MOD.read_delta(self.log, prev.proposal)
        self.assertEqual((current.continuity, current.complete),
                         ("replaced_inode", b"replacement\n"))
        self.assertEqual(MOD.read_delta(archived, prev.proposal).continuity, "resumed")

    def test_same_inode_shortening_and_regrowth_are_discontinuities(self):
        self.log.write_bytes(b"old record\n")
        prev = MOD.read_delta(self.log)
        self.log.write_bytes(b"x\n")
        short = MOD.read_delta(self.log, prev.proposal)
        self.assertEqual((short.continuity, short.complete), ("truncated", b"x\n"))
        self.log.write_bytes(b"new but longer record\n")
        regrown = MOD.read_delta(self.log, prev.proposal)
        self.assertEqual((regrown.continuity, regrown.complete),
                         ("changed_frontier", b"new but longer record\n"))

    def test_append_during_snapshot_is_read_on_next_invocation(self):
        self.log.write_bytes(b"first\npar")
        pread = os.pread
        with patch.object(MOD.os, "pread", side_effect=lambda *a:
                   (self.append(b"tial\n"), pread(*a))[1] if a[1:] == (9, 0) else pread(*a)):
            first = MOD.read_delta(self.log)
        self.assertEqual((first.complete, first.snapshot_size), (b"first\n", 9))
        self.assertEqual(MOD.read_delta(self.log, first.proposal).complete, b"partial\n")

    def test_short_read_does_not_propose_any_frontier(self):
        self.log.write_bytes(b"data\n")
        pread = os.pread
        with patch.object(MOD.os, "pread", side_effect=lambda *a:
                   pread(*a)[:-1] if a[1:] == (5, 0) else pread(*a)):
            batch = MOD.read_delta(self.log)
        self.assertEqual((batch.status, batch.complete, batch.proposal),
                         ("retry_snapshot", b"", None))

    def test_read_budget_includes_only_constant_size_boundary_probes(self):
        self.log.write_bytes(b"x\n" * 9000)
        pread = os.pread
        with patch.object(MOD.os, "pread", wraps=pread) as reads:
            result = MOD.read_delta(self.log, limit=1300)
        requested_bytes = sum(call.args[1] for call in reads.call_args_list)
        self.assertEqual(result.read_bytes, 1300)
        self.assertLessEqual(requested_bytes, 1300 + 3 * MOD.ANCHOR)

    def test_nonregular_and_symlink_are_rejected(self):
        fifo = self.log.with_suffix(".pipe")
        os.mkfifo(fifo)
        with self.assertRaisesRegex(ValueError, "regular file"):
            MOD.read_delta(fifo)
        self.log.write_bytes(b"source\n")
        symlink = self.log.with_suffix(".link")
        symlink.symlink_to(self.log)
        with self.assertRaises(OSError):
            MOD.read_delta(symlink)

    def test_schema_rejects_bad_fields(self):
        self.log.write_bytes(b"fixture\n")
        good = MOD.read_delta(self.log).proposal.record()
        for bad in [None, dict(good, offset=-1), dict(good, schema=True),
                    dict(good, anchor="invalid"), dict(good, wrong=1)]:
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                MOD.Cursor.from_record(bad)

    def test_cli_metadata_only_and_no_state_files(self):
        self.log.write_bytes(b"never emitted line\n")
        before = self.log.stat()
        result = subprocess.run([sys.executable, "-I", "-S", "-B", str(SOURCE),
                                 str(self.log)], check=True, text=True,
                                capture_output=True, timeout=5)
        self.assertNotIn("never emitted line", result.stdout)
        self.assertEqual(json.loads(result.stdout)["complete_bytes"], 19)
        self.assertEqual(list(self.log.parent.iterdir()), [self.log])
        current = self.log.stat()
        self.assertEqual((current.st_size, current.st_mtime_ns, current.st_ino),
                         (before.st_size, before.st_mtime_ns, before.st_ino))


if __name__ == "__main__":
    unittest.main()

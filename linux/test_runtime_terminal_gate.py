"""Synthetic fixtures only: python -m unittest discover -s linux -p 'test_runtime_terminal_gate.py'."""
import unittest

from runtime_terminal_gate import Status, screen, utc


LAUNCH = "2026-01-01T10:00:00Z"
CUTOFF = "2026-01-01T10:01:00Z"
MARKER = "test-runtime-1"


def build(t=LAUNCH, m=MARKER):
    return f'{t}  INFO vodka: vodka build version="0" build="VODKA-BUILD-ID:{m};"\n'


def loss(t="2026-01-01T10:00:20Z", desc="DXGI_ERROR_DEVICE_REMOVED"):
    return f"{t}  ERROR runtime: {desc}\n"


def report(t="2026-01-01T10:00:31Z", name="upload_file_minidump"):
    return f"{t}  INFO title: BacktraceBreakpad: sample: Added file '{name}'\n"


def classify(*lines):
    return screen(lines, MARKER, utc(LAUNCH), utc(CUTOFF))


class TerminalGateTests(unittest.TestCase):
    def test_device_loss(self):
        for desc in ("DXGI_ERROR_DEVICE_REMOVED", "device removed", "0x887A0005"):
            with self.subTest(desc=desc):
                self.assertEqual(classify(build(), loss(desc=desc)), Status.GPU_DEVICE_LOSS)

    def test_title_crash_without_gpu_loss(self):
        for name in ("crashcontext.log", "upload_file_minidump"):
            with self.subTest(name=name):
                self.assertEqual(classify(build(), report(name=name)), Status.TITLE_CRASH_ATTACHMENT)

    def test_normal_reporter_metadata_is_not_a_terminal_event(self):
        self.assertEqual(classify(build(), report(name="ordinary.txt")), Status.NO_TERMINAL_MARKER)

    def test_previous_run_not_included(self):
        self.assertEqual(classify(loss(t="2026-01-01T09:59:50Z"), build()), Status.NO_TERMINAL_MARKER)

    def test_later_run_not_included(self):
        self.assertEqual(classify(build(), build("2026-01-01T10:02:00Z"), report("2026-01-01T10:02:30Z")),
                         Status.NO_TERMINAL_MARKER)

    def test_wrong_marker_missing_marker_or_ambiguous_second_launch(self):
        for lines in ((build(m="wrong"),), (loss(),), (build(), build("2026-01-01T10:00:30Z"), report())):
            with self.subTest(lines=lines):
                self.assertEqual(classify(*lines), Status.INCONCLUSIVE)

    def test_clock_reversal_is_inconclusive(self):
        self.assertEqual(classify(build(), build("2026-01-01T10:02:00Z"), report()), Status.INCONCLUSIVE)

    def test_partial_or_malformed_relevant_record_is_inconclusive(self):
        self.assertEqual(classify(build(), report().rstrip("\n")), Status.INCONCLUSIVE)
        self.assertEqual(classify(build(), report(t="bad-time")), Status.INCONCLUSIVE)

    def test_a_verified_crash_before_a_second_launch_is_not_hidden(self):
        self.assertEqual(classify(build(), report(), build("2026-01-01T10:00:45Z")),
                         Status.TITLE_CRASH_ATTACHMENT)

    def test_no_terminal_marker_is_not_a_pass(self):
        self.assertNotIn("pass", classify(build()).value)

    def test_ordinary_timestamps_reveal_reversal_across_cutoff(self):
        later = "2026-01-01T10:02:00Z  INFO ordinary: next interval\n"
        earlier = "2026-01-01T10:00:30Z  INFO ordinary: out of sequence\n"
        self.assertEqual(classify(build(), later, earlier), Status.INCONCLUSIVE)

    def test_partial_unmatched_suffix_is_not_a_clear_result(self):
        self.assertEqual(classify(build(), "2026-01-01T10:00:50Z  ERROR runtime: DXGI_ERROR_DEVICE_REM"),
                         Status.INCONCLUSIVE)
        self.assertEqual(classify(build(), "partial unknown continuation"), Status.INCONCLUSIVE)
        self.assertEqual(classify(build(), "2026-01-01T10:02:00Z  INFO post-cutoff partial"),
                         Status.NO_TERMINAL_MARKER)

    def test_attributed_loss_survives_later_reversal_or_partial_record(self):
        self.assertEqual(classify(build(), loss(), loss("2026-01-01T10:00:19Z")),
                         Status.GPU_DEVICE_LOSS)
        self.assertEqual(classify(build(), loss(), "partial"), Status.GPU_DEVICE_LOSS)

    def test_exact_nanosecond_launch(self):
        launch = "2026-01-01T10:00:00.123456700Z"
        nearby = "2026-01-01T10:00:00.123456799Z"
        self.assertEqual(screen((build(nearby),), MARKER, utc(launch), utc(CUTOFF)),
                         Status.INCONCLUSIVE)

    def test_exact_nanosecond_cutoff_and_normalized_offset(self):
        cutoff = utc("2026-01-01T11:00:30.123456700+01:00")
        self.assertEqual(screen((build(), report("2026-01-01T10:00:30.123456799Z")),
                                MARKER, utc(LAUNCH), cutoff), Status.NO_TERMINAL_MARKER)
        self.assertEqual(screen((build(), report("2026-01-01T10:00:30.123456700Z")),
                                MARKER, utc(LAUNCH), cutoff), Status.TITLE_CRASH_ATTACHMENT)

    def test_within_microsecond_reversal(self):
        later = "2026-01-01T10:00:30.123456799Z  INFO ordinary: next\n"
        earlier = "2026-01-01T10:00:30.123456700Z  INFO ordinary: out of sequence\n"
        self.assertEqual(classify(build(), later, earlier), Status.INCONCLUSIVE)

    def test_reject_unsupported_timestamp_precision(self):
        with self.assertRaises(ValueError):
            utc("2026-01-01T10:00:00.1234567001Z")

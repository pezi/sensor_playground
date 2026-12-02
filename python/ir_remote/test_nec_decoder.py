"""Tests for the dependency-free NEC decoder and key lookup."""

import unittest

from nec_decoder import (
    DEFAULT_REMOTES,
    REPEAT,
    KeyTracker,
    PulseCollector,
    decode_nec,
    key_name,
)


def nec_frame(address, command):
    """Mark/space durations [µs] of a standard NEC frame."""
    value = (
        address
        | ((address ^ 0xFF) << 8)
        | (command << 16)
        | ((command ^ 0xFF) << 24)
    )
    durations = [9000, 4500]
    for bit in range(32):
        durations += [562, 1687 if value >> bit & 1 else 562]
    return durations + [562]


REPEAT_FRAME = [9000, 2250, 562]


def edges(durations, start_ns=0):
    """Edges (level, timestamp_ns) a receiver would produce for a burst."""
    result = []
    timestamp = start_ns
    level = 0  # the output drops low when the first mark starts
    result.append((level, timestamp))
    for duration in durations:
        timestamp += int(duration * 1000)
        level ^= 1
        result.append((level, timestamp))
    return result, timestamp


def bit_reverse(byte):
    return int(f"{byte:08b}"[::-1], 2)


class DecodeNecTest(unittest.TestCase):
    def test_friendlyarm_up(self):
        self.assertEqual(decode_nec(nec_frame(0x3B, 0x0D)), (0x3B, 0x0D))

    def test_matches_the_32_bit_code_of_older_tools(self):
        # 0xDC23B04F is "up" on the FriendlyARM remote: address, inverted
        # address, command, inverted command, each byte bit-reversed.
        code = 0xDC23B04F
        address = bit_reverse(code >> 24)
        command = bit_reverse(code >> 8 & 0xFF)
        self.assertEqual((address, command), (0x3B, 0x0D))
        self.assertEqual(bit_reverse(code >> 16 & 0xFF), address ^ 0xFF)
        self.assertEqual(bit_reverse(code & 0xFF), command ^ 0xFF)

    def test_tolerates_timing_jitter(self):
        frame = [d * 1.15 for d in nec_frame(0x04, 0x44)]
        self.assertEqual(decode_nec(frame), (0x04, 0x44))

    def test_repeat_frame(self):
        self.assertEqual(decode_nec(REPEAT_FRAME), REPEAT)

    def test_extended_address(self):
        frame = nec_frame(0x3B, 0x0D)
        # Turn every bit of the second byte into a 0: address 0x003B.
        for bit in range(8, 16):
            frame[3 + 2 * bit] = 562
        self.assertEqual(decode_nec(frame), (0x003B, 0x0D))
        frame[3 + 2 * 8] = 1687
        self.assertEqual(decode_nec(frame), (0x013B, 0x0D))

    def test_rejects_a_corrupted_command(self):
        frame = nec_frame(0x3B, 0x0D)
        frame[3 + 2 * 16] = 562 if frame[3 + 2 * 16] > 1000 else 1687
        self.assertIsNone(decode_nec(frame))

    def test_rejects_noise(self):
        self.assertIsNone(decode_nec([]))
        self.assertIsNone(decode_nec([300, 400, 300]))
        self.assertIsNone(decode_nec(nec_frame(0x3B, 0x0D)[:40]))
        bad_bit = nec_frame(0x3B, 0x0D)
        bad_bit[10] = 3000
        self.assertIsNone(decode_nec(bad_bit))


class PulseCollectorTest(unittest.TestCase):
    def feed(self, collector, durations, start_ns):
        results = []
        burst, end_ns = edges(durations, start_ns)
        for level, timestamp in burst:
            result = collector.edge(level, timestamp)
            if result is not None:
                results.append(result)
        return results, end_ns

    def test_frame_then_repeats(self):
        collector = PulseCollector()
        results, end_ns = self.feed(collector, nec_frame(0x3B, 0x12), 0)
        self.assertEqual(results, [(0x3B, 0x12)])

        for _ in range(2):
            results, end_ns = self.feed(
                collector, REPEAT_FRAME, end_ns + 40_000_000
            )
            self.assertEqual(results, [REPEAT])

    def test_recovers_after_a_truncated_frame(self):
        collector = PulseCollector()
        results, end_ns = self.feed(collector, nec_frame(0x3B, 0x12)[:20], 0)
        self.assertEqual(results, [])

        results, _ = self.feed(
            collector, nec_frame(0x04, 0x07), end_ns + 40_000_000
        )
        self.assertEqual(results, [(0x04, 0x07)])


class KeyLookupTest(unittest.TestCase):
    def test_default_remotes(self):
        expected = {
            (0x3B, 0x0D): "up",
            (0x3B, 0x15): "down",
            (0x3B, 0x10): "left",
            (0x3B, 0x12): "right",
            (0x3B, 0x11): "ok",
            (0x04, 0x40): "up",
            (0x04, 0x41): "down",
            (0x04, 0x07): "left",
            (0x04, 0x06): "right",
            (0x04, 0x44): "ok",
        }
        for (address, command), name in expected.items():
            self.assertEqual(key_name(DEFAULT_REMOTES, address, command), name)

    def test_unknown_key_and_remote(self):
        self.assertEqual(key_name(DEFAULT_REMOTES, 0x3B, 0x01), "unknown")
        self.assertEqual(key_name(DEFAULT_REMOTES, 0x77, 0x0D), "unknown")

    def test_address_forms(self):
        self.assertEqual(key_name(DEFAULT_REMOTES, 0x3B00, 0x0D), "up")
        self.assertEqual(key_name(DEFAULT_REMOTES, 0xFB04, 0x44), "ok")


class KeyTrackerTest(unittest.TestCase):
    def test_frame_and_repeat(self):
        tracker = KeyTracker()
        first = tracker.message((0x3B, 0x0D), 10.0)
        self.assertEqual(
            first,
            {
                "key": "up",
                "repeat": False,
                "protocol": "NEC",
                "address": 0x3B,
                "command": 0x0D,
            },
        )
        again = tracker.message(REPEAT, 10.108)
        self.assertEqual(again, dict(first, repeat=True))

    def test_repeat_without_a_recent_frame_is_dropped(self):
        tracker = KeyTracker()
        self.assertIsNone(tracker.message(REPEAT, 1.0))
        tracker.message((0x3B, 0x0D), 2.0)
        self.assertIsNone(tracker.message(REPEAT, 2.5))
        # The stale key must not come back with a later repeat either.
        self.assertIsNone(tracker.message(REPEAT, 2.6))

    def test_invalid_frame_is_dropped(self):
        self.assertIsNone(KeyTracker().message(None, 1.0))


if __name__ == "__main__":
    unittest.main()

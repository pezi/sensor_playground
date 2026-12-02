"""Dependency-free NEC infrared decoding and key lookup.

Kept apart from sensor_node.py so it can be tested (test_nec_decoder.py)
on any machine, without GPIO or transport libraries.

A demodulating receiver such as the Grove Infrared Receiver turns the
38 kHz bursts of a remote into a logic signal: a *mark* while the remote
sends carrier, a *space* while it is silent. The NEC protocol encodes

    full frame   9000 µs mark, 4500 µs space,
                 32 bits  (562 µs mark + 562 µs space = 0,
                           562 µs mark + 1687 µs space = 1), LSB first,
                 562 µs stop mark
    repeat       9000 µs mark, 2250 µs space, 562 µs mark
                 (sent every ~108 ms while the key is held)

The four bytes are address, inverted address, command, inverted command.
Extended NEC remotes use the second byte as the high byte of a 16-bit
address instead of the inverse.
"""

LEADER_MARK_US = 9000
LEADER_SPACE_US = 4500
REPEAT_SPACE_US = 2250
BIT_MARK_US = 562
ZERO_SPACE_US = 562
ONE_SPACE_US = 1687

# Userspace edge timestamps on a loaded board are not as exact as a
# microcontroller's, and receivers stretch marks a little.
TOLERANCE = 0.25

# Leader mark and space, 32 bits of mark + space, stop mark.
FRAME_LENGTH = 2 + 2 * 32 + 1
REPEAT_LENGTH = 3

# A space this long cannot belong to a frame: whatever was collected so
# far is over.
FRAME_GAP_US = 15000

# A repeat frame only counts while the key it repeats is recent. Repeats
# arrive every ~108 ms, so 300 ms tolerates one lost frame.
REPEAT_TIMEOUT_S = 0.3

KEY_NAMES = ("up", "down", "left", "right", "ok")

# address, then the command of each key. The 32-bit codes older tools print
# (e.g. 0xDC23B04F for "up" on the FriendlyARM remote) are these bytes with
# their bits reversed: 0xDC -> 0x3B, 0xB0 -> 0x0D.
DEFAULT_REMOTES = [
    {
        "name": "FriendlyARM",
        "address": 0x3B,
        "up": 0x0D,
        "down": 0x15,
        "left": 0x10,
        "right": 0x12,
        "ok": 0x11,
    },
    {
        "name": "LG TV",
        "address": 0x04,
        "up": 0x40,
        "down": 0x41,
        "left": 0x07,
        "right": 0x06,
        "ok": 0x44,
    },
]

REPEAT = "repeat"


def _near(value, expected):
    return abs(value - expected) <= expected * TOLERANCE


def decode_nec(durations):
    """Decodes one burst of alternating mark/space durations [µs].

    `durations` starts with the leader mark. Returns `(address, command)`
    for a full frame, the constant `REPEAT` for a repeat frame, or None
    if the burst is not valid NEC.
    """
    if len(durations) < REPEAT_LENGTH or not _near(durations[0], LEADER_MARK_US):
        return None

    if len(durations) == REPEAT_LENGTH:
        if _near(durations[1], REPEAT_SPACE_US) and _near(durations[2], BIT_MARK_US):
            return REPEAT
        return None

    if len(durations) != FRAME_LENGTH or not _near(durations[1], LEADER_SPACE_US):
        return None

    value = 0
    for bit in range(32):
        mark = durations[2 + 2 * bit]
        space = durations[3 + 2 * bit]
        if not _near(mark, BIT_MARK_US):
            return None
        if _near(space, ONE_SPACE_US):
            value |= 1 << bit
        elif not _near(space, ZERO_SPACE_US):
            return None
    if not _near(durations[-1], BIT_MARK_US):
        return None

    address_low = value & 0xFF
    address_high = (value >> 8) & 0xFF
    command = (value >> 16) & 0xFF
    command_inverse = (value >> 24) & 0xFF
    if command ^ command_inverse != 0xFF:
        return None
    if address_low ^ address_high == 0xFF:
        return address_low, command
    return address_low | (address_high << 8), command


class PulseCollector:
    """Turns signal edges into NEC frames.

    Feed every edge of the receiver output to `edge()`. The output idles
    high and is low during a mark, so a falling edge starts a mark and a
    rising edge ends one.
    """

    def __init__(self):
        self._durations = []
        self._last_ns = None

    def edge(self, level, timestamp_ns):
        """Handles one edge; returns a `decode_nec` result or None."""
        last_ns = self._last_ns
        self._last_ns = timestamp_ns
        if last_ns is None:
            self._durations = []
            return None
        duration_us = (timestamp_ns - last_ns) / 1000.0

        if level == 0:
            # End of a space. A long one separates two bursts.
            if duration_us > FRAME_GAP_US or not self._durations:
                self._durations = []
            else:
                self._durations.append(duration_us)
            return None

        # End of a mark: the only place a frame can be complete.
        self._durations.append(duration_us)
        count = len(self._durations)
        if count == REPEAT_LENGTH and not _near(
            self._durations[1], LEADER_SPACE_US
        ):
            return self._finish()
        if count >= FRAME_LENGTH:
            return self._finish()
        return None

    def _finish(self):
        result = decode_nec(self._durations)
        self._durations = []
        return result


def _matches_address(remote, address):
    """Whether `address` belongs to `remote`.

    Some decoders report the two address bytes swapped, and extended NEC
    remotes carry a second address byte, so all three forms match.
    """
    expected = remote["address"]
    swapped = ((address << 8) | (address >> 8)) & 0xFFFF
    return expected in (address, swapped, address & 0xFF)


def key_name(remotes, address, command):
    """Name of the key for an address/command pair, or "unknown"."""
    for remote in remotes:
        if not _matches_address(remote, address):
            continue
        for name in KEY_NAMES:
            if remote.get(name) == command:
                return name
    return "unknown"


class KeyTracker:
    """Builds the pushed message for each decoded frame.

    Remembers the last full frame, because a repeat frame carries no code
    of its own: it only says "the same key again".
    """

    def __init__(self, remotes=None):
        self._remotes = remotes or DEFAULT_REMOTES
        self._last = None
        self._last_at = 0.0

    def message(self, decoded, now_s):
        """Returns the payload dict for `decoded`, or None to drop it."""
        if decoded is None:
            return None
        if decoded == REPEAT:
            if self._last is None or now_s - self._last_at > REPEAT_TIMEOUT_S:
                self._last = None
                return None
            self._last_at = now_s
            return dict(self._last, repeat=True)

        address, command = decoded
        self._last = {
            "key": key_name(self._remotes, address, command),
            "repeat": False,
            "protocol": "NEC",
            "address": address,
            "command": command,
        }
        self._last_at = now_s
        return dict(self._last)

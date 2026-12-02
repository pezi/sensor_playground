// NEC infrared protocol decoding and the remote key tables — pure logic
// without any GPIO access, so it is unit-tested on any machine
// (nec_test.go).
//
// One NEC transmission, as the receiver's output shows it (a "mark" is
// the time the 38 kHz carrier is present, a "space" the pause after it):
//
//	leader   9000 µs mark + 4500 µs space
//	32 bits  562 µs mark + 562 µs space (0) or 1687 µs space (1), LSB first
//	stop     562 µs mark
//
// The four bytes are address, ~address, command, ~command. Extended NEC
// replaces the inverted address by a second address byte (16-bit
// address). While a key is held the remote sends a short repeat code
// every ~108 ms instead of the full frame:
//
//	repeat   9000 µs mark + 2250 µs space + 562 µs mark
package main

// -- Timing -------------------------------------------------------------------

const (
	necLeaderMarkUs  = 9000
	necLeaderSpaceUs = 4500
	necRepeatSpaceUs = 2250
	necBitMarkUs     = 562
	necZeroSpaceUs   = 562
	necOneSpaceUs    = 1687

	// Leader mark + leader space + 32 x (mark + space) + stop mark.
	necFramePulses = 2 + 2*32 + 1
	// Leader mark + repeat space + stop mark.
	necRepeatPulses = 3

	// No space inside a frame is longer than the 4.5 ms leader space, so
	// a longer silence ends the burst.
	frameGapNs = 15_000_000
	// A held key repeats every ~108 ms; a repeat code only counts while
	// the previous frame or repeat is this recent.
	repeatWindowNs = 300_000_000
	// Upper bound for one burst — more than any NEC frame needs, so a
	// chatty non-NEC remote cannot grow the buffer without limit.
	maxBurstPulses = 128
)

// near reports whether a measured duration is within ±25 % of the nominal
// one. The tolerance is generous because the receiver module stretches
// marks and shortens spaces a little, and the edges are timestamped on a
// non-realtime Raspberry Pi.
func near(us, nominal uint32) bool {
	return us*4 >= nominal*3 && us*4 <= nominal*5
}

// -- Decoder ------------------------------------------------------------------

type necKind int

const (
	necInvalid necKind = iota // not NEC, or a corrupted frame
	necFrame                  // full frame: Address and Command are set
	necRepeat                 // repeat code of a held key
)

type necResult struct {
	Kind    necKind
	Address int // 8-bit, or 16-bit for extended NEC
	Command int
}

// decodeNEC decodes one burst: the pulse durations in microseconds,
// alternating mark/space and starting with the leader mark.
func decodeNEC(pulses []uint32) necResult {
	invalid := necResult{Kind: necInvalid}
	if len(pulses) < necRepeatPulses || !near(pulses[0], necLeaderMarkUs) {
		return invalid
	}
	if near(pulses[1], necRepeatSpaceUs) {
		if near(pulses[2], necBitMarkUs) {
			return necResult{Kind: necRepeat}
		}
		return invalid
	}
	if !near(pulses[1], necLeaderSpaceUs) || len(pulses) < necFramePulses {
		return invalid
	}

	// 32 bits, LSB first within each of the four bytes.
	var data [4]byte
	for bit := 0; bit < 32; bit++ {
		mark, space := pulses[2+2*bit], pulses[3+2*bit]
		if !near(mark, necBitMarkUs) {
			return invalid
		}
		switch {
		case near(space, necOneSpaceUs):
			data[bit/8] |= 1 << (bit % 8)
		case near(space, necZeroSpaceUs):
		default:
			return invalid
		}
	}
	if !near(pulses[necFramePulses-1], necBitMarkUs) { // stop mark
		return invalid
	}
	if data[2] != ^data[3] {
		return invalid
	}

	address := int(data[0])
	if data[1] != ^data[0] {
		address |= int(data[1]) << 8 // extended NEC: 16-bit address
	}
	return necResult{Kind: necFrame, Address: address, Command: int(data[2])}
}

// -- Burst collector ----------------------------------------------------------

// burstCollector turns the receiver's edge events into bursts of pulse
// durations for decodeNEC. A burst starts with a mark and ends with a
// silence longer than frameGapNs.
type burstCollector struct {
	collecting bool
	lastMark   bool // the last edge started a mark
	lastNs     uint64
	startNs    uint64
	pulses     []uint32
}

// burst is one finished burst and the timestamp of its first edge.
type burst struct {
	Pulses  []uint32
	StartNs uint64
}

// Edge feeds one edge (mark = the carrier appeared) with its kernel
// timestamp. It returns the previous burst when this edge follows a gap.
func (c *burstCollector) Edge(mark bool, tsNs uint64) *burst {
	var finished *burst
	if c.collecting && tsNs-c.lastNs > frameGapNs {
		finished = c.Flush()
	}
	if !c.collecting {
		if mark {
			c.start(tsNs)
		}
		return finished
	}
	if mark == c.lastMark {
		// Two edges of the same direction: one was lost, so the
		// durations no longer alternate — drop the burst.
		c.collecting = false
		if mark {
			c.start(tsNs)
		}
		return finished
	}
	if len(c.pulses) < maxBurstPulses {
		c.pulses = append(c.pulses, uint32((tsNs-c.lastNs)/1000))
	}
	c.lastNs, c.lastMark = tsNs, mark
	return finished
}

func (c *burstCollector) start(tsNs uint64) {
	c.collecting = true
	c.lastMark = true
	c.lastNs, c.startNs = tsNs, tsNs
	c.pulses = nil
}

// Collecting reports whether a burst is in progress (the caller then
// waits for the next edge with the frame gap as timeout).
func (c *burstCollector) Collecting() bool { return c.collecting }

// Flush ends the burst in progress after a silence; nil when there is
// none.
func (c *burstCollector) Flush() *burst {
	if !c.collecting {
		return nil
	}
	c.collecting = false
	if len(c.pulses) == 0 {
		return nil
	}
	return &burst{Pulses: c.pulses, StartNs: c.startNs}
}

// -- Key tables ---------------------------------------------------------------

// Remote maps the NEC codes of one remote control to the five keys. A key
// left out of config.json (nil) never matches.
type Remote struct {
	Name    string `json:"name"`
	Address int    `json:"address"`
	Up      *int   `json:"up"`
	Down    *int   `json:"down"`
	Left    *int   `json:"left"`
	Right   *int   `json:"right"`
	Ok      *int   `json:"ok"`
}

func code(v int) *int { return &v }

// defaultRemotes is the built-in key table, used unless config.json
// brings its own "remotes".
func defaultRemotes() []Remote {
	return []Remote{
		{Name: "FriendlyARM", Address: 0x3B,
			Up: code(0x0D), Down: code(0x15), Left: code(0x10), Right: code(0x12), Ok: code(0x11)},
		{Name: "LG TV", Address: 0x04,
			Up: code(0x40), Down: code(0x41), Left: code(0x07), Right: code(0x06), Ok: code(0x44)},
	}
}

// addressMatches accepts the configured address equal to the decoded
// one, to its byte-swapped form, or to its low byte — so a 16-bit
// extended address can be configured in either byte order or by its
// first byte alone.
func addressMatches(configured, decoded int) bool {
	swapped := (decoded>>8 | decoded<<8) & 0xFFFF
	return configured == decoded || configured == swapped || configured == decoded&0xFF
}

// lookupKey returns the key name for an address/command pair, or
// "unknown".
func lookupKey(remotes []Remote, address, command int) string {
	for _, remote := range remotes {
		if !addressMatches(remote.Address, address) {
			continue
		}
		keys := []struct {
			name string
			code *int
		}{
			{"up", remote.Up}, {"down", remote.Down}, {"left", remote.Left},
			{"right", remote.Right}, {"ok", remote.Ok},
		}
		for _, key := range keys {
			if key.code != nil && *key.code == command {
				return key.name
			}
		}
	}
	return "unknown"
}

// -- Key events ---------------------------------------------------------------

// KeyEvent is the JSON message pushed per key event.
type KeyEvent struct {
	Key      string `json:"key"`
	Repeat   bool   `json:"repeat"`
	Protocol string `json:"protocol"`
	Address  int    `json:"address"`
	Command  int    `json:"command"`
}

// keyTracker turns decoded bursts into key events and resolves repeat
// codes, which carry no data of their own, to the last full frame.
type keyTracker struct {
	remotes  []Remote
	haveLast bool
	last     KeyEvent
	lastNs   uint64 // start of the last frame or accepted repeat
}

// Handle returns the event to push for one decoded burst, or nil — for
// an invalid burst, and for a repeat code without a full frame (or
// repeat) in the last 300 ms.
func (t *keyTracker) Handle(result necResult, tsNs uint64) *KeyEvent {
	switch result.Kind {
	case necFrame:
		t.last = KeyEvent{
			Key:      lookupKey(t.remotes, result.Address, result.Command),
			Protocol: "NEC",
			Address:  result.Address,
			Command:  result.Command,
		}
		t.haveLast = true
		t.lastNs = tsNs
		event := t.last
		return &event
	case necRepeat:
		if !t.haveLast || tsNs-t.lastNs > repeatWindowNs {
			return nil
		}
		t.lastNs = tsNs
		event := t.last
		event.Repeat = true
		return &event
	}
	return nil
}

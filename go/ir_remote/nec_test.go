package main

import (
	"encoding/json"
	"reflect"
	"testing"
)

// synthFrame builds the pulse durations of one NEC frame from its four
// bytes (LSB first, as on the air).
func synthFrame(data [4]byte) []uint32 {
	pulses := []uint32{necLeaderMarkUs, necLeaderSpaceUs}
	for bit := 0; bit < 32; bit++ {
		space := uint32(necZeroSpaceUs)
		if data[bit/8]>>(bit%8)&1 == 1 {
			space = necOneSpaceUs
		}
		pulses = append(pulses, necBitMarkUs, space)
	}
	return append(pulses, necBitMarkUs) // stop mark
}

// synthFrameMSB builds a frame from the 32 bits in transmission order,
// written MSB first — the form most IR code lists use.
func synthFrameMSB(word uint32) []uint32 {
	pulses := []uint32{necLeaderMarkUs, necLeaderSpaceUs}
	for bit := 31; bit >= 0; bit-- {
		space := uint32(necZeroSpaceUs)
		if word>>bit&1 == 1 {
			space = necOneSpaceUs
		}
		pulses = append(pulses, necBitMarkUs, space)
	}
	return append(pulses, necBitMarkUs)
}

func scaled(pulses []uint32, percent uint32) []uint32 {
	out := make([]uint32, len(pulses))
	for i, us := range pulses {
		out[i] = us * percent / 100
	}
	return out
}

// FriendlyARM "up": address 0x3B, command 0x0D.
var friendlyArmUp = [4]byte{0x3B, 0xC4, 0x0D, 0xF2}

func TestDecodeFrame(t *testing.T) {
	pulses := synthFrame(friendlyArmUp)
	if len(pulses) != necFramePulses {
		t.Fatalf("synthesised %d pulses, want %d", len(pulses), necFramePulses)
	}
	// Cross-check: the same frame written MSB first is 0xDC23B04F.
	if !reflect.DeepEqual(pulses, synthFrameMSB(0xDC23B04F)) {
		t.Fatal("frame 3B C4 0D F2 does not match its MSB-first form 0xDC23B04F")
	}
	want := necResult{Kind: necFrame, Address: 0x3B, Command: 0x0D}
	if got := decodeNEC(pulses); got != want {
		t.Errorf("decodeNEC(FriendlyARM up) = %+v, want %+v", got, want)
	}
	if key := lookupKey(defaultRemotes(), 0x3B, 0x0D); key != "up" {
		t.Errorf("lookupKey(0x3B, 0x0D) = %q, want \"up\"", key)
	}
}

// The ±25 % tolerance: a uniformly stretched or compressed frame still
// decodes at ±20 %, but not at ±40 %.
func TestDecodeTolerance(t *testing.T) {
	pulses := synthFrame(friendlyArmUp)
	for _, percent := range []uint32{80, 120} {
		if got := decodeNEC(scaled(pulses, percent)); got.Kind != necFrame || got.Address != 0x3B || got.Command != 0x0D {
			t.Errorf("frame scaled to %d %%: %+v, want the frame", percent, got)
		}
	}
	for _, percent := range []uint32{60, 140} {
		if got := decodeNEC(scaled(pulses, percent)); got.Kind != necInvalid {
			t.Errorf("frame scaled to %d %%: %+v, want invalid", percent, got)
		}
	}
}

func TestDecodeRepeat(t *testing.T) {
	if got := decodeNEC([]uint32{9000, 2250, 562}); got.Kind != necRepeat {
		t.Errorf("decodeNEC(repeat) = %+v, want a repeat", got)
	}
	if got := decodeNEC([]uint32{9100, 2180, 610}); got.Kind != necRepeat {
		t.Errorf("decodeNEC(repeat, real-world timing) = %+v, want a repeat", got)
	}
}

func TestDecodeCorrupted(t *testing.T) {
	good := synthFrame(friendlyArmUp)

	flipped := append([]uint32(nil), good...)
	flipped[3+2*17] = necOneSpaceUs // command bit 1: 0 -> 1, inverse byte unchanged
	badBitSpace := append([]uint32(nil), good...)
	badBitSpace[3+2*5] = 1100 // neither a 0 nor a 1
	badBitMark := append([]uint32(nil), good...)
	badBitMark[2+2*9] = 1200

	cases := []struct {
		name   string
		pulses []uint32
	}{
		{"command does not match its inverse", flipped},
		{"bit space between 0 and 1", badBitSpace},
		{"bit mark too long", badBitMark},
		{"truncated frame", good[:40]},
		{"stop mark missing", good[:necFramePulses-1]},
		{"wrong leader mark", append([]uint32{4500}, good[1:]...)},
		{"wrong leader space", append([]uint32{9000, 9000}, good[2:]...)},
		{"repeat without stop mark", []uint32{9000, 2250}},
		{"empty", nil},
	}
	for _, c := range cases {
		if got := decodeNEC(c.pulses); got.Kind != necInvalid {
			t.Errorf("%s: decodeNEC = %+v, want invalid", c.name, got)
		}
	}
}

// Extended NEC: the second byte is not the inverse of the first, so both
// form a 16-bit address — which matches a configured address in either
// byte order, or its low byte alone.
func TestExtendedAddress(t *testing.T) {
	got := decodeNEC(synthFrame([4]byte{0x04, 0x12, 0x44, 0xBB}))
	want := necResult{Kind: necFrame, Address: 0x1204, Command: 0x44}
	if got != want {
		t.Fatalf("decodeNEC(extended) = %+v, want %+v", got, want)
	}
	for _, configured := range []int{0x1204, 0x0412, 0x04} {
		if !addressMatches(configured, 0x1204) {
			t.Errorf("addressMatches(0x%04X, 0x1204) = false, want true", configured)
		}
	}
	for _, configured := range []int{0x12, 0x3B, 0x1205} {
		if addressMatches(configured, 0x1204) {
			t.Errorf("addressMatches(0x%04X, 0x1204) = true, want false", configured)
		}
	}
	if key := lookupKey(defaultRemotes(), 0x1204, 0x44); key != "ok" {
		t.Errorf("lookupKey(0x1204, 0x44) = %q, want \"ok\" (LG TV by low byte)", key)
	}
}

func TestLookupKey(t *testing.T) {
	cases := []struct {
		address, command int
		want             string
	}{
		{0x3B, 0x0D, "up"}, {0x3B, 0x15, "down"}, {0x3B, 0x10, "left"},
		{0x3B, 0x12, "right"}, {0x3B, 0x11, "ok"},
		{0x04, 0x40, "up"}, {0x04, 0x41, "down"}, {0x04, 0x07, "left"},
		{0x04, 0x06, "right"}, {0x04, 0x44, "ok"},
		{0x3B, 0x40, "unknown"}, // LG command on the FriendlyARM address
		{0x04, 0x0D, "unknown"}, // and vice versa
		{0x55, 0x0D, "unknown"}, // foreign remote
	}
	for _, c := range cases {
		if got := lookupKey(defaultRemotes(), c.address, c.command); got != c.want {
			t.Errorf("lookupKey(0x%02X, 0x%02X) = %q, want %q", c.address, c.command, got, c.want)
		}
	}
	// A key left out of a configured remote never matches (not even
	// command 0).
	partial := []Remote{{Name: "partial", Address: 0x10, Up: code(0x01)}}
	if got := lookupKey(partial, 0x10, 0x00); got != "unknown" {
		t.Errorf("lookupKey(partial remote, command 0) = %q, want \"unknown\"", got)
	}
}

// "remotes" in config.json replaces the built-in table.
func TestRemotesFromConfig(t *testing.T) {
	cfg := Config{Remotes: defaultRemotes()}
	data := `{"remotes": [{"name": "Mine", "address": 128, "up": 1, "down": 2, "left": 3, "right": 4, "ok": 5}]}`
	if err := json.Unmarshal([]byte(data), &cfg); err != nil {
		t.Fatal(err)
	}
	if len(cfg.Remotes) != 1 || cfg.Remotes[0].Name != "Mine" {
		t.Fatalf("remotes = %+v, want only the configured one", cfg.Remotes)
	}
	if got := lookupKey(cfg.Remotes, 128, 5); got != "ok" {
		t.Errorf("lookupKey(configured remote) = %q, want \"ok\"", got)
	}
	if got := lookupKey(cfg.Remotes, 0x3B, 0x0D); got != "unknown" {
		t.Errorf("lookupKey(built-in remote after override) = %q, want \"unknown\"", got)
	}
}

// Repeat codes carry the last full frame, and only while it is recent.
func TestKeyTracker(t *testing.T) {
	const ms = 1_000_000
	frame := necResult{Kind: necFrame, Address: 0x3B, Command: 0x0D}
	repeat := necResult{Kind: necRepeat}
	tracker := keyTracker{remotes: defaultRemotes()}

	if got := tracker.Handle(repeat, 1000*ms); got != nil {
		t.Errorf("repeat without a frame: %+v, want nil", got)
	}
	if got := tracker.Handle(necResult{Kind: necInvalid}, 1050*ms); got != nil {
		t.Errorf("invalid burst: %+v, want nil", got)
	}

	want := KeyEvent{Key: "up", Repeat: false, Protocol: "NEC", Address: 0x3B, Command: 0x0D}
	if got := tracker.Handle(frame, 2000*ms); got == nil || *got != want {
		t.Fatalf("frame: %+v, want %+v", got, want)
	}
	// A held key: repeats every 108 ms keep the window open.
	want.Repeat = true
	for i := uint64(1); i <= 5; i++ {
		if got := tracker.Handle(repeat, (2000+108*i)*ms); got == nil || *got != want {
			t.Fatalf("repeat %d: %+v, want %+v", i, got, want)
		}
	}
	// 300 ms after the last repeat is still inside the window, later is not.
	if got := tracker.Handle(repeat, (2540+300)*ms); got == nil {
		t.Error("repeat 300 ms after the previous one: nil, want the event")
	}
	if got := tracker.Handle(repeat, (2840+301)*ms); got != nil {
		t.Errorf("repeat 301 ms after the previous one: %+v, want nil", got)
	}
	// ... and a dropped repeat does not reopen the window.
	if got := tracker.Handle(repeat, (3141+108)*ms); got != nil {
		t.Errorf("repeat after a dropped repeat: %+v, want nil", got)
	}

	// Unknown keys are still events.
	unknown := tracker.Handle(necResult{Kind: necFrame, Address: 0x55, Command: 0x99}, 5000*ms)
	if unknown == nil || unknown.Key != "unknown" || unknown.Address != 0x55 || unknown.Command != 0x99 {
		t.Errorf("unknown key: %+v, want an \"unknown\" event with its codes", unknown)
	}
}

// feed turns pulse durations back into edge events starting at startNs
// and returns the bursts the collector finished meanwhile.
func feed(c *burstCollector, pulses []uint32, startNs uint64) (finished []*burst, endNs uint64) {
	ts := startNs
	mark := true
	if b := c.Edge(mark, ts); b != nil {
		finished = append(finished, b)
	}
	for _, us := range pulses {
		ts += uint64(us) * 1000
		mark = !mark
		if b := c.Edge(mark, ts); b != nil {
			finished = append(finished, b)
		}
	}
	return finished, ts
}

// The collector splits the edge stream into bursts at gaps > 15 ms —
// either seen as the next burst's first edge or as a read timeout
// (Flush).
func TestBurstCollector(t *testing.T) {
	var c burstCollector
	frame := synthFrame(friendlyArmUp)
	repeat := []uint32{9000, 2250, 562}

	if c.Edge(false, 500) != nil || c.Collecting() {
		t.Fatal("a space edge while idle must not start a burst")
	}

	finished, end := feed(&c, frame, 1_000_000)
	if len(finished) != 0 || !c.Collecting() {
		t.Fatalf("frame in progress: finished %d bursts, collecting %v", len(finished), c.Collecting())
	}
	// The repeat code starts ~40 ms later: its first edge ends the frame.
	repeatStart := end + 40_000_000
	finished, _ = feed(&c, repeat, repeatStart)
	if len(finished) != 1 || finished[0].StartNs != 1_000_000 || !reflect.DeepEqual(finished[0].Pulses, frame) {
		t.Fatalf("frame burst = %+v, want the %d synthesised pulses from 1 ms", finished, len(frame))
	}
	if got := decodeNEC(finished[0].Pulses); got.Kind != necFrame || got.Command != 0x0D {
		t.Errorf("collected frame decodes to %+v", got)
	}
	// Silence: the read times out and the repeat burst is flushed.
	b := c.Flush()
	if b == nil || b.StartNs != repeatStart || !reflect.DeepEqual(b.Pulses, repeat) {
		t.Fatalf("flushed burst = %+v, want the repeat code", b)
	}
	if c.Collecting() || c.Flush() != nil {
		t.Error("collector not idle after Flush")
	}

	// A lost edge (two space edges in a row) drops the burst.
	c.Edge(true, 0)
	c.Edge(false, 9_000_000)
	c.Edge(false, 9_500_000)
	if c.Collecting() {
		t.Error("burst survived two space edges in a row")
	}
}

// The wire format, field order included.
func TestKeyEventJSON(t *testing.T) {
	data, err := json.Marshal(KeyEvent{Key: "up", Protocol: "NEC", Address: 59, Command: 13})
	if err != nil {
		t.Fatal(err)
	}
	want := `{"key":"up","repeat":false,"protocol":"NEC","address":59,"command":13}`
	if string(data) != want {
		t.Errorf("JSON = %s, want %s", data, want)
	}
	// The emulation cycle: up, right, down, left, ok on the FriendlyARM
	// remote, consistent with the built-in key table.
	var keys []string
	for _, event := range emulatedKeys {
		keys = append(keys, event.Key)
		if got := lookupKey(defaultRemotes(), event.Address, event.Command); got != event.Key {
			t.Errorf("emulated %q has the codes of %q", event.Key, got)
		}
	}
	if !reflect.DeepEqual(keys, []string{"up", "right", "down", "left", "ok"}) {
		t.Errorf("emulation cycle = %v", keys)
	}
}

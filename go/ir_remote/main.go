// Sensor Playground Sensor Node — Grove Infrared Receiver (Go, push)
//
// A *push* node for the Grove Infrared Receiver, a 38 kHz remote-control
// receiver on one digital GPIO pin. It decodes the NEC protocol and
// pushes one JSON message per key event:
//
//	{"key":"up","repeat":false,"protocol":"NEC","address":59,"command":13}
//
// "key" is one of up, down, left, right, ok — or unknown for a key that
// is in no key table (it is still pushed with its address/command, and
// logged, so a new remote can be added to "remotes" in config.json).
// "repeat" is true for the repeat codes a remote sends while a key is
// held. Nothing is sent when a client connects — there is no state.
//
// The receiver's output idles HIGH and is LOW while it sees the IR
// carrier. The pulse widths are timed via kernel-timestamped GPIO edge
// events (character device, see ../common) — a NEC bit is a 562 µs or a
// 1687 µs pause, far below the jitter of a userspace polling loop.
//
//   - WebSocket server (ws://) on port 9132 + UDP discovery on port 9133
//   - BLE is not supported in this port; "transport": "ble" falls back to
//     the WebSocket with a warning (use the Python or Rust node for BLE).
//
// Set "emulation": true in config.json to generate key events without
// the sensor hardware.
//
// Usage:
//
//	cp config.example.json config.json   # edit with your settings
//	./sensor_node_ir_remote
package main

import (
	"errors"
	"fmt"
	"os"
	"os/signal"
	"syscall"
	"time"

	"sensorplayground/common"
)

const (
	// Wait this long for the next edge while idle (only bounds the loop).
	idleTimeout = time.Second
	// Shorter bursts are noise (sunlight, fluorescent lamps) rather than
	// another remote's protocol — not worth a log line.
	minLoggedBurst = 10
	// Emulation: one key event per second.
	emulationInterval = time.Second
)

type Config struct {
	APIKey     string   `json:"api_key"`
	Hostname   string   `json:"hostname"`
	SensorName string   `json:"sensor_name"`
	GpioChip   string   `json:"gpio_chip"`
	Pin        *int     `json:"pin"`
	Remotes    []Remote `json:"remotes"`
	Transport  string   `json:"transport"`
	Emulation  bool     `json:"emulation"`
}

// -- Receivers ----------------------------------------------------------------

// Receiver delivers key events until the process ends.
type Receiver interface {
	Run(emit func(KeyEvent))
	Close() error
}

// gpioReceiver decodes the receiver module's output from the edge events
// of a GPIO character-device line. The line is requested active-low
// (with the internal pull-up, so it idles defined), which makes a rising
// event the start of a mark.
type gpioReceiver struct {
	line    *common.GpioLine
	tracker keyTracker
}

func (r *gpioReceiver) Run(emit func(KeyEvent)) {
	var collector burstCollector
	for {
		timeout := idleTimeout
		if collector.Collecting() {
			timeout = frameGapNs * time.Nanosecond
		}
		event, err := r.line.ReadEvent(timeout)
		if err != nil {
			if !errors.Is(err, syscall.EINTR) {
				fmt.Println("GPIO read failed:", err)
				time.Sleep(time.Second)
			}
			continue
		}
		var finished *burst
		if event == nil {
			finished = collector.Flush() // silence: the burst is complete
		} else {
			finished = collector.Edge(event.Rising, event.TimestampNs)
		}
		if finished != nil {
			r.handleBurst(finished, emit)
		}
	}
}

func (r *gpioReceiver) handleBurst(b *burst, emit func(KeyEvent)) {
	result := decodeNEC(b.Pulses)
	if result.Kind == necInvalid {
		if len(b.Pulses) >= minLoggedBurst {
			fmt.Printf("Ignored IR burst (%d pulses): not a valid NEC frame\n", len(b.Pulses))
		}
		return
	}
	event := r.tracker.Handle(result, b.StartNs)
	if event == nil {
		return
	}
	logEvent(*event)
	emit(*event)
}

func (r *gpioReceiver) Close() error { return r.line.Close() }

// logEvent prints each key press (not the repeats of a held key). An
// unknown key is printed with its codes, ready for "remotes" in
// config.json.
func logEvent(event KeyEvent) {
	if event.Repeat {
		return
	}
	if event.Key == "unknown" {
		fmt.Printf("Unknown key: NEC address %d (0x%02X), command %d (0x%02X) — add it to \"remotes\" in config.json\n",
			event.Address, event.Address, event.Command, event.Command)
		return
	}
	fmt.Printf("key: %s (NEC address 0x%02X, command 0x%02X)\n", event.Key, event.Address, event.Command)
}

// emulatedReceiver generates key events without hardware: it cycles
// through up, right, down, left, ok on the FriendlyARM remote, one key
// press per second.
type emulatedReceiver struct{}

// emulatedKeys is the emulation cycle with the FriendlyARM command codes.
var emulatedKeys = []KeyEvent{
	{Key: "up", Protocol: "NEC", Address: 0x3B, Command: 0x0D},
	{Key: "right", Protocol: "NEC", Address: 0x3B, Command: 0x12},
	{Key: "down", Protocol: "NEC", Address: 0x3B, Command: 0x15},
	{Key: "left", Protocol: "NEC", Address: 0x3B, Command: 0x10},
	{Key: "ok", Protocol: "NEC", Address: 0x3B, Command: 0x11},
}

func (emulatedReceiver) Run(emit func(KeyEvent)) {
	for i := 0; ; i++ {
		time.Sleep(emulationInterval)
		event := emulatedKeys[i%len(emulatedKeys)]
		logEvent(event)
		emit(event)
	}
}
func (emulatedReceiver) Close() error { return nil }

// -- Main --------------------------------------------------------------------

func main() {
	cfg := Config{SensorName: "IR_REMOTE", GpioChip: "/dev/gpiochip0", Remotes: defaultRemotes(), Transport: "wifi"}
	if err := common.LoadJSONConfig(&cfg); err != nil {
		fmt.Println("Error:", err)
		os.Exit(1)
	}
	if cfg.APIKey == "" {
		fmt.Println("Error: config.json: api_key is required")
		os.Exit(1)
	}
	cfg.Hostname = common.HostnameOr(cfg.Hostname)

	var receiver Receiver
	if cfg.Emulation {
		fmt.Println("Emulation mode: generating IR remote key events without hardware")
		receiver = emulatedReceiver{}
	} else {
		if cfg.Pin == nil {
			fmt.Println("Error: config.json: pin is required")
			os.Exit(1)
		}
		fmt.Printf("Initializing infrared receiver on GPIO %d...\n", *cfg.Pin)
		line, err := common.OpenEventLine(cfg.GpioChip, *cfg.Pin, true, true, false)
		if err != nil {
			fmt.Println("Error:", err)
			os.Exit(1)
		}
		for _, remote := range cfg.Remotes {
			fmt.Printf("Remote: %s (NEC address 0x%02X)\n", remote.Name, remote.Address)
		}
		receiver = &gpioReceiver{line: line, tracker: keyTracker{remotes: cfg.Remotes}}
	}

	// Release the GPIO line on shutdown.
	signals := make(chan os.Signal, 1)
	signal.Notify(signals, os.Interrupt, syscall.SIGTERM)
	go func() {
		<-signals
		receiver.Close()
		fmt.Println("Stopped.")
		os.Exit(0)
	}()

	if cfg.Transport == "ble" {
		fmt.Println("Warning: BLE transport is not supported in the Go port, using wifi.")
	}

	// Pure event node: nothing is sent when a client connects.
	server := common.NewWsServer(cfg.APIKey, nil, nil)

	go func() {
		err := common.RunDiscoveryListener(cfg.SensorName, cfg.Hostname, common.WSPort, nil)
		if err != nil {
			fmt.Println("UDP discovery failed:", err)
		}
	}()
	go receiver.Run(func(event KeyEvent) { server.Broadcast(event) })
	if err := server.ListenAndServe(); err != nil {
		fmt.Println("Error:", err)
		os.Exit(1)
	}
}

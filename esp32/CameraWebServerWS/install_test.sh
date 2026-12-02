#!/usr/bin/env bash
# Compile and upload the CameraWebServerWS sketch to an ESP32-CAM board
# using a LOWER upload baud rate.
#
# Use this instead of install.sh when the upload fails or stalls at the
# default 460800 baud (long/cheap USB cables, USB-to-serial adapters that
# do not cope with high speeds, unstable connections).
#
# Usage: ./install_text.sh <serial-port> [baud]
#   serial-port  device path of the connected board,
#                e.g. /dev/cu.usbserial-0001
#   baud         optional upload speed, default 115200
#                (other common values: 230400, 57600)
#
# The camera node is Wi-Fi only (video over BLE is infeasible), so unlike
# the sensor sketches there is no transport argument.

set -euo pipefail

SKETCH_DIR="$(cd "$(dirname "$0")" && pwd)"
# AI-Thinker ESP32-CAM board definition: PSRAM enabled and a 3 MB app
# partition, both of which the camera + WebSockets build needs. For other
# camera boards use e.g. esp32:esp32:esp32:PartitionScheme=huge_app.
FQBN="esp32:esp32:esp32cam"

# The esp32cam board definition has no "Upload Speed" menu, so the baud
# rate is overridden via an upload property instead of an FQBN option.
UPLOAD_SPEED="${2:-115200}"

if [ $# -lt 1 ] || [ $# -gt 2 ]; then
  echo "Usage: $0 <serial-port> [baud]" >&2
  exit 1
fi

PORT="$1"

if [ ! -e "$PORT" ]; then
  echo "Serial port '$PORT' not found." >&2
  exit 1
fi

if ! [[ "$UPLOAD_SPEED" =~ ^[0-9]+$ ]]; then
  echo "Invalid baud rate '$UPLOAD_SPEED' (expected a number, e.g. 115200)." >&2
  exit 1
fi

if [ ! -f "$SKETCH_DIR/secrets.h" ]; then
  cp "$SKETCH_DIR/secrets.h.example" "$SKETCH_DIR/secrets.h"
  echo "Created secrets.h from secrets.h.example." >&2
  echo "Edit $SKETCH_DIR/secrets.h (Wi-Fi credentials, API key) and re-run." >&2
  exit 1
fi

arduino-cli core update-index
arduino-cli core install esp32:esp32
arduino-cli lib install "ArduinoJson" "WebSockets"

arduino-cli compile -b "$FQBN" "$SKETCH_DIR"

echo "Uploading at $UPLOAD_SPEED baud ..."
arduino-cli upload -p "$PORT" --fqbn "$FQBN" \
  --upload-property "upload.speed=$UPLOAD_SPEED" \
  "$SKETCH_DIR"

echo "Upload finished (CameraWebServerWS, $UPLOAD_SPEED baud)."
echo "Monitor with: arduino-cli monitor -p $PORT --config baudrate=115200"

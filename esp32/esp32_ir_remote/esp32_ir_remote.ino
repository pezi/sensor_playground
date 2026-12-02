/*
 * Sensor Playground Sensor Node — ESP32 Grove Infrared Receiver (push)
 *
 * Turns an ordinary infrared remote control into an input device for the
 * Sensor Playground app. The Grove Infrared Receiver is a 38 kHz
 * demodulating receiver on one digital pin; the IRremote library decodes
 * the frames, and this node pushes one JSON message per received frame:
 *
 *     {"key":"up","repeat":false,"protocol":"NEC","address":59,"command":13}
 *
 *   key      up | down | left | right | ok for the remotes in the key table
 *            below, "unknown" for every other key
 *   repeat   true for the repeat frames a remote sends while a key is held
 *   address  device address of the remote      (as IRremote reports it)
 *   command  command code of the key           (as IRremote reports it)
 *
 * Unknown keys are pushed too, and every frame is printed on the Serial
 * Monitor, so the codes of your own remote can be read off and added to the
 * key table. In the app the direction keys move a block and OK changes its
 * color for a moment.
 *
 * Unlike the contact nodes there is no state to report: nothing is sent
 * when a client connects, only when a key arrives.
 *
 * Transport is chosen at compile time via ACTIVE_TRANSPORT:
 *   TRANSPORT_WIFI — WebSocket server on port 9132 (ws://, X-Api-Key header)
 *                    + UDP discovery on port 9133 (SENSOR_TESTER contract)
 *   TRANSPORT_BLE  — BLE GATT service; the app writes the API key to
 *                    AUTH_CHAR_UUID, then subscribes to DATA_CHAR_UUID; each
 *                    key arrives as one notify.
 *
 * Required Libraries:
 *   IRremote (by Armin Joachimsmeyer, version 4.x), ArduinoJson, and for
 *   TRANSPORT_WIFI: WiFi, WiFiUdp, WebSockets (by Markus Sattler /
 *   Links2004). (BLE uses the ESP32 core's built-in BLE stack.)
 *   Seeed's wiki uses IRLib2, which does not support the ESP32.
 */

// ============================================================
//  SENSOR CONFIGURATION
// ============================================================
#define SENSOR_NAME "IR_REMOTE"
// GPIO the Grove signal (yellow) wire is connected to. Power the module
// from 3V3, not 5 V: its output follows the supply voltage.
const int PIN_IR_RECEIVER = 4;

// Debug output on the Serial Monitor (115200 baud). Set to 0 once the remote
// works.
//   - every received burst is printed with its raw code and pulse timings,
//     including bursts no protocol decoder recognizes (which are otherwise
//     dropped silently)
//   - every 5 seconds a status line shows the level of the signal pin and
//     how many bursts arrived, to tell "no signal at all" (wiring, pin)
//     from "signal, but not decoded"
#define DEBUG_IR 0

// --- Transport selection (change this line) ---
#define TRANSPORT_WIFI 0
#define TRANSPORT_BLE  1
#ifndef ACTIVE_TRANSPORT
#define ACTIVE_TRANSPORT TRANSPORT_BLE
#endif

#include <ArduinoJson.h>
#include <IRremote.hpp>
#include "secrets.h"

// ============================================================
//  KEY TABLE — one row per remote control
// ============================================================
//
// Older tools print a key as one 32-bit code, e.g. 0xDC23B04F. Such a code
// is address, inverted address, command, inverted command, each byte with
// its bits in reverse order. IRremote 4.x reports address and command
// separately and already bit-reversed:
//
//     0xDC23B04F -> address 0xDC -> 0x3B, command 0xB0 -> 0x0D
//
// To add a remote, press its keys, read "address" and "command" from the
// Serial Monitor (or from the app, which shows them for unknown keys) and
// add a row. A key the remote does not have is -1.
struct Remote {
  const char* name;
  uint16_t address;
  int16_t up;
  int16_t down;
  int16_t left;
  int16_t right;
  int16_t ok;
};

const Remote kRemotes[] = {
    // 0xDC23B04F up, 0xDC23A857 down, 0xDC2308F7 left, 0xDC2348B7 right,
    // 0xDC238877 ok
    {"FriendlyARM", 0x3B, 0x0D, 0x15, 0x10, 0x12, 0x11},
    // 0x20DF02FD up, 0x20DF827D down, 0x20DFE01F left, 0x20DF609F right,
    // 0x20DF22DD ok
    {"LG TV", 0x04, 0x40, 0x41, 0x07, 0x06, 0x44},
};

#if ACTIVE_TRANSPORT == TRANSPORT_WIFI
  #include <WiFi.h>
  #include "../common/sensor_wifi_runtime.h"
  #include <WiFiUdp.h>
  #include <WebSocketsServer.h>
#else
  #include <BLEDevice.h>
  #include <BLEServer.h>
  #include <BLEUtils.h>
  #include <BLE2902.h>
  #include "../common/sensor_ble_framing.h"

  // Shared Sensor Playground GATT contract (must match the app's BleUuids).
  #define SERVICE_UUID   "d1a51b00-0001-4a7e-9b3c-0a1b2c3d4e5f"
  #define DATA_CHAR_UUID "d1a51b00-0002-4a7e-9b3c-0a1b2c3d4e5f"
  #define AUTH_CHAR_UUID "d1a51b00-0003-4a7e-9b3c-0a1b2c3d4e5f"
#endif

void transportPublish(const String& json);

// Some remotes send the address with its two bytes swapped, and extended
// NEC remotes carry a second address byte, so all three forms match.
bool hasAddress(const Remote& remote, uint16_t address) {
  const uint16_t swapped = static_cast<uint16_t>((address << 8) | (address >> 8));
  return address == remote.address || swapped == remote.address ||
         (address & 0xFF) == remote.address;
}

// Name of the key for an address/command pair, "unknown" if no remote in
// the table has it.
const char* keyName(uint16_t address, uint16_t command) {
  for (const Remote& remote : kRemotes) {
    if (!hasAddress(remote, address)) continue;
    if (command == remote.up) return "up";
    if (command == remote.down) return "down";
    if (command == remote.left) return "left";
    if (command == remote.right) return "right";
    if (command == remote.ok) return "ok";
  }
  return "unknown";
}

// Returns the payload string for one received frame.
String keyJson(const IRData& data) {
  const bool repeat =
      data.flags & (IRDATA_FLAGS_IS_REPEAT | IRDATA_FLAGS_IS_AUTO_REPEAT);
  // NEC2 is NEC with full frames as repeats; the app need not tell them
  // apart.
  const decode_type_t protocol = data.protocol == NEC2 ? NEC : data.protocol;

  StaticJsonDocument<192> doc;
  doc["key"] = keyName(data.address, data.command);
  doc["repeat"] = repeat;
  doc["protocol"] = String(getProtocolString(protocol));
  doc["address"] = data.address;
  doc["command"] = data.command;
  String out;
  serializeJson(doc, out);
  return out;
}

#if ACTIVE_TRANSPORT == TRANSPORT_WIFI
// ============================================================
//  WIFI TRANSPORT (WebSocket push + UDP discovery)
// ============================================================
const int WS_PORT  = 9132;
const int UDP_PORT = 9133;

WiFiUDP udp;
WebSocketsServer webSocket = WebSocketsServer(WS_PORT);

// Clients must present this header on the WebSocket handshake.
const char* MANDATORY_HEADERS[] = {"X-Api-Key"};
const size_t MANDATORY_HEADER_COUNT = 1;

bool validateApiKey(String headerName, String headerValue) {
  if (headerName.equalsIgnoreCase("X-Api-Key")) {
    headerValue.trim();
    return headerValue == String(API_KEY);
  }
  return true;
}

void webSocketEvent(uint8_t num, WStype_t type, uint8_t* payload, size_t len) {
  switch (type) {
    case WStype_CONNECTED:
      Serial.printf("[%u] Client connected\n", num);
      break;
    case WStype_DISCONNECTED:
      Serial.printf("[%u] Client disconnected\n", num);
      break;
    default:
      break;
  }
}

void transportSetup() {
  if (!connectSensorWifi(WIFI_SSID, WIFI_PASS)) {
    Serial.println("Restarting after WiFi setup failure");
    delay(1000);
    ESP.restart();
  }

  webSocket.begin();
  webSocket.onEvent(webSocketEvent);
  webSocket.onValidateHttpHeader(validateApiKey, MANDATORY_HEADERS,
                                 MANDATORY_HEADER_COUNT);

  udp.begin(UDP_PORT);
  Serial.println("WebSocket on port 9132, UDP on port 9133");
}

void handleUdpDiscovery() {
  int packetSize = udp.parsePacket();
  if (!packetSize) return;

  char buffer[64];
  int len = udp.read(buffer, sizeof(buffer) - 1);
  buffer[len] = '\0';
  if (strstr(buffer, "SENSOR_TESTER") == NULL) return;

  // A remote-control node has no live readings to advertise, only its
  // identity.
  StaticJsonDocument<256> doc;
  doc["type"] = SENSOR_NAME;
  doc["host"] = HOSTNAME;
  doc["ip"]   = WiFi.localIP().toString();
  doc["port"] = WS_PORT;
  String json;
  serializeJson(doc, json);

  udp.beginPacket(udp.remoteIP(), udp.remotePort());
  udp.print(json);
  udp.endPacket();
}

void transportLoop() {
  if (!sensorWifiReady()) {
    delay(10);
    return;
  }
  webSocket.loop();
  handleUdpDiscovery();
}

void transportPublish(const String& json) {
  if (webSocket.connectedClients() == 0) return;
  // broadcastTXT takes String& (an lvalue), so copy the payload.
  String out = json;
  webSocket.broadcastTXT(out);
}

#else
// ============================================================
//  BLE TRANSPORT (notify per key)
// ============================================================
BLECharacteristic* dataChar = nullptr;
bool deviceConnected = false;
bool authed = false;

class ServerCallbacks : public BLEServerCallbacks {
  void onConnect(BLEServer* server) override { deviceConnected = true; }
  void onDisconnect(BLEServer* server) override {
    deviceConnected = false;
    authed = false;
    server->getAdvertising()->start();  // allow the next client to find us
  }
};

// Client must write the shared API key here before data is served.
class AuthCallbacks : public BLECharacteristicCallbacks {
  void onWrite(BLECharacteristic* characteristic) override {
    String val = characteristic->getValue();
    while (val.length() > 0 && (val[val.length() - 1] == '\0' || val[val.length() - 1] == '\r' || val[val.length() - 1] == '\n')) {
      val.remove(val.length() - 1);
    }
    authed = (val == API_KEY);
    Serial.println(authed ? "Client authorized" : "Bad API key");
  }
};

// A key press is an event, not a state: a read never has anything to serve.
class DataCallbacks : public BLECharacteristicCallbacks {
  void onRead(BLECharacteristic* characteristic) override {
    characteristic->setValue("{}");
  }
};

void transportSetup() {
  BLEDevice::init(SENSOR_NAME);
  BLEServer* server = BLEDevice::createServer();
  server->setCallbacks(new ServerCallbacks());

  BLEService* service = server->createService(SERVICE_UUID);

  dataChar = service->createCharacteristic(
    DATA_CHAR_UUID,
    BLECharacteristic::PROPERTY_READ | BLECharacteristic::PROPERTY_NOTIFY);
  dataChar->addDescriptor(new BLE2902());
  dataChar->setCallbacks(new DataCallbacks());

  BLECharacteristic* authChar = service->createCharacteristic(
    AUTH_CHAR_UUID, BLECharacteristic::PROPERTY_WRITE);
  authChar->setCallbacks(new AuthCallbacks());

  service->start();

  BLEAdvertising* advertising = BLEDevice::getAdvertising();
  advertising->addServiceUUID(SERVICE_UUID);
  advertising->setScanResponse(true);
  BLEDevice::startAdvertising();
  Serial.println("BLE advertising started");
}

void transportLoop() {
  delay(1);
}

void transportPublish(const String& json) {
  if (!deviceConnected || !authed) return;
  notifySensorJson(dataChar, json);
}
#endif

// ============================================================
void setup() {
  Serial.begin(115200);
  Serial.println("\n--- Sensor Playground Sensor Node ---");

  // The transport comes up first, as Wi-Fi can take a while to connect and
  // keys pressed meanwhile would only pile up.
  transportSetup();
  IrReceiver.begin(PIN_IR_RECEIVER, DISABLE_LED_FEEDBACK);

  Serial.print("Sensor: ");
  Serial.println(SENSOR_NAME);
  Serial.printf("Infrared receiver on GPIO %d\n", PIN_IR_RECEIVER);
}

#if DEBUG_IR
unsigned long gBurstCount = 0;
unsigned long gLowSamples = 0;
unsigned long gLastStatusMs = 0;

// Prints everything IRremote knows about the burst it just received. Must
// run before IrReceiver.resume(), which releases the raw timing buffer.
void debugPrintBurst() {
  gBurstCount++;
  Serial.printf("[IR #%lu] raw code 0x%08lX, %u bits, flags 0x%02X\n",
                gBurstCount,
                (unsigned long)IrReceiver.decodedIRData.decodedRawData,
                IrReceiver.decodedIRData.numberOfBits,
                IrReceiver.decodedIRData.flags);
  // Protocol, address, command and raw data in one line.
  IrReceiver.printIRResultShort(&Serial);
  // Mark/space durations in microseconds.
  IrReceiver.printIRResultRawFormatted(&Serial, true);
  Serial.println();
}

// The receiver output idles HIGH and pulses LOW while a remote sends. A
// pin that never goes LOW means no signal reaches the ESP32.
void debugStatus() {
  if (digitalRead(PIN_IR_RECEIVER) == LOW) gLowSamples++;
  if (millis() - gLastStatusMs < 5000) return;
  gLastStatusMs = millis();
  Serial.printf(
      "[IR status] GPIO %d is %s now, seen LOW %lu times, %lu bursts received\n",
      PIN_IR_RECEIVER,
      digitalRead(PIN_IR_RECEIVER) == LOW ? "LOW" : "HIGH (idle)",
      gLowSamples, gBurstCount);
  gLowSamples = 0;
}
#endif

// ============================================================
// Decode one frame, if any has arrived, and publish it.
// ============================================================
void pollReceiver() {
#if DEBUG_IR
  debugStatus();
#endif
  if (!IrReceiver.decode()) return;

#if DEBUG_IR
  debugPrintBurst();
#endif
  const IRData data = IrReceiver.decodedIRData;
  IrReceiver.resume();

  // Noise and unsupported remotes, such as air conditioners.
  if (data.protocol == UNKNOWN) return;

  const String json = keyJson(data);
  Serial.println(json);
  transportPublish(json);
}

// ============================================================
void loop() {
  transportLoop();
  pollReceiver();
  delay(1);
}

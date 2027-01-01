import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { setImmediate as tick } from "node:timers/promises";
import { quiet, stepSpeech, utterances } from "../src/lib/utterance.ts";
import { connectCall } from "../src/lib/voiceCall.ts";

const samples = (ms, level = 0) => new Float32Array(ms * 16).fill(level);

test("noise adapts locally and opening requires 200 continuous ms", () => {
  let state = quiet;
  function advance(ms, level) {
    const changes = [];
    for (let i = 10; i <= ms; i += 10) {
      const step = stepSpeech(Object.freeze(state), level);
      state = step.next;
      if (step.opened) changes.push(i);
    }
    return changes;
  }
  assert.deepEqual(advance(600, 0.018), []);
  for (let i = 1; i <= 8; i++) assert.deepEqual(advance(500, i * 0.002), []);
  assert.deepEqual(advance(500, 0.025), []);
  assert.deepEqual(advance(190, 0.2), []);
  advance(10, 0);
  assert.deepEqual(advance(350, 0.2), [200]);
});

test("keep 300 ms before onset, bridge 690 ms, finish at 700 ms and exclude trailing silence", () => {
  const wav = [];
  const changes = [];
  const feed = utterances(v => changes.push(v), w => wav.push(w));
  const chunks = [samples(400), samples(300, 0.002), samples(200, 0.5), samples(690), samples(200, -0.5), samples(690)];
  for (const part of chunks) {
    for (let i = 0; i < part.length; i += 512) feed(part.subarray(i, i + 512));
  }
  assert.deepEqual(changes, [true]);
  assert.equal(wav.length, 0);
  feed(samples(10));
  assert.deepEqual(changes, [true, false]);
  assert.equal(wav.length, 1);
  const data = Buffer.from(wav[0]);
  assert.equal(data.toString("ascii", 0, 4), "RIFF");
  assert.equal(data.readUInt32LE(4), data.length - 8);
  assert.equal(data.toString("ascii", 8, 16), "WAVEfmt ");
  assert.equal(data.readUInt32LE(24), 16000);
  assert.equal(data.readUInt16LE(22), 1);
  assert.equal(data.readUInt16LE(34), 16);
  assert.equal(data.readUInt32LE(40), (300 + 200 + 690 + 200) * 32);
  assert.equal(data.readInt16LE(44), 65);
  assert.equal(data.readInt16LE(44 + 300 * 32), 16384);
  assert.equal(data.readInt16LE(data.length - 2), -16384);
});

test("discard 390 ms without counting the lead or pauses, accept 400 ms, bound long speech", () => {
  const lengths = [];
  const feed = utterances(() => {}, w => lengths.push((w.byteLength - 44) / 32));
  for (const ms of [390, 400, 119700]) {
    feed(samples(ms, 0.1));
    feed(samples(700));
  }
  assert.deepEqual(lengths, [700, 120000]);
});

test("both embedded and enlarged previews use the frame that denies capture", () => {
  const page = readFileSync(new URL("../src/components/PagePreview.tsx", import.meta.url), "utf8");
  const frames = page.match(/<iframe\b[^>]+/g);
  assert.equal(frames.length, 1);
  assert.match(frames[0], /allow="microphone 'none'; camera 'none'"/);
  assert.match(frames[0], /sandbox="allow-scripts allow-same-origin allow-forms allow-modals"/);
  assert.equal(page.match(/<Frame\b/g).length, 2);
});

function fakeCall(t, permission = Promise.resolve()) {
  const log = [];
  const track = { enabled: true, stop() { log.push("released"); } };
  const processor = { connect() {}, disconnect() {} };
  let socket;
  const context = {
    currentTime: 0, resume() {}, close() { log.push("closed"); },
    createMediaStreamSource: () => ({ connect() {} }),
    createScriptProcessor: () => processor,
    createBuffer: (_, n, rate) => ({ getChannelData: () => new Float32Array(n), duration: n / rate }),
    createBufferSource: () => ({ connect() {}, start() { log.push("play"); }, stop() { log.push("stop"); } }),
  };
  const globals = {
    WebSocket: class {
      static OPEN = 1;
      readyState = 1;
      constructor() { socket = this; }
      send(data) { log.push(typeof data === "string" ? JSON.parse(data) : "wav"); }
      close() { this.readyState = 3; this.onclose(); }
    },
    AudioContext: class { constructor() { return context; } },
    navigator: { mediaDevices: { async getUserMedia({ audio }) {
      log.push(audio);
      await permission;
      return { getTracks: () => [track], getAudioTracks: () => [track] };
    } } },
  };
  for (const [key, value] of Object.entries(globals)) {
    const old = Object.getOwnPropertyDescriptor(globalThis, key);
    Object.defineProperty(globalThis, key, { value, configurable: true });
    t.after(() => old ? Object.defineProperty(globalThis, key, old) : Reflect.deleteProperty(globalThis, key));
  }
  const call = connectCall("local", { state() {}, subtitle() {}, error: code => log.push(code) });
  const message = data => socket.onmessage({ data: data instanceof ArrayBuffer ? data : JSON.stringify(data) });
  const feed = (ms, level) => processor.onaudioprocess({ inputBuffer: { getChannelData: () => samples(ms, level) } });
  return { log, message, feed, context, call, track };
}

test("mute discards partial speech, interrupt stops all audio before sending actual elapsed time", async t => {
  const { log, message, feed, context, call, track } = fakeCall(t);
  message({ type: "state", state: "listening" });
  await tick();
  assert.deepEqual(log.shift(), { channelCount: 1, echoCancellation: true, noiseSuppression: true, autoGainControl: true });
  feed(500, 0.1);
  call.mute(true);
  assert.equal(track.enabled, false);
  feed(500, 0.1);
  call.mute(false);
  feed(700);
  message({ type: "state", state: "speaking" });
  const pcm = new ArrayBuffer(48000);
  message(pcm);
  message(pcm);
  context.currentTime = 0.4;
  feed(200, 0.1);
  message(pcm);
  assert.deepEqual(log, ["play", "play", "stop", "stop", { type: "interrupt", played_ms: 400 }]);
  message({ type: "state", state: "listening" });
  feed(200, 0.1);
  feed(700);
  assert.equal(log.at(-1), "wav");
  message({ type: "state", state: "thinking" });
  message({ type: "state", state: "speaking" });
  message(pcm);
  assert.equal(log.at(-1), "play");
  call.hangUp();
  assert.deepEqual(log.slice(-4), ["released", "stop", "closed", { type: "hang_up", played_ms: 0 }]);
});

test("missing key does not request microphone access", t => {
  const missing = fakeCall(t);
  missing.message({ type: "error", code: "missing_key" });
  assert.deepEqual(missing.log, [{ type: "hang_up", played_ms: 0 }, "missing_key"]);
});

test("denying microphone access closes the call without exposing the device error", async t => {
  const { log, message } = fakeCall(t, Promise.reject(new Error("private device name")));
  message({ type: "state", state: "listening" });
  await tick();
  assert.deepEqual(log.slice(1), [{ type: "hang_up", played_ms: 0 }, "microphone"]);
});

test("hanging up while awaiting permission releases a late stream", async t => {
  const { call, log, message } = fakeCall(t);
  message({ type: "state", state: "listening" });
  call.hangUp();
  await tick();
  assert.equal(log.at(-1), "released");
});

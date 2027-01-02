import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { setImmediate as tick } from "node:timers/promises";
import { quiet, stepSpeech, utterances } from "../src/lib/utterance.ts";
import { decide, loadApproval } from "../src/lib/callApproval.ts";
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
  const call = connectCall("local", { state() {}, subtitle() {}, approval: r => log.push(r), error: code => log.push(code), ended: () => log.push("bye") });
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

test("cards can change during playback and interruption without muting or stopping the call", async t => {
  const { log, message, feed, call, track } = fakeCall(t);
  message({ type: "state", state: "listening" });
  await tick();
  log.length = 0;
  const first = { kind: "merge", run: 7, attempt: 10, revision: 5, untrusted: true };
  const next = { kind: "mail", draft: 5, version: 1 };
  message({ type: "state", state: "speaking" });
  message(new ArrayBuffer(48000));
  message({ type: "approval", request: first });
  call.dismissMerge(first);
  message({ type: "approval", request: next });
  message({ type: "state", state: "thinking" });
  message({ type: "state", state: "speaking" });
  message(new ArrayBuffer(48000));
  assert.deepEqual(log, ["play", first, { type: "dismiss_merge", request: first }, next, "play"]);
  assert(track.enabled);
  feed(400, .15);
  message({ type: "approval", request: null });
  assert.equal(log.at(-1), null);
  message({ type: "state", state: "listening" });
  feed(700);
  assert.equal(log.at(-1), "wav");
  call.hangUp();
});

test("a prompt arriving before microphone permission is played once", async t => {
  const { log, message, call } = fakeCall(t);
  message({ type: "state", state: "listening" });
  message({ type: "state", state: "speaking" });
  message(new ArrayBuffer(48000));
  message({ type: "state", state: "listening" });
  await tick();
  assert.deepEqual(log.slice(1), ["play"]);
  call.hangUp();
});

test("use the full original command, repository and question, never a replacement", async () => {
  const run = { channel_id: "bot:a", attempt_id: 8, repo_path: "/shop/app" };
  const host_command = "echo " + "long".repeat(900) + " END";
  const ref = { kind: "command", run: 1, attempt: 8, ask: 32 };
  const calls = [];
  const client = {
    getChatState: async () => ({ runs: { 1: run } }),
    getQuestionCard: async (...args) => {
      assert.deepEqual(args.slice(0, 3), ["token", 8, "/shop/app"]);
      return { attempt_id: 8, ask_id: 32, host_command };
    },
    sendCommand: async (...args) => calls.push(args),
  };
  const load = r => loadApproval(client, "token", "a", r, new AbortController().signal);
  await assert.rejects(load({ ...ref, ask: 31 }));
  await assert.rejects(load({ ...ref, attempt: 9 }));
  const card = await load(ref);
  assert.equal(card.question.host_command, host_command);
  assert.equal(calls.length, 0);
  for (const approve of [true, false]) {
    await decide(client, "token", card, approve);
    assert.deepEqual(calls.pop(), ["token", {
      kind: "AnswerQuestion", attempt_id: 8, ask_id: 32, choice: { Option: approve ? "approve" : "deny" },
    }, "/shop/app"]);
  }
});

test("only verify the shown merge revision and only send the displayed draft version", async () => {
  const run = { channel_id: "bot:a", attempt_id: 8, repo_path: "/blog/app" };
  const last = { version: 3, to: ["a@example.test"], cc: ["b@example.test"], subject: "Test", body: "Hi" };
  const draft = { ...last, bot_id: "a", id: 5, state: "waiting" };
  const calls = [];
  const capture = async (...args) => { calls.push(args); return { ok: true, outcome: "Passed" }; };
  const client = {
    getChatState: async () => ({ runs: { 1: run }, mail_drafts: [draft] }),
    verifyAndMerge: capture, sendMailDraft: capture, dropMailDraft: capture,
  };
  const load = ref => loadApproval(client, "token", "a", ref, new AbortController().signal);
  const merge = await load({ kind: "merge", run: 1, attempt: 8, revision: 4 });
  await decide(client, "token", merge, false);
  assert.equal(calls.length, 0);
  await decide(client, "token", merge, true);
  assert.deepEqual(calls.pop(), ["token", 8, { expected_revision: 4 }, "/blog/app"]);
  const ref = { kind: "mail", draft: 5, version: 3 };
  await assert.rejects(load({ ...ref, version: 2 }));
  const mail = await load(ref);
  await decide(client, "token", mail, true);
  assert.deepEqual(calls.pop(), ["token", 5, last]);
  await decide(client, "token", mail, false);
  assert.deepEqual(calls.pop(), ["token", 5]);
});

test("a goodbye of the Bot is heard to its end before the call closes", async t => {
  const page = fakeCall(t);
  const { log, message, context } = page;
  message({ type: "state", state: "listening" });
  for (let i = 0; i < 5; i++) await tick();
  message({ type: "state", state: "speaking" });
  message(new Int16Array(2400).buffer);
  message({ type: "ended" });
  assert.ok(!log.includes("bye"));
  context.currentTime = 10;
  await new Promise(done => setTimeout(done, 90));
  assert.equal(log.at(-1), "bye");
  assert.ok(!log.includes("ended"), "it is no failure");
});

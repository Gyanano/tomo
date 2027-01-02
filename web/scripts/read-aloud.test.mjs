import assert from "node:assert/strict";
import test from "node:test";
import { setImmediate as tick } from "node:timers/promises";
import { readAloud, readingState, replyWords, stopReading } from "../src/lib/readAloud.ts";

const nodes = [];
globalThis.AudioContext = class {
  currentTime = 0;
  resume() {}
  close() { this.closed = true; }
  decodeAudioData() { return { duration: 2 }; }
  createBufferSource() {
    return { context: this, connect() {}, start(at) { nodes.push({ at, node: this }); } };
  }
};
const source = { sentences: async (text) => text.split(" "), audio: async () => new ArrayBuffer(8) };

test("play before the last sentence arrives, keeping just one ahead", async () => {
  const playing = readAloud("a", "one two three", source);
  assert.equal(readingState("a"), "loading");
  await tick();
  assert.equal(readingState("a"), "playing");
  assert.deepEqual(nodes.map(({ at }) => at), [0, 2]);
  nodes[0].node.onended();
  await tick();
  assert.equal(nodes[2].at, 4);
  nodes[1].node.onended();
  nodes[2].node.onended();
  await playing;
  assert.equal(readingState("a"), undefined);
  assert.ok(nodes[0].node.context.closed);
});

test("late phone audio cannot start or stop the replacement", async () => {
  nodes.length = 0;
  let finish;
  const waiting = readAloud("a", "old", { ...source, audio: () => new Promise((done) => { finish = done; }) });
  await tick();
  const playing = readAloud("b", "new", source);
  await tick();
  finish(new ArrayBuffer(8));
  await waiting;
  assert.equal(nodes.length, 1);
  assert.equal(readingState("b"), "playing");
  await readAloud("b", "new", source);
  await playing;
  assert.ok(nodes[0].node.context.closed);
  assert.equal(readingState("b"), undefined);
});

test("stop during loading cancels synthesis and errors return to idle", async () => {
  const pending = readAloud("c", "text", { ...source, audio: (_, signal) =>
    new Promise((_, reject) => signal.addEventListener("abort", () => reject(signal.reason))) });
  await tick();
  stopReading();
  await pending;
  await assert.rejects(readAloud("c", "text", { ...source, audio: async () => { throw Error(); } }));
  assert.equal(readingState("c"), undefined);
  assert.equal(replyWords({ content: "", cards: [{ text: "choose one" }] }), "choose one");
});

import assert from "node:assert/strict";
import test from "node:test";
import { setImmediate as tick } from "node:timers/promises";
import { phoneApproval, phoneSocket } from "../src/phone/call.ts";

test("phone sends the interrupt, WAV and hangup in order, and discards late audio", async () => {
  const sent = [], heard = [];
  let receive, finish;
  const socket = phoneSocket(async wish => {
    if (wish.do === "listen") return new Promise(resolve => { receive = resolve; });
    sent.push(wish);
    if (wish.text === "interrupt") await new Promise(resolve => { finish = resolve; });
  }, "pc", "a", "session");
  socket.onmessage = ({ data }) => heard.push(data);
  await tick();
  assert.deepEqual(sent.shift(), { do: "dial", computer: "pc", bot: "a", session: "session" });
  receive([{ text: "speaking" }, { audio: "AP+AAQ==" }]);
  await tick();
  const pcm = new Uint8Array([0, 255, 128, 1]).buffer;
  assert.deepEqual(heard, ["speaking", pcm]);
  socket.send("interrupt");
  socket.send(pcm);
  socket.send("hang_up");
  socket.close();
  socket.close();
  await tick();
  assert.equal(sent.length, 1);
  finish();
  receive([{ text: "late" }]);
  await tick();
  assert.equal(heard.length, 2);
  assert.deepEqual(sent.map(w => w.text ?? w.audio ?? w.do), ["interrupt", "AP+AAQ==", "hang_up", "hang_up"]);
  assert.equal(sent.at(-1).do, "hang_up");
  assert(sent.every(w => w.session === "session"));
});

test("phone only acts on the shown command, revision, or draft for this Bot", async () => {
  const run = { id: 3, attempt_id: 4, bot_id: "a" };
  const question = { attempt_id: 4, ask_id: 5, host_command: "echo hi" };
  const last = { version: 2, subject: "Hello", body: "Test", to: ["a@example.test"], cc: [] };
  const draft = { id: 7, state: "waiting", bot_id: "a", ...last };
  const sent = [];
  const capture = async (...args) => sent.push(args);
  const api = { lookAt: async () => ({ run, question, revision: 9 }), decide: capture, sendMail: capture, dropMail: capture };
  const phone = phoneApproval(api, "pc", "a", [draft]);
  const cmd = { kind: "command", run: 3, attempt: 4, ask: 5 };
  const merge = { kind: "merge", run: 3, attempt: 4, revision: 9 };
  const mail = { kind: "mail", draft: 7, version: 2 };
  for (const ref of [cmd, merge, mail]) await assert.rejects(phoneApproval(api, "pc", "b", [draft]).load(ref));
  for (const stale of [{ ...cmd, ask: 6 }, { ...cmd, attempt: 5 }, { ...merge, revision: 10 }, { ...mail, version: 1 }]) {
    await assert.rejects(phone.load(stale));
  }
  const cards = await Promise.all([cmd, merge, mail].map(phone.load));
  await phone.submit(cards[1], false);
  assert.equal(sent.length, 0);
  for (const card of cards) await phone.submit(card, true);
  await phone.submit(cards[0], false);
  await phone.submit(cards[2], false);
  assert.deepEqual(sent, [
    ["pc", 3, { do: "answer", attempt_id: 4, ask_id: 5, command: "echo hi", option: "approve" }],
    ["pc", 3, { do: "merge", attempt_id: 4, revision: 9 }],
    ["pc", 7, last],
    ["pc", 3, { do: "answer", attempt_id: 4, ask_id: 5, command: "echo hi", option: "deny" }],
    ["pc", 7],
  ]);
});

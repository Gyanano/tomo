// Walks through the running desktop app on Windows and takes pictures. The app must have been
// started with WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--remote-debugging-port=9222.
import { writeFileSync } from "node:fs";

const page = (await (await fetch("http://127.0.0.1:9222/json")).json()).find((p) => p.type === "page");
const socket = new WebSocket(page.webSocketDebuggerUrl);
await new Promise((done) => (socket.onopen = done));
const waiting = new Map();
let last = 0;
socket.onmessage = ({ data }) => {
  const answer = JSON.parse(data);
  waiting.get(answer.id)?.(answer.result ?? answer.error);
};
const send = (method, params = {}) =>
  new Promise((done) => {
    waiting.set(++last, done);
    socket.send(JSON.stringify({ id: last, method, params }));
  });
const pause = (ms) => new Promise((done) => setTimeout(done, ms));
const run = async (expression) =>
  (await send("Runtime.evaluate", { expression, awaitPromise: true, returnByValue: true })).result?.value;
const click = async (...names) => {
  const found = await run(`(() => {
    const names = ${JSON.stringify(names)};
    const all = [...document.querySelectorAll('button, [role="tab"], [role="menuitem"]')];
    const hit = all.find((b) => names.includes(b.textContent.trim()) || names.includes(b.getAttribute("aria-label")));
    hit?.click();
    return !!hit;
  })()`);
  console.log(found ? "clicked" : "MISSING", names[0]);
  await pause(1200);
};
const shot = async (name) => {
  const { data } = await send("Page.captureScreenshot", { format: "png" });
  writeFileSync(`${name}.png`, Buffer.from(data, "base64"));
};
const key = async (key, code) => {
  for (const type of ["keyDown", "keyUp"])
    await send("Input.dispatchKeyEvent", { type, modifiers: 2, key, windowsVirtualKeyCode: code });
  await pause(1200);
};

await click("Skip", "跳过");
await shot("ui-main");
await key("k", 75);
await shot("ui-palette");
await key("k", 75);
await key(",", 188);
await shot("ui-settings");
for (const [name, ...labels] of JSON.parse(process.argv[2] ?? "[]")) {
  await click(...labels);
  await shot(`ui-${name}`);
}
console.log(await run("document.body.innerText.slice(0, 600)"));
socket.close();

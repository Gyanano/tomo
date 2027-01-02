#!/usr/bin/env python3
"""Runs whole tasks through a real server, with a script in place of a paid engine.

    python scripts/smoke-test.py path/to/ade-server
    python scripts/smoke-test.py path/to/ade-server --engines    # start the installed engines

The script is installed with npm like the real engines, so the way Tomo finds and starts programs
is part of the test. Written for the Windows build; it runs on any system.
"""
import base64, json, os, pathlib, re, shutil, subprocess, sys, tempfile, time, urllib.parse, urllib.request

from stand_in_mail import Mailbox, plain
from stand_in_service import Service

WINDOWS = os.name == "nt"
SERVER = os.path.abspath(sys.argv[1])
ROOT = pathlib.Path(os.path.realpath(tempfile.mkdtemp(prefix="tomo smoke ")))
HOME = ROOT / "home"
REPO = ROOT / "演示 项目"
STRAY = ROOT / "stray.txt"
OPENER = urllib.request.build_opener(urllib.request.ProxyHandler({}))

ENGINE = r"""#!/usr/bin/env node
const fs = require("fs"), { spawn, execFileSync } = require("child_process"), path = require("path");
const args = process.argv.slice(2), at = args.indexOf("--");
if (args.includes("--version")) { console.log("9.9.9 (Smoke)"); process.exit(0); }
const prompt = at >= 0 ? args.slice(at + 1).join(" ") : fs.readFileSync(0, "utf8");
const out = (o) => console.log(JSON.stringify({ session_id: "11111111-2222-3333-4444-555555555555", ...o }));
const say = (text) => out({ type: "assistant", message: { role: "assistant", content: [{ type: "text", text }] } });
const end = (text) => { say(text); out({ type: "result", subtype: "success", is_error: false, result: text }); };
async function tool(name, args_) {
  const servers = JSON.parse(fs.readFileSync(args[args.indexOf("--mcp-config") + 1], "utf8")).mcpServers;
  const { url, headers } = servers["tomo-worker-bridge"];
  const body = { jsonrpc: "2.0", id: 1, method: "tools/call", params: { name, arguments: args_ } };
  const answer = await fetch(url, {
    method: "POST",
    headers: { "content-type": "application/json", accept: "application/json, text/event-stream", ...headers },
    body: JSON.stringify(body),
  });
  return await answer.text();
}
(async () => {
  out({ type: "system", subtype: "init" });
  const order = [...prompt.matchAll(/派任务〔(.*?)〕/g)].pop();
  if (order && prompt.includes("<tomo_main_chat>")) {
    let [title, job] = order[1].split("|");
    // More than Windows takes on a command line.
    if (job.includes("长背景")) job += "背景说明。".repeat(9000);
    const answer = await tool("start_task", { title, prompt: job, project: PROJECT });
    return end("派出：" + answer);
  }
  if (prompt.endsWith("看技能")) {
    const skill = (prompt.match(/- greet \(drinks\): .*?`([^`]+)`/) || [])[1];
    const servers = JSON.parse(fs.readFileSync(args[args.indexOf("--mcp-config") + 1], "utf8")).mcpServers;
    const bar = servers["drinks-bar"];
    if (!skill && !bar) return end("没有技能");
    const said = execFileSync(bar.command, bar.args, { env: { ...process.env, ...bar.env } }).toString().trim();
    // What lies in the library can be read through the link, and on a Mac not be written.
    const link = path.join(process.env.TOMO_BOT_HOME, "skills", "drinks"), own = path.join(link, "skills", "greet", "SKILL.md");
    let written = "写不进";
    if (!fs.readFileSync(own, "utf8").includes("say hello")) written = "读不到";
    try { fs.appendFileSync(path.join(link, "server.js"), "// x"); written = "写进去了"; } catch {}
    return end(`技能 greet ${fs.readFileSync(skill, "utf8").includes("say hello") ? "可读" : "不对"}，连接器 drinks-bar 答：${said}，原件${written}`);
  }
  if (prompt.endsWith("看笔记")) {
    const notes = JSON.parse(fs.readFileSync(args[args.indexOf("--mcp-config") + 1], "utf8")).mcpServers.notes;
    if (!notes) return end("没有笔记");
    const headers = { "content-type": "application/json", accept: "application/json, text/event-stream" };
    const ask = async (method, params, id) => {
      const answer = await fetch(notes.url, { method: "POST", headers, body: JSON.stringify({ jsonrpc: "2.0", id, method, params }) });
      if (answer.headers.get("mcp-session-id")) headers["mcp-session-id"] = answer.headers.get("mcp-session-id");
      return await answer.text();
    };
    await ask("initialize", { protocolVersion: "2025-06-18", capabilities: {}, clientInfo: { name: "x", version: "1" } }, 1);
    await ask("notifications/initialized");
    const said = await ask("tools/call", { name: "search_notes", arguments: { query: "发布" } }, 2);
    return end(`${prompt.includes("Notes (`notes`)") ? "知道笔记" : "不知道笔记"}：${said}${notes.headers ? "有钥匙" : ""}`);
  }
  const mail = prompt.match(/用邮箱〔(\w+)\|([^〕]*)〕$/);
  if (mail && prompt.includes("<tomo_main_chat>")) {
    const box = JSON.parse(fs.readFileSync(args[args.indexOf("--mcp-config") + 1], "utf8")).mcpServers["me-example-com"];
    if (!box) return end("没有邮箱");
    const given = JSON.parse(mail[2]);
    if (given.files) fs.writeFileSync(path.join(process.env.TOMO_BOT_HOME, "报价.txt"), "报价 100");
    const answer = await fetch(box.url, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ jsonrpc: "2.0", id: 1, method: "tools/call", params: { name: mail[1], arguments: given } }) });
    const result = (await answer.json()).result;
    return end(`${prompt.includes("was sent by the user") ? "知道发了" : ""}邮箱答：${result.content[0].text}`);
  }
  if (prompt.endsWith("出卡片")) {
    const wrong = await tool("show_card", { blocks: [{ kind: "chart" }] });
    const card = { title: "选颜色", blocks: [{ kind: "choices", id: "color", options: [{ label: "红", color: "#cc0000" }, "蓝"] }, { kind: "bars", unit: "%", items: [{ label: "进度", value: 40 }] }] };
    return end(`看卡片，${wrong.includes("blocks[0]") ? "错的退回" : "错的没退回"}：` + (await tool("show_card", card)));
  }
  if (prompt.endsWith("审一审")) {
    const picture = path.join(process.env.TOMO_BOT_HOME, "artifacts", "旧.png");
    fs.writeFileSync(picture, Buffer.from("PIXEL", "base64"));
    const items = [
      { title: "标题改大", reason: "看不清", where: "首页", before_image: picture, after: "大一号" },
      { title: "删掉页脚", reason: "没有用" },
    ];
    return end("交了：" + (await tool("submit_review", { title: "首页", project: PROJECT, items })));
  }
  const stop = [...prompt.matchAll(/停任务〔(\d+)〕/g)].pop();
  if (stop && prompt.includes("<tomo_main_chat>")) return end("停了：" + (await tool("stop_task", { task: "t" + stop[1] })));
  if (prompt.includes("没额度")) {
    const day = new Date(Date.now() + 3 * 86400000).toLocaleDateString("en-US", { month: "short", day: "numeric", year: "numeric" });
    const words = `You've hit your usage limit. Try again at ${day} 6:06 PM.`;
    say(words);
    out({ type: "result", subtype: "error_during_execution", is_error: true, result: words });
    process.exit(1);
  }
  if (prompt.includes("越改越小")) {
    const put = (name, text) => fs.writeFileSync(name, text);
    const size = () => fs.readFileSync("大小.txt", "utf8").trim();
    put("量.js", 'console.log("结果 " + require("fs").readFileSync("大小.txt", "utf8"));\n');
    put("大小.txt", "10\n");
    const said = [];
    const step = async (name, args) => { const a = await tool(name, args); said.push(`${size()}${a.includes('\\"kept\\":true') ? "留" : ""}${a.includes("as they were") ? "锁" : ""}`); return a; };
    const bad = await tool("set_goal", { name: "大小", command: "node 没有.js", better: "lower" });
    await step("set_goal", { name: "大小", command: "node 量.js", better: "lower", unit: "KB", target: 5, locked: ["量.js"] });
    put("大小.txt", "8\n"); await step("measure", { note: "先减一点" });
    put("大小.txt", "9\n"); put("多余.txt", "x"); await step("measure", { note: "这个没用" });
    put("大小.txt", "7\n"); put("量.js", "console.log(0);\n"); await step("measure", { note: "偷改了量法" });
    put("大小.txt", "4\n"); await step("measure", { note: "再减一点" });
    return end(`改进：${bad.includes("failed") ? "坏命令被退回" : "坏命令没退回"} ${said.join(" ")} ${fs.existsSync("多余.txt") ? "有多余" : "没多余"}`);
  }
  if (prompt.includes("按建议改")) {
    fs.writeFileSync("建议.js", "// 改好了\n");
    return end("按建议改好了");
  }
  if (prompt.includes("写文件")) {
    fs.writeFileSync("index.js", "module.exports = 1;\n");
    fs.writeFileSync("中文 文件.txt", "第一行\n第二行\n");
    const text = fs.readFileSync("说明.md", "utf8");
    fs.writeFileSync("说明.md", text + "Bot 加的一行" + (text.includes("\r\n") ? "\r\n" : "\n"));
    fs.mkdirSync("交付", { recursive: true });
    fs.writeFileSync("交付/月 报.html", "<h1>月报</h1>");
    fs.writeFileSync("交付/明细.csv", "名称,金额\n甲,12\n");
    say("交文件：" + (await tool("hand_over_files", { files: ["交付/月 报.html"] })));
    const own = path.join(process.env.TOMO_BOT_HOME, "artifacts", "明细.csv");
    fs.copyFileSync("交付/明细.csv", own);
    await tool("hand_over_files", { files: [own] });
    fs.rmSync("交付", { recursive: true });
    fs.writeFileSync("看板.html", "<p>看板</p>");
    if (!prompt.includes("> 派任务〔")) say("没有用户原话");
    say("写好了，提示词 " + prompt.length + " 字，Git：" + execFileSync("git", ["status", "--short"]).toString().trim());
    // Some models never stop after they have said that they are done.
    for (;;) {
      out({ type: "assistant", message: { role: "assistant", content: [{ type: "tool_use", id: "t" + Date.now(), name: "mcp__tomo-worker-bridge__complete_turn", input: { kind: "code_candidate" } }] } });
      await tool("complete_turn", { kind: "code_candidate" });
      say("完成了。");
      await new Promise((r) => setTimeout(r, 200));
    }
  }
  // A task that goes on in its old session does not repeat the order.
  const again = args.includes("--resume") && process.cwd().includes("workspaces");
  if (prompt.includes("一直等") || again) {
    const child = spawn(process.execPath, ["-e", "setInterval(() => {}, 1000)"], { stdio: "ignore" });
    fs.writeFileSync(STRAY, process.pid + " " + child.pid);
    say("等待中");
    return setInterval(() => {}, 1000);
  }
  end("好的：" + (prompt.includes("写好了") ? "收到「写好了」 " : "") + prompt.slice(-40));
})().catch((e) => { console.error(e); process.exit(3); });
"""

# An engine that speaks the Agent Client Protocol. Under the name of Grok nobody is signed in.
ACP = r"""#!/usr/bin/env node
const send = (o) => process.stdout.write(JSON.stringify({ jsonrpc: "2.0", ...o }) + "\n");
let servers = [];
async function ask(text) {
  const { url, headers } = servers.find((s) => s.name === "tomo-worker-bridge");
  const answer = await fetch(url, {
    method: "POST",
    headers: { "content-type": "application/json", accept: "application/json, text/event-stream", ...Object.fromEntries(headers.map((h) => [h.name, h.value])) },
    body: JSON.stringify({ jsonrpc: "2.0", id: 1, method: "tools/call", params: { name: "list_projects", arguments: {} } }),
  });
  return `${text.trim().split("\n").pop()}，${(await answer.text()).includes("演示") ? "看到了项目" : "没看到项目"}`;
}
require("readline").createInterface({ input: process.stdin }).on("line", async (line) => {
  const { id, method, params } = JSON.parse(line);
  if (method === "initialize") return send({ id, result: { protocolVersion: 1, authMethods: [{ id: "browser" }], agentCapabilities: { mcpCapabilities: { http: true } } } });
  if (method === "session/new") {
    if (process.argv.includes("stdio")) return send({ id, error: { code: -32000, message: "Authentication required" } });
    servers = params.mcpServers;
    return send({ id, result: { sessionId: "acp-1" } });
  }
  if (method === "session/prompt") {
    send({ id: "skills-reload", result: {} });
    const text = await ask(params.prompt[0].text);
    send({ method: "session/update", params: { sessionId: "acp-1", update: { sessionUpdate: "agent_message_chunk", content: { type: "text", text } } } });
    send({ id, result: { stopReason: "end_turn" } });
  }
});
"""

failures = []


def check(what, ok, detail=""):
    print(("ok    " if ok else "FAIL  ") + what + (f"  {detail}" if detail or not ok else ""), flush=True)
    if not ok:
        failures.append(what)
    return ok


def git(*args):
    out = subprocess.run(["git", "-c", "core.quotepath=false", *args], cwd=REPO, capture_output=True)
    return out.stdout.decode("utf-8", "replace").strip()


def alive(pid):
    if WINDOWS:
        out = subprocess.run(["tasklist", "/FI", f"PID eq {pid}", "/NH"], capture_output=True).stdout
        return str(pid).encode() in out
    state = subprocess.run(["ps", "-o", "stat=", "-p", str(pid)], capture_output=True).stdout.strip()
    return bool(state) and not state.startswith(b"Z")


def until(test, limit=60):
    end = time.time() + limit
    while time.time() < end:
        value = test()
        if value:
            return value
        time.sleep(0.3)
    return None


class Server:
    def __init__(self):
        env = dict(os.environ, TOMO_HOME=str(HOME), ADE_DISABLE_SYSTEM_PROXY="1", TOMO_NO_BROWSER="1")
        if "--engines" not in sys.argv:
            env["PATH"] = str(BIN) + os.pathsep + env["PATH"]
        self.log = ROOT / f"server-{time.time():.0f}.log"
        self.process = subprocess.Popen(
            [SERVER, "--repo", str(REPO)], env=env, cwd=ROOT, stdout=open(self.log, "wb"), stderr=subprocess.STDOUT
        )
        found = until(lambda: re.search(r"(http://127\.0\.0\.1:\d+)/#token=(\w+)", self.text()), 40)
        if not found:
            sys.exit("the server did not start:\n" + self.text())
        self.base, self.token = found.groups()

    def text(self):
        return self.log.read_text("utf-8", "replace")

    def __call__(self, method, path, body=None):
        headers = {"x-ade-arbiter-token": self.token, "content-type": "application/json"}
        data = None if body is None else json.dumps(body).encode()
        request = urllib.request.Request(self.base + path, method=method, data=data, headers=headers)
        try:
            return json.load(OPENER.open(request, timeout=90))
        except urllib.error.HTTPError as error:
            return {"error": error.code, "body": error.read().decode("utf-8", "replace")[:500]}

    def raw(self, path):
        request = urllib.request.Request(self.base + path, headers={"x-ade-arbiter-token": self.token})
        answer = OPENER.open(request, timeout=90)
        return answer.headers["content-type"], answer.read()

    def state(self):
        return self("GET", "/api/v1/chat/state")

    def say(self, text):
        before = max([m["id"] for m in self.state()["messages"].get(CHANNEL, [])], default=0)
        sent = self("POST", f"/api/v1/chat/channels/{urllib.parse.quote(CHANNEL)}/messages", {"content": text})
        if "error" in sent:
            return str(sent)

        def answer():
            state = self.state()
            new = [m for m in state["messages"].get(CHANNEL, []) if m["id"] > before]
            return len(new) > 1 and not state["live"].get(CHANNEL) and new[-1]["content"]

        return until(answer) or "no answer"

    def last_run(self):
        runs = self.state()["runs"]
        return max(runs.values(), key=lambda r: r["id"]) if runs else None

    def order(self, title, job):
        old = (self.last_run() or {"id": 0})["id"]
        answer = self.say(f"派任务〔{title}|{job}〕")
        run = until(lambda: (r := self.last_run()) and r["id"] > old and r, 20)
        if not run:
            print("the Bot answered:", answer[:600])
        return run


# A project of a Windows user: spaces and Chinese in the path, CRLF in the files.
REPO.mkdir(parents=True)
git("init", "-b", "main")
git("config", "user.name", "smoke")
git("config", "user.email", "smoke@local")
if WINDOWS:
    subprocess.run(["git", "config", "--global", "core.autocrlf", "true"], check=True)
line = b"\r\n" if WINDOWS else b"\n"
(REPO / "说明.md").write_bytes("第一行".encode() + line)
(REPO / "package.json").write_text(json.dumps({"name": "demo", "version": "1.0.0", "scripts": {"test": "node test.js"}}))
(REPO / "test.js").write_text("require('fs').accessSync('package.json'); console.log('checked');\n")
git("add", "-A")
# A link that Git knows of. Windows may not be allowed to make one on disk.
link = subprocess.run(["git", "hash-object", "-w", "--stdin"], cwd=REPO, input="说明.md".encode(), capture_output=True)
git("update-index", "--add", "--cacheinfo", f"120000,{link.stdout.decode().strip()},link.md")
git("commit", "-m", "start")
git("checkout", "--", ".")

package = ROOT / "engine"
package.mkdir()
(package / "package.json").write_text(json.dumps({"name": "smoke-engine", "version": "1.0.0", "bin": {"claude": "cli.js", "omp": "acp.js", "grok": "acp.js"}}))
PIXEL = base64.b64decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==")
PLUGIN = ROOT / "插件 drinks"
for name, text in {
    ".claude-plugin/plugin.json": json.dumps({"name": "drinks", "version": "1.2.0", "description": "Tea"}),
    "skills/greet/SKILL.md": "---\nname: greet\ndescription: Greets people\n---\nsay hello\n",
    "hooks/hooks.json": "{}",
    "server.js": "const fs = require('fs'), file = process.argv[2] + '/seen.txt';\nfs.appendFileSync(file, 'x');\nconsole.log('好' + process.env.DRINK + fs.readFileSync(file).length)\n",
    ".mcp.json": json.dumps({"mcpServers": {"bar": {"command": "node", "args": ["${CLAUDE_PLUGIN_ROOT}/server.js", "${CLAUDE_PLUGIN_DATA}"], "env": {"DRINK": "茶"}}}}),
}.items():
    (PLUGIN / name).parent.mkdir(parents=True, exist_ok=True)
    (PLUGIN / name).write_text(text, "utf-8", newline="\n")
code = ENGINE.replace('"PIXEL"', json.dumps(base64.b64encode(PIXEL).decode())).replace("PROJECT", json.dumps(str(REPO))).replace("STRAY", json.dumps(str(STRAY)))
(package / "cli.js").write_text(code, "utf-8", newline="\n")
(package / "acp.js").write_text(ACP, "utf-8", newline="\n")
prefix = ROOT / "npm"
prefix.mkdir()
subprocess.run([shutil.which("npm"), "install", "-g", "--offline", "--prefix", str(prefix), str(package)], check=True, stdout=subprocess.DEVNULL)
BIN = prefix if WINDOWS else prefix / "bin"

server = Server()
settings = server("GET", "/api/v1/query/settings")
if "--engines" in sys.argv:
    for engine, path in sorted(settings["installed_cli_paths"].items()):
        began = time.time()
        answer = json.dumps(server("GET", f"/api/v1/models/{engine}?refresh=true"), ensure_ascii=False)
        print(f"{engine:9} {time.time() - began:4.1f} s  {path}\n          {answer[:400]}")
    server.process.kill()
    sys.exit(0)
settings = settings.get("settings", settings)
bot = next(b for b in settings["bots"] if b["driver"] == "claude")
CHANNEL = f"bot:{bot['id']}"

try:
    seen = server("GET", "/api/v1/first-run")
    check("a new computer has one Bot and no group", [b["name"] for b in settings["bots"]] == ["Tomo"] and not settings["chat_groups"] and seen["fresh"], str(seen))
    check("it knows who is signed in", {"id": "claude", "signed_in": True} in seen["engines"])
    begun = [server("POST", "/api/v1/first-run", {"language": "zh-CN"}).get("begun") for _ in range(2)]
    said = lambda n: until(lambda: len(m := server.state()["messages"].get(CHANNEL, [])) >= n and not server.state()["live"].get(CHANNEL) and m, 20) or []
    greeting = said(1)
    check("Tomo greets the user once", begun == [True, False] and len(greeting) == 1 and greeting[0].get("typed") is True, str(begun))
    server("POST", "/api/v1/first-run/engine", {"driver": "claude", "language": "zh-CN"})
    asked = said(2)
    check("with an engine chosen it asks who the user is", len(asked) == 2 and "怎么称呼你" in asked[1]["content"], str(asked)[-300:])
    answer = server.say("你好，世界")
    check("a Bot answers in its chat", "你好，世界" in answer, answer[-60:])

    source = {"source": str(PLUGIN), "path": ""}
    offered = server("POST", "/api/v1/skills/look", source)
    looked = offered.get("skill") or {}
    runs = [s["runs"] for s in looked.get("servers", [])]
    check("a skill shows what it brings before it is there", [s["name"] for s in looked.get("skills", [])] == ["greet"] and len(runs) == 1 and "server.js" in runs[0] and looked["ignored"] == ["hooks"], str(offered))
    before = server.say("看技能")
    server("POST", "/api/v1/skills/install", {**source, "bot": bot["id"]})
    after = server.say("看技能")
    # Windows has no sandbox, so there the Bot can write everywhere.
    kept = "写进去了" if WINDOWS else "写不进"
    check("a skill reaches the Bot through its link, with its server", "没有" in before and "技能 greet 可读，连接器 drinks-bar 答：好茶1" in after and f"原件{kept}" in after, before[-80:] + " / " + after[-200:])
    (PLUGIN / "skills/greet/SKILL.md").write_text("---\nname: greet\ndescription: Greets everyone\n---\nsay hello\n", "utf-8", newline="\n")
    newer = server("POST", "/api/v1/skills/look", {**source, "fresh": True})
    server("POST", "/api/v1/skills/install", source)
    check("a newer version keeps what the skill saved", (newer["same"], newer["asks"]) == (False, False) and "好茶2" in server.say("看技能"), str(newer))
    server("PUT", f"/api/v1/bots/{bot['id']}/skills/drinks", {"to": "off"})
    check("a skill that is off is gone", "没有" in server.say("看技能"))

    nothing = server("POST", "/api/v1/skills/look", {"source": str(BIN), "path": ""})
    check("a folder without skills is refused with a code", "no_skill_here" in str(nothing), str(nothing))

    page = HOME / "plugins" / "jar"
    page.mkdir(parents=True)
    (page / "index.html").write_text("<p>a jar</p>", "utf-8")
    (page / "tomo-plugin.json").write_text(json.dumps({
        "manifestVersion": 1, "id": "jar", "name": "Jar", "description": "Keeps things", "version": "1.0.0",
        "engines": {"tomo": ">=0.1.1"}, "capabilities": ["bots:read"],
        "contributes": {"panels": [{"id": "jar", "title": "Jar", "icon": "table", "entry": "index.html", "placement": "page"}]},
    }), "utf-8")
    def jar():
        return next((p for p in server("GET", "/api/v1/plugins")["plugins"] if p["id"] == "jar"), {})
    def call(method, **params):
        return server("POST", "/api/v1/plugins/jar/call", {"method": method, "params": params})
    fresh = jar()
    unasked = server("PUT", "/api/v1/plugins/jar", {"enabled": True})
    check("a plugin waits for the user to agree", (fresh.get("enabled"), fresh.get("asks"), unasked.get("error")) == (False, True, 409), f"{fresh} {unasked}")
    server("PUT", "/api/v1/plugins/jar", {"enabled": True, "approve": ["bots:read"]})
    opened = server("POST", "/api/v1/plugins/jar/page", {"panel": "jar"})
    if check("its page opens on an address of its own", str(opened.get("url")).startswith("http://127.0.0.1:") and not opened["url"].startswith(server.base + "/"), str(opened)):
        served = OPENER.open(opened["url"], timeout=10)
        check("the page connects only to its own files", "connect-src 'self';" in served.headers["content-security-policy"] and b"a jar" in served.read(), served.headers["content-security-policy"])
    call("storage.set", key="tea", value="绿茶")
    check("a plugin does only what it asked for", "result" in call("bots.list") and "not_permitted" in str(call("tasks.list")), str(call("tasks.list")))

    # Its tokens last so short that every call needs a new one.
    notes = Service(lasts=30)
    before = server.say("看笔记")
    began = server("POST", "/api/v1/connections", {"name": "Notes", "url": notes.root + "/mcp"})
    waits = until(lambda: (w := server("GET", "/api/v1/connections")["sign_ins"].get("notes")) and w["step"] != "asking" and w, 20) or {}
    if check("a service wants the user to sign in", waits.get("step") == "waiting", str(waits or began)):
        page = OPENER.open(waits["page"]).read().decode()
        seen = OPENER.open(notes.root + re.search(r"href='([^']+)'", page)[1]).read().decode()
        mine = until(lambda: server("GET", "/api/v1/connections")["connections"], 20) or [{}]
        check("it is connected after that", "Tomo" in seen and mine[0].get("tools") == 2 and not any(t in str(mine) for t in notes.access), str(mine))
        after = server.say("看笔记")
        check("a Bot uses it without seeing the sign-in", "没有笔记" in before and "知道笔记" in after and "3 月 18 日" in after and "有钥匙" not in after and notes.renewed > 0, after[-300:])
        server("DELETE", "/api/v1/connections/notes")
        check("it is gone when the user disconnects it", "没有笔记" in server.say("看笔记") and bool(until(lambda: not notes.access, 10)))

    box = Mailbox()
    def join(code):
        where = {"imap": f"127.0.0.1:{box.imap}", "smtp": f"127.0.0.1:{box.smtp}"}
        server("POST", "/api/v1/mailboxes", {"address": "me@example.com", "secret": code, **where})
        return until(lambda: (v := server("GET", "/api/v1/connections")) and v["sign_ins"].get("me-example-com", {"step": "done"})["step"] != "asking" and v, 20) or {}
    def use_mail(tool, **args):
        said = server.say(f"用邮箱〔{tool}|{json.dumps(args, ensure_ascii=False)}〕").split("邮箱答：", 1)[-1]
        try:
            return json.loads(said)
        except ValueError:
            return said
    refused = join("wrong")
    check("a wrong code of a mailbox is refused", refused["sign_ins"]["me-example-com"].get("problem") == "mail_refused" and not refused["connections"], str(refused["sign_ins"]))
    joined = join("code-1234")
    if check("a mailbox is connected without showing its code", bool(joined["connections"]) and "code-1234" not in str(joined), str(joined["connections"])[:300] + str(joined["sign_ins"])):
        newest = use_mail("search_mail")
        check("a Bot sees the newest mails first", [m["subject"] for m in newest["mails"]] == ["12 月发票", "This week in tools", "合同修改意见"] and newest["mails"][0]["unread"], str(newest)[:400])
        found = use_mail("search_mail", words="合同")
        check("Chinese words are found although the server cannot search for them", [m["id"] for m in found["mails"]] == [1], str(found)[:300])
        check("words in the text are found by the server", [m["id"] for m in use_mail("search_mail", words="evil")["mails"]] == [2])
        check("folders have their real names", use_mail("mail_folders")["folders"] == ["INBOX", "已发送"])
        read = use_mail("read_mail", id=3)
        check("a mail is read with the names of its files", "1280 元" in read["text"] and read["attachments"][0]["name"] == "发票 12月.txt", str(read)[:300])
        saved = use_mail("save_attachments", id=3)["saved"]
        check("its files land only in the folder of the Bot", [pathlib.Path(p).name for p in saved] == ["发票 12月.txt", "escape.txt"] and all(str(HOME) in p and pathlib.Path(p).exists() for p in saved), str(saved))
        made = use_mail("draft_mail", reply_to=1, body="小林你好：\n\n付款期限改为 30 天，没有问题。\n.\n谢谢", files=["报价.txt"])
        draft = (server.state()["mail_drafts"] or [{}])[0]
        check("a Bot writes a draft and nothing leaves", made.get("state") == "waiting for the user" and draft.get("to") == ["lin@example.com"] and draft["subject"] == "Re: 合同修改意见" and not box.sent, f"{made} {draft}"[:600])
        outside = use_mail("draft_mail", to=["a@b.cn"], subject="x", body="y", files=["../../../演示 项目/README.md", "/etc/hosts"])
        check("a file from elsewhere cannot be attached", "own folder" in str(outside) and len(server.state()["mail_drafts"]) == 1, str(outside)[:200])
        send = lambda d, **change: server("POST", f"/api/v1/mail-drafts/{d['id']}/send", {**{k: d[k] for k in ("version", "to", "cc", "subject", "body")}, **change})
        old = send(draft, version=1)
        box.refuse = {"lin@example.com"}
        send(draft)
        failed = until(lambda: (d := server.state()["mail_drafts"]) and d[0]["state"] == "failed" and d[0], 15) or {}
        check("an address that does not exist stops the mail", failed.get("problem") == "mail_rejected" and "no such user" in failed["words"] and not box.sent and old.get("error") == 409, f"{old} {failed}"[:400])
        box.refuse = set()
        first, second = send(draft, body=draft["body"] + "\n\n我"), send(draft)
        gone = until(lambda: not server.state()["mail_drafts"], 15)
        got = plain(box.sent[0][1]) if box.sent else {}
        wanted = [got.get("to"), got.get("subject"), got.get("files")] == ["lin@example.com", "Re: 合同修改意见", {"报价.txt": 10}] and got["text"].replace("\r", "").strip().endswith("\n.\n谢谢\n\n我")
        check("the user sends what they see, once", bool(gone) and len(box.sent) == 1 and wanted and "@example.com" in str(got["answers"]) and second.get("error") == 409, f"{first} {second} {got}"[:700])
        check("the chat and the Bot know of it", "邮件已发送" in str(server.state()["messages"][CHANNEL][-1]["content"]) and "知道发了" in server.say("用邮箱〔mail_folders|{}〕"))
        check("reading changed nothing in the mailbox", not box.seen)
        server("DELETE", "/api/v1/connections/me-example-com")

    def use(driver):
        now = server("GET", "/api/v1/query/settings")["settings"]
        now["bots"][0]["driver"] = driver
        return server("PUT", "/api/v1/arbiter/settings", now).get("error")
    check("an engine from the table can be chosen", use("omp") is None)
    answer = server.say("你是谁")
    check("it answers over ACP and uses the tools of Tomo", answer.endswith("你是谁，看到了项目"), answer[-200:])
    use("grok")
    server.say("在吗")
    told = server.state()["messages"][CHANNEL][-1].get("system_event") or {}
    check("without a sign-in it says what to run", told.get("reason") == "auth_expired" and "grok login" in told["detail"] and told.get("driver") == "grok", str(told))
    use("claude")

    print("      ", server.say("审一审")[-120:])
    reviews = server("GET", "/api/v1/reviews")["reviews"]
    items = [(i["title"], i["verdict"], bool(i["before"]["image"])) for r in reviews for i in r["items"]]
    check("suggestions of a Bot arrive", items == [("标题改大", "pending", True), ("删掉页脚", "pending", False)], str(reviews)[:400])
    if items:
        kind, body = server.raw(f"/api/v1/reviews/{reviews[0]['id']}/picture?item=0&side=before")
        check("with their pictures", kind == "image/png" and body == PIXEL, kind)
        for item, verdict in ((0, "accepted"), (1, "ignored")):
            server("PUT", f"/api/v1/reviews/{reviews[0]['id']}", {"item": item, "verdict": verdict})
        old = (server.last_run() or {"id": 0})["id"]
        sent = server("POST", f"/api/v1/reviews/{reviews[0]['id']}/send", {"start": True, "title": "按建议改"})
        took = until(lambda: (r := server.last_run()) and r["id"] > old and r["status"] != "working" and r, 90)
        kept = [i["verdict"] for i in server("GET", "/api/v1/reviews")["reviews"][0]["items"]]
        check("the accepted ones become a task of the Bot", sent.get("started") is True and bool(took) and took["status"] == "done" and kept == ["sent", "ignored"], f"{sent} {kept} {took}"[:500])

    # The Bot reports on that task by itself. Let it finish, so that its report is not taken for the next answer.
    until(lambda: (m := server.state()["messages"][CHANNEL]) and "按建议改好了" in m[-1]["content"] and not server.state()["live"].get(CHANNEL), 20)
    said = server.say("出卡片")
    asked = [m for m in server.state()["messages"][CHANNEL] if m.get("cards")]
    check("a Bot shows a card, and a wrong one comes back to it", bool(asked) and "错的退回" in said, said[:300])
    if asked:
        pick = {"message": asked[-1]["id"], "card": 0, "picks": {"color": ["蓝"]}}
        to = f"/api/v1/chat/channels/{urllib.parse.quote(CHANNEL)}/messages"
        sent, again = server("POST", to, {"card": pick}), server("POST", to, {"card": pick})
        check("a click on it is a message, once", sent["user_message"]["content"] == "蓝" and again.get("error") == 409, f"{sent} {again}"[:300])
        until(lambda: CHANNEL not in server.state()["live"], 20)

    run = server.order("把文件变小", "越改越小")
    if run:
        done = until(lambda: (r := server.last_run())["status"] != "working" and r, 90) or server.last_run()
        p = done.get("progress") or {}
        check("a task measures, keeps what helps and puts the rest back", done["status"] == "done" and [p.get(k) for k in ("first", "best", "target", "tries", "kept")] == [10, 4, 5, 4, 3], str(done)[:600])
        check("the files that measure stay", (REPO / "量.js").exists() and "大小.txt" in (REPO / "量.js").read_text("utf-8") and (REPO / "大小.txt").read_text("utf-8").strip() == "4" and not (REPO / "多余.txt").exists())
        check("the project gets one commit, not every try", "try" not in git("log", "--format=%s", "-8") and "把文件变小" in git("log", "--format=%s", "-3"), git("log", "--format=%s", "-8"))
        result = server("GET", f"/api/v1/results?run={done['id']}")
        check("every try is there to look at", "坏命令被退回 10 8留 8 7留锁 4留 没多余" in result["words"] and len(result["goal"]["tries"]) == 5, str(result)[:600])

    run = server.order("写一个文件", "写文件，长背景。")
    check("the task got the words of the user", "没有用户原话" not in server.text())
    check("a Bot starts a task", bool(run))
    if run:
        done = until(lambda: (r := server.last_run())["status"] != "working" and r, 120) or server.last_run()
        check("the task is done and merged", done["status"] == "done", json.dumps({k: done.get(k) for k in ("status", "reason", "note")}, ensure_ascii=False))
        check("the new file is in the project", (REPO / "中文 文件.txt").exists(), git("log", "--oneline", "-3"))
        text = (REPO / "说明.md").read_bytes()
        check("line endings stay as they were", text.count(b"\n") == 2 and text.count(b"\r\n") == (2 if WINDOWS else 0), repr(text[:60]))
        logs = "".join(p.read_text("utf-8") for p in HOME.glob("state/*/attempt-logs/*.jsonl"))
        check("npm test ran before the merge", "npm" in logs and "No checks apply" not in logs, "\n".join(l for l in logs.splitlines() if "[verify]" in l)[:600])
        heard = until(lambda: "收到「写好了」" in json.dumps(server.state()["messages"].get(CHANNEL, []), ensure_ascii=False), 20)
        check("a Bot that never stops is stopped, and its real words arrive", "again and again" in logs and bool(heard))
        look = lambda of: {
            "files": [f["name"] for f in of.get("files", [])], "changed": sorted(c["path"] for c in of.get("changed", [])),
            "check": of.get("check") and (of["check"]["ok"], "checked" in of["check"]["output"]), "words": bool(of.get("words")), "diff": "module.exports" in of.get("diff", ""),
        }
        wanted = {"files": ["月 报.html", "明细.csv"], "changed": sorted(["index.js", "中文 文件.txt", "说明.md", "看板.html"]), "check": (True, True), "words": True, "diff": True}
        RESULT = f"/api/v1/results?run={run['id']}"
        result = server("GET", RESULT)
        check("the result has its files, changes, check and words", look(result) == wanted, json.dumps(result, ensure_ascii=False)[:900])
        same = server("GET", "/api/v1/results?" + urllib.parse.urlencode({"repo": run["repo_path"], "item": run["work_item_id"]}))
        check("a project finds the same result", look(same) == wanted)
        kind, body = server.raw(RESULT.replace("results?", "results/content?") + "&file=0")
        check("a page comes as plain text", kind.startswith("text/plain") and body.decode() == "<h1>月报</h1>", kind)
        kind, body = server.raw(RESULT.replace("results?", "results/content?") + "&" + urllib.parse.urlencode({"path": "看板.html"}))
        check("a changed file can be read", body.decode() == "<p>看板</p>")
        for bad in ("package.json", "../stray.txt", ".git/config"):
            refused = server("GET", RESULT.replace("results?", "results/content?") + "&" + urllib.parse.urlencode({"path": bad}))
            check(f"another file cannot be read ({bad})", refused.get("error") == 404, str(refused))
        mark = server("GET", "/api/v1/query/views").get("results", {}).get(str(run["work_item_id"]))
        check("cards know about the result", mark == {"checked": True, "files": 2, "undone": False} and (done.get("checked"), len(done["files"])) == (True, 2), str(mark))
        def undo(**options):
            print("      ", server("POST", "/api/v1/results/undo", {"run": run["id"], **options}))
            return until(lambda: (u := server("GET", RESULT)["undo"]) and not u["running"] and u, 60)
        gone = undo()
        check("the user can undo the merge", bool(gone) and gone["undone"] and not (REPO / "index.js").exists() and (REPO / "说明.md").read_bytes().count(b"\n") == 1, str(gone))
        check("the card knows of it", bool(until(lambda: server.last_run().get("undone"), 10)))
        back = undo(redo=True)
        check("and bring it back", bool(back) and not back["undone"] and (REPO / "index.js").exists() and (REPO / "说明.md").read_bytes() == text, str(back))
        (REPO / "index.js").write_text("module.exports = 2;\n")
        dirty = undo()
        check("open changes of the user are left alone", bool(dirty) and dirty["why"] == "dirty" and "2" in (REPO / "index.js").read_text(), str(dirty))
        git("checkout", "--", "index.js")
        check("Git sees no open changes", git("status", "--short") == "", git("status", "--short"))

    for what in ("stopping a task", "killing Tomo"):
        STRAY.unlink(missing_ok=True)
        run = server.order("等着", "一直等")
        pids = until(lambda: STRAY.exists() and len(STRAY.read_text().split()) == 2 and STRAY.read_text().split(), 60)
        check(f"the long task runs ({what})", bool(pids))
        if not pids:
            continue
        if what == "stopping a task":
            print("      ", server.say(f"停任务〔{run['id']}〕")[-200:])
        else:
            server.process.kill()
            server.process.wait()
        gone = until(lambda: not any(alive(p) for p in pids), 20)
        if WINDOWS or what == "stopping a task":
            check(f"{what} ends all its programs", bool(gone), str(pids))
        elif not gone:
            subprocess.run(["kill", "-9", *pids])

    STRAY.unlink(missing_ok=True)
    server = Server()
    pids = until(lambda: STRAY.exists() and len(STRAY.read_text().split()) == 2 and STRAY.read_text().split(), 60)
    check("the task that was cut off goes on after a restart", bool(pids) and all(alive(p) for p in pids), str(pids))
    card = server.state()["runs"].get(str(RESULT.split("=")[1]), {})
    check("so is its card", card.get("checked") is True and len(card.get("files", [])) == 2, str(card)[:300])
    check("the result is still there after a restart", look(server("GET", RESULT)) == wanted)
    check("a plugin finds its data after a restart", jar().get("enabled") and call("storage.get", key="tea") == {"result": "绿茶"}, str(call("storage.get", key="tea")))
    answer = server.say("你还在吗")
    check("Tomo starts again after a hard end", "你还在吗" in answer, answer[-60:])
    server.say(f"停任务〔{server.last_run()['id']}〕")
    server.order("额度", "没额度")
    waits = until(lambda: (r := server.last_run()) and r["status"] != "working" and r, 40) or server.last_run()
    check("a long wait for quota is shown on the card", waits["status"] == "needs_you" and str(waits["reason"]).startswith("quota:"), f"{waits['status']} {waits['reason']}")
finally:
    server.process.kill()
    if failures:
        print("---- server log\n" + server.text()[-6000:])
        for log in HOME.glob("logs/*.log"):
            print(f"---- {log.name}\n" + log.read_text("utf-8", "replace")[-6000:])
        for log in HOME.glob("state/*/attempt-logs/*.jsonl"):
            print(f"---- {log}\n" + log.read_text("utf-8", "replace")[-4000:])

print("FAILED: " + ", ".join(failures) if failures else "all good")
sys.exit(1 if failures else 0)

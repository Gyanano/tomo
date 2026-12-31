#!/usr/bin/env python3
"""Runs whole tasks through a real server, with a script in place of a paid engine.

    python scripts/smoke-test.py path/to/ade-server
    python scripts/smoke-test.py path/to/ade-server --engines    # start the installed engines

The script is installed with npm like the real engines, so the way TOMO finds and starts programs
is part of the test. Written for the Windows build; it runs on any system.
"""
import json, os, pathlib, re, shutil, subprocess, sys, tempfile, time, urllib.parse, urllib.request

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
  const stop = [...prompt.matchAll(/停任务〔(\d+)〕/g)].pop();
  if (stop && prompt.includes("<tomo_main_chat>")) return end("停了：" + (await tool("stop_task", { task: "t" + stop[1] })));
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

failures = []


def check(what, ok, detail=""):
    print(("ok    " if ok else "FAIL  ") + what + (f"  {detail}" if detail or not ok else ""), flush=True)
    if not ok:
        failures.append(what)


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
        env = dict(os.environ, TOMO_HOME=str(HOME), ADE_DISABLE_SYSTEM_PROXY="1")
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
(package / "package.json").write_text(json.dumps({"name": "smoke-engine", "version": "1.0.0", "bin": {"claude": "cli.js"}}))
code = ENGINE.replace("PROJECT", json.dumps(str(REPO))).replace("STRAY", json.dumps(str(STRAY)))
(package / "cli.js").write_text(code, "utf-8", newline="\n")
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
    check("a new computer has one Bot and no group", [b["name"] for b in settings["bots"]] == ["TOMO"] and not settings["chat_groups"] and seen["fresh"], str(seen))
    check("it knows who is signed in", {"id": "claude", "signed_in": True} in seen["engines"])
    begun = [server("POST", "/api/v1/first-run", {"driver": "claude", "language": "zh-CN"}).get("begun") for _ in range(2)]
    greeting = server.state()["messages"].get(CHANNEL, [])
    check("TOMO greets the user once", begun == [True, False] and len(greeting) == 1 and "怎么称呼你" in greeting[0]["content"], str(begun))
    answer = server.say("你好，世界")
    check("a Bot answers in its chat", "你好，世界" in answer, answer[-60:])

    run = server.order("写一个文件", "写文件，长背景。")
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

    for what in ("stopping a task", "killing TOMO"):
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
    answer = server.say("你还在吗")
    check("TOMO starts again after a hard end", "你还在吗" in answer, answer[-60:])
    server.say(f"停任务〔{server.last_run()['id']}〕")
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

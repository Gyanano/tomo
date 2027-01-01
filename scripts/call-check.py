#!/usr/bin/env python3
# /// script
# dependencies = ["websockets>=15,<17"]
# ///
"""手动付费联调。先构建 ade-server，设置 DEEPSEEK_API_KEY，再运行 uv run scripts/call-check.py。"""
import io
import json
import os
import re
import subprocess
import sys
import tempfile
import time
import wave
from contextlib import contextmanager
from decimal import Decimal
from http.client import HTTPConnection, HTTPSConnection
from pathlib import Path
from struct import iter_unpack, pack

PROJECT = "青苔书店"
CASES = [
    ("闲聊", "你好呀，今天心情怎么样？"),
    ("问进度", "现在有正在进行的任务吗？"),
    ("中英混说", "在 English 里，good morning 是什么意思？"),
    ("交给 Bot 做事", "帮我查一下项目列表，只告诉我项目名称。"),
    ("中途打断", "你喜欢春天还是秋天？说说你的理由吧。"),
]


def require(ok, reason):
    if not ok:
        raise SystemExit(reason)


@contextmanager
def server(root, key):
    exe = Path(__file__).resolve().parents[1] / "target/debug/ade-server"
    if os.name == "nt":
        exe = exe.with_suffix(".exe")
    repo = root / PROJECT
    repo.mkdir()
    config = root / "home/config"
    config.mkdir(parents=True)
    bot = dict(id="check", name="小雨", role="助手", avatar="avatar-arch", enabled=True,
               driver="deepseek_api", sandbox_tier="native", persona_prompt="请用中文简短回答，最多四十字。")
    settings = dict(language="zh-CN", bots=[bot], api_providers={"deepseek": {"enabled": True}})
    (config / "settings.json").write_text(json.dumps(settings), encoding="utf-8")
    env = dict(os.environ, TOMO_HOME=str(config.parent), TOMO_NO_BROWSER="1",
               ADE_DISABLE_SYSTEM_PROXY="1", DEEPSEEK_API_KEY=key)
    with subprocess.Popen([exe, "--init", "--repo", repo], cwd=root, env=env, stdout=subprocess.PIPE,
                          stderr=subprocess.DEVNULL) as proc:
        try:
            for line in proc.stdout:
                match = re.search(rb"http://127\.0\.0\.1:(\d+)/#token=(\w+)", line)
                if match:
                    break
            else:
                sys.exit("ade-server 未启动")
            port, token = match.groups()
            host = "127.0.0.1:" + port.decode()

            def query(path):
                conn = HTTPConnection(host, timeout=10)
                try:
                    conn.request("GET", "/api/v1/" + path, headers={"x-ade-arbiter-token": token})
                    return json.load(conn.getresponse())
                finally:
                    conn.close()

            yield host, query
        finally:
            proc.terminate()
            try:
                proc.wait(10)
            except subprocess.TimeoutExpired:
                proc.kill()


def recording(pcm):
    # 24 kHz 转 16 kHz。每三个采样按覆盖时间加权成两个。
    require(0 < len(pcm) <= 48000 * 15 and len(pcm) % 2 == 0, "输入录音异常")
    samples = iter_unpack("<hhh", pcm[:len(pcm) // 6 * 6])
    out = io.BytesIO()
    with wave.open(out, "wb") as wav:
        wav.setparams((1, 2, 16000, 0, "NONE", ""))
        wav.writeframes(b"".join(pack("<hh", (2*a+b)//3, (b+2*c)//3) for a, b, c in samples))
    return out.getvalue()


def reply(ws, key, interrupt=False):
    heard = words = ""
    asr = first = sent = None
    queued = 0
    deadline = time.monotonic() + 45
    while True:
        frame = ws.recv(timeout=max(0, deadline - time.monotonic()))
        now = time.monotonic()
        if isinstance(frame, bytes):
            require(frame and len(frame) % 2 == 0, "无效 PCM")
            queued += len(frame)
            if first is None and any(abs(n) >= 200 for n, in iter_unpack("<h", frame)):
                first = now
            if interrupt and first and not sent and queued >= 48000 * 0.6:
                # Simulate a player with audio still queued when the user interrupts.
                time.sleep(max(0, first + 0.4 - now))
                sent = time.monotonic()
                ws.send(json.dumps({"type": "interrupt", "played_ms": 400}))
            continue
        require(key not in frame, "通话返回了敏感信息")
        msg = json.loads(frame)
        if msg["type"] == "error":
            sys.exit("通话失败 " + msg["code"])
        if msg.get("state") == "listening":
            require(first and words, "没有收到回答音频或字幕")
            if interrupt:
                require(sent, "未打断")
                print(f"打断后恢复监听 {now-sent:.3f} 秒")
            return heard, asr, first, words
        if msg["type"] == "subtitle" and not sent:
            if msg["role"] == "user":
                heard, asr = msg["text"], now
            else:
                words += msg["text"]
                require(len(words) <= 120, "回复过长，停止联调")


def check(host, query, key):
    from websockets.sync.client import connect

    provider = query("arbiter/settings")["api_provider_status"]["deepseek"]
    require(provider["ready"], "临时 Bot 未配置好")
    base = provider["default_base_url"]
    require(base.startswith("https://"), "无效的服务地址")

    def request(path, body=None):
        conn = HTTPSConnection(base.removeprefix("https://"), timeout=20)
        try:
            headers = {"Authorization": "Bearer " + key, "Content-Type": "application/json"}
            conn.request("POST" if body else "GET", path, json.dumps(body) if body else None, headers)
            response = conn.getresponse()
            require(response.status == 200, f"{path} HTTP {response.status}")
            return response.read()
        finally:
            conn.close()

    def balance():
        rows = json.loads(request("/user/balance"))["balance_infos"]
        return next(Decimal(r["total_balance"]) for r in rows if r["currency"] == "CNY")

    initial = balance()
    with connect(f"ws://{host}/api/v1/voice/call?bot=check", origin="http://" + host,
                 proxy=None, compression=None) as ws:
        require(json.loads(ws.recv(timeout=10)).get("state") == "listening", "通话未就绪")
        for case, text in CASES:
            require(initial - balance() < 1, "停止联调，保留费用余量")
            print(case, text, flush=True)
            wav = recording(request("/v1/tools/tts", dict(text=text, voice_id="tide", format="pcm")))
            end = time.monotonic()
            time.sleep(0.7)  # 模拟桌面端等到连续 70 帧静音。上传时同样去掉尾部静音。
            upload = time.monotonic()
            ws.send(wav)
            cut = case == "中途打断"
            heard, asr, first, words = reply(ws, key, cut)
            require(heard and asr and key not in heard + words, "识别结果或字幕异常")
            print(f"识别 {heard}  回答 {words}  识别 {asr-upload:.3f}  首音 {first-upload:.3f}"
                  f"  含断句 {first-end:.3f} 秒", flush=True)
            if case == "交给 Bot 做事":
                require("我去办" in words, "未收到交办确认")
                report = reply(ws, key)[3]
                require(PROJECT in report and key not in report, "播报未包含实际项目名")
                print("Bot 结果播报", report, flush=True)
            messages = query("chat/state")["messages"]["bot:check"]
            require(sum(m["role"] == "user" and m["content"] == heard for m in messages) == 1,
                    "主聊天未按原话记入一次")
            if case == "交给 Bot 做事":
                require(sum(PROJECT in m["content"] for m in messages if m["role"] == "bot") >= 2,
                        "未找到主聊天原始结果和口语转述")
            if cut:
                prefix = messages[-1]["content"]
                require(messages[-1]["role"] == "bot" and 0 < len(prefix) < len(words)
                        and words.startswith(prefix), "打断后未只保留已播前缀")
        ws.send('{"type":"hang_up"}')
    print("联调期间账户余额减少", initial - balance(), "元")


if __name__ == "__main__":
    secret = os.environ.pop("DEEPSEEK_API_KEY", "").strip()
    require(secret, "未设置 DEEPSEEK_API_KEY，未启动服务或发起请求。")
    try:
        with tempfile.TemporaryDirectory(prefix="tomo-call-") as folder:
            with server(Path(folder).resolve(), secret) as local:
                check(*local, secret)
    except Exception as error:
        # HTTP、WebSocket 异常可能包含请求头或服务返回的原文。
        sys.exit("联调失败 " + type(error).__name__)

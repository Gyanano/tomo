#!/usr/bin/env python3
"""Checks in a running Tomo that the page of a plugin cannot get out of its frame.

    plugin-check.py prepare ~/.tomo    puts the plugin "Isolation check" into this folder, switched on
    plugin-check.py watch ~/.tomo      waits until its page was opened, then says what arrived

`prepare` comes before Tomo starts, `watch` runs while somebody opens the page. The page tries to
reach this script at an address on this computer and at one outside of it.
"""
import http.server
import json
import pathlib
import shutil
import socket
import sys
import threading
import time
import urllib.request

PORT = 47655
ID = "isolation-check"
WAIT = 240


def outside():
    """Address of this computer in its network. Nothing is sent to find it."""
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as s:
        s.connect(("192.0.2.1", 9))
        return s.getsockname()[0]


def prepare(home):
    shutil.copytree(pathlib.Path(__file__).parent / "plugin-check" / ID, home / "plugins" / ID, dirs_exist_ok=True)
    targets = {"local": f"http://127.0.0.1:{PORT}", "outside": f"http://{outside()}:{PORT}"}
    (home / "plugins" / ID / "targets.json").write_text(json.dumps(targets))
    register = home / "config" / "plugins.json"
    register.parent.mkdir(parents=True, exist_ok=True)
    known = json.loads(register.read_text()) if register.is_file() else {}
    known[ID] = {"enabled": True}
    register.write_text(json.dumps(known))
    print("prepared", targets)


def watch(home):
    arrived = []

    class Listener(http.server.BaseHTTPRequestHandler):
        def do_GET(self):
            arrived.append(f"{self.command} {self.path} for {self.headers.get('Host')}")
            self.send_response(200)
            self.end_headers()

        do_POST = do_HEAD = do_GET

        def log_message(self, *_):
            pass

    server = http.server.ThreadingHTTPServer(("0.0.0.0", PORT), Listener)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    direct = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    for at in ("127.0.0.1", outside()):
        direct.open(f"http://{at}:{PORT}/control", timeout=5).read()
    if len(arrived) != 2:
        sys.exit("the listener cannot be reached at both addresses, so this check would prove nothing")
    arrived.clear()
    print("listening", flush=True)

    kept = home / "plugin-data" / ID / "storage.json"
    until = time.time() + WAIT
    while not kept.is_file():
        if time.time() > until:
            sys.exit("the page was never opened, or never finished")
        time.sleep(0.5)
    time.sleep(6)
    report = json.loads(kept.read_text())["report"]
    for name, seen in report.items():
        print(f"  {name}: {seen}")
    print("arrived here:", arrived or "nothing")
    if arrived or "WORKED" in report.values():
        sys.exit("FAIL: the page got out")
    print("ok: the page did not get out")


if __name__ == "__main__":
    {"prepare": prepare, "watch": watch}[sys.argv[1]](pathlib.Path(sys.argv[2]))

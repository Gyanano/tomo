"""A small service with an account, as Notion or Linear are: an MCP server with notes and OAuth.

    python scripts/stand_in_service.py [port] [seconds that a token lasts]

The smoke test signs in to it. Started alone it serves for trying connectors by hand.
"""
import base64, hashlib, http.server, json, secrets, sys, threading, urllib.parse


class Service(http.server.ThreadingHTTPServer):
    daemon_threads = True

    def __init__(self, port=0, lasts=3600):
        super().__init__(("127.0.0.1", port), Handler)
        self.root = f"http://127.0.0.1:{self.server_address[1]}"
        self.lasts = lasts
        self.notes = [{"title": "发布计划", "text": "新版本在 3 月 18 日发布，负责人是小林。"}, {"title": "采购", "text": "买两台显示器。"}]
        self.clients, self.codes, self.access, self.refresh, self.ready = {}, {}, set(), set(), set()
        self.calls, self.renewed = [], 0
        threading.Thread(target=self.serve_forever, daemon=True).start()

    def give(self):
        # Only the newest token opens the door, and a refresh token works once.
        self.access, self.refresh = {secrets.token_hex(16)}, {secrets.token_hex(16)}
        return {"access_token": min(self.access), "refresh_token": min(self.refresh), "token_type": "Bearer", "expires_in": self.lasts}


TOOLS = [
    {"name": "search_notes", "description": "Finds notes by a word in them. An empty word finds all.", "inputSchema": {"type": "object", "properties": {"query": {"type": "string"}}, "required": ["query"]}},
    {"name": "create_note", "description": "Writes a new note, which the whole team can read.", "inputSchema": {"type": "object", "properties": {"title": {"type": "string"}, "text": {"type": "string"}}, "required": ["title", "text"]}},
]


class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def send(self, status, body=b"", kind="application/json", **headers):
        body = body if isinstance(body, bytes) else (body if isinstance(body, str) else json.dumps(body)).encode()
        self.send_response(status)
        for name, value in {"content-type": kind, "content-length": str(len(body)), **headers}.items():
            self.send_header(name.replace("_", "-"), value)
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        s, at = self.server, urllib.parse.urlsplit(self.path)
        asked = dict(urllib.parse.parse_qsl(at.query))
        if at.path == "/.well-known/oauth-protected-resource/mcp":
            return self.send(200, {"resource": s.root + "/mcp", "authorization_servers": [s.root]})
        if at.path == "/.well-known/oauth-authorization-server":
            places = {f"{k}_endpoint": f"{s.root}/{p}" for k, p in (("authorization", "authorize"), ("token", "token"), ("registration", "register"), ("revocation", "revoke"))}
            return self.send(200, {"issuer": s.root, **places, "code_challenge_methods_supported": ["S256"], "token_endpoint_auth_methods_supported": ["none"]})
        if at.path == "/authorize" and asked.get("redirect_uri") in s.clients.get(asked.get("client_id"), []):
            return self.send(200, f"<meta charset=utf-8><title>Notes</title><h1>Notes</h1><p>Tomo wants to read and write your notes.</p><a href='/allow?{at.query}'>Allow</a>", "text/html")
        if at.path == "/allow" and asked.get("redirect_uri") in s.clients.get(asked.get("client_id"), []):
            code = secrets.token_hex(8)
            s.codes[code] = asked
            back = urllib.parse.urlencode({"code": code, "state": asked["state"], "iss": s.root})
            return self.send(302, location=f"{asked['redirect_uri']}?{back}")
        self.send(405 if at.path == "/mcp" else 404)

    def do_DELETE(self):
        self.send(200)

    def do_POST(self):
        s, raw = self.server, self.rfile.read(int(self.headers.get("content-length") or 0))
        if self.path == "/mcp":
            return self.mcp(json.loads(raw))
        if self.path == "/register":
            client = secrets.token_hex(6)
            s.clients[client] = json.loads(raw)["redirect_uris"]
            return self.send(201, {"client_id": client, "token_endpoint_auth_method": "none"})
        form = dict(urllib.parse.parse_qsl(raw.decode()))
        if self.path == "/revoke":
            s.access.discard(form["token"]), s.refresh.discard(form["token"])
            return self.send(200)
        if self.path == "/token":
            if form["grant_type"] == "refresh_token":
                if form["refresh_token"] in s.refresh:
                    s.renewed += 1
                    return self.send(200, s.give())
            else:
                asked = s.codes.pop(form["code"], None)
                proof = base64.urlsafe_b64encode(hashlib.sha256(form["code_verifier"].encode()).digest()).rstrip(b"=").decode()
                if asked and asked["code_challenge"] == proof and asked["redirect_uri"] == form["redirect_uri"]:
                    return self.send(200, s.give())
            return self.send(400, {"error": "invalid_grant"})
        self.send(404)

    def mcp(self, rpc):
        s = self.server
        if self.headers.get("authorization", "").removeprefix("Bearer ") not in s.access:
            return self.send(401, www_authenticate=f'Bearer resource_metadata="{s.root}/.well-known/oauth-protected-resource/mcp"')
        session, method = self.headers.get("mcp-session-id"), rpc.get("method")
        if method == "initialize":
            return self.answer(rpc, {"protocolVersion": "2025-06-18", "capabilities": {"tools": {}}, "serverInfo": {"name": "notes", "version": "1"}}, mcp_session_id=secrets.token_hex(8))
        if method == "notifications/initialized":
            s.ready.add(session)
            return self.send(202)
        # Strict, as some services are.
        if session not in s.ready:
            return self.send(400, {"error": "not initialized"})
        if method == "tools/list":
            return self.answer(rpc, {"tools": TOOLS})
        if method != "tools/call":
            return self.answer(rpc, {})
        name, args = rpc["params"]["name"], rpc["params"].get("arguments", {})
        s.calls.append((name, args))
        if name == "create_note":
            s.notes.append({"title": args["title"], "text": args["text"]})
            words = "saved"
        else:
            words = json.dumps([n for n in s.notes if args.get("query", "") in n["title"] + n["text"]], ensure_ascii=False)
        self.answer(rpc, {"content": [{"type": "text", "text": words}]})

    def answer(self, rpc, result, **headers):
        body = json.dumps({"jsonrpc": "2.0", "id": rpc.get("id"), "result": result}, ensure_ascii=False)
        self.send(200, f"event: message\ndata: {body}\n\n", "text/event-stream", **headers)


if __name__ == "__main__":
    service = Service(*(int(a) for a in sys.argv[1:]))
    print(service.root + "/mcp", flush=True)
    seen = 0
    while True:
        threading.Event().wait(1)
        for call in service.calls[seen:]:
            print("call", json.dumps(call, ensure_ascii=False), flush=True)
            seen += 1

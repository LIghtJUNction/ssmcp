#!/usr/bin/env python3
"""Loopback fixture for adb reverse tcp:18777 tcp:18777. No host resources are accessed."""
import json
import re
import time
from collections import Counter
from http.server import BaseHTTPRequestHandler, HTTPServer
from secrets import token_hex
from urllib.parse import urlencode

ORIGIN = "http://127.0.0.1:18777"


def catalog(hosts):
    guide = "# SSMCP\n\n从 /_hosts 选择设备，浏览已授权的目录和文件。\n"
    # Old relays interleave default mounts and devices in the account listing.
    shared = {"SKILLS.md": guide, "bash": None, "transfers": {}}
    for name in hosts:
        shared["~" + name] = {"$$skills": {}, "SKILLS.md": guide, "bash": None,
                              "p2mcp": {}, "transfers": {"SKILLS.md": "Project notes"}}
    return {"AGENTS.md": guide, "_users": {"light": shared}, "_hosts": {
        name: {
            "projects": {
                "notes": {"README.md": f"# {name}\n\n工作笔记与项目资料。\n",
                          "研究 & 设计 ; 02.md": "文件名中的符号会作为普通文本处理。"},
                "motion": {"timing.json": '{\n  "duration": 180,\n  "easing": "ease-out"\n}'},
            },
            "documents": {"日程.txt": "周一 10:00  设计评审\n周三 16:00  产品演示"},
            "AGENTS.md": guide, "_skills": {}, "bash": None,
        } for name in hosts}}


roots = {"/mcp": catalog(["light", "Studio", "pixel-9", "relay-01"]),
         "/mcp/other": catalog(["archive", "lab"])}
second_root = catalog(["second-account-only"])
identities = {"demo": "a"*43, "demo2": "b"*43}
resources = {"relay://guide": ("使用指南", "点击设备名称，打开挂载目录。"),
             "relay://workspace": ("工作区说明", "只读预览可用，设备上的文件保持不变。")}
pending = {
    "login": dict(id="login", title="登录新设备", detail="MacBook Air · macOS", mode="number", digits=4),
    "notes": dict(id="notes", title="读取项目文档", detail="Studio · /projects/notes", mode="tap"),
}
sessions = {}
actions = {}
counts = Counter()


def result(data):
    text = data.get("text", json.dumps(data, ensure_ascii=False))
    return {"structuredContent": data, "content": [{"type": "text", "text": text}]}


def deny():
    return {"isError": True, "content": [{"type": "text", "text": "Permission denied"}]}


def action_status(key):
    record = actions[key]
    if record["status"] == "pending" and record["expires_at"] <= time.time():
        record["status"] = "expired"
        pending.pop(key, None)
    return record


def request_access(args):
    path, kind = args["path"], args["kind"]
    if not path.startswith("/_hosts/"):
        return deny()
    if kind == "permissions":
        if set(args) != {"path", "kind", "mode"} or not re.fullmatch(r"0?[0-7]{3}", args["mode"]):
            return deny()
        title, detail = "修改资源权限", f"{path} · {args['mode']}"
    elif kind in ("grant", "revoke"):
        name = args["user"]
        if not re.fullmatch(r"[A-Za-z][A-Za-z0-9_-]{1,30}[A-Za-z0-9]", name):
            return deny()
        detail = f"{path} · {name}"
        if kind == "grant":
            if (set(args) != {"path", "kind", "user", "permissions", "expires_in"}
                    or args["permissions"] not in ("r--", "rw-", "r-x", "rwx")
                    or type(args["expires_in"]) is not int or not 0 <= args["expires_in"] <= 31536000):
                return deny()
            title = "共享资源"
            duration = f"{args['expires_in']} 秒" if args["expires_in"] else "直到撤销"
            detail += f" · {args['permissions']} · {duration}"
        else:
            if set(args) != {"path", "kind", "user"}:
                return deny()
            title = "撤销共享"
    else:
        return deny()
    key, expiry = token_hex(16), int(time.time()) + 600
    actions[key] = dict(status="pending", expires_at=expiry)
    pending[key] = dict(id=key, title=title, detail=detail, mode="tap", expires_at=expiry)
    counts["created." + kind] += 1
    return result(dict(status="human_action_required", action_id=key, expires_at=expiry,
                       summary=f"{title} · {detail}", url=ORIGIN + "/_/actions/" + key))


def browse(root, command):
    managed = root is roots["/mcp"]
    verb, _, raw = command.partition(" ")
    counts["shell." + (verb if verb in ("help", "ls", "read", "access", "action") else "other")] += 1
    if verb == "help":
        help_text = "ls PATH\nread PATH"
        if managed:
            help_text += "\naccess JSON   Request a human-confirmed resource operation\naction ID   Read an action's status"
        return {"content": [{"type": "text", "text": help_text}]}
    if verb == "action":
        return result(action_status(raw)) if managed and raw in actions else deny()
    args = json.loads(raw)
    path = args["path"]
    item = root
    if path != "/":
        for part in path[1:].split("/"):
            item = item[part]
    if verb == "access":
        return request_access(args) if managed else deny()
    data = {"path": path}
    if verb == "ls" and isinstance(item, dict):
        entries = []
        for name, value in item.items():
            directory = isinstance(value, dict)
            entry = dict(name=name, path=path.rstrip("/") + "/" + name,
                         kind="directory" if directory else "file",
                         mode="0555" if directory else "0500" if value is None else "0444")
            if isinstance(value, str):
                entry.update(size=len(value.encode()), mimeType="text/plain")
            if managed and entry["path"].startswith("/_hosts/"):
                device, _, relative = entry["path"][len("/_hosts/"):].partition("/")
                query = urlencode(dict(owner="atelier", device=device, path="/" + relative))
                entry.update(can_manage=True, access_url=ORIGIN + "/_/resource?" + query)
            entries.append(entry)
        data.update(entries=entries, kind="directory", mode="0555")
    elif verb == "read" and isinstance(item, str):
        size = len(item.encode())
        data.update(text=item, offset=0, size=size, next_offset=size, eof=True)
    else:
        return deny()
    return result(data)


class Fixture(BaseHTTPRequestHandler):
    def send(self, code, obj=None, session=None):
        body = b"" if obj is None else json.dumps(obj, ensure_ascii=False).encode()
        self.send_response(code)
        if session:
            self.send_header("Mcp-Session-Id", session)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def auth(self, value):
        return self.headers.get("Authorization") == "Bearer " + value

    def consumer(self):
        token = self.headers.get("Authorization", "").removeprefix("Bearer ")
        if token not in identities or (token == "demo2" and self.path != "/mcp"):
            return None
        pinned = self.headers.get("SSMCP-Account-Identity")
        if pinned is not None and pinned != identities[token]:
            return None
        return token

    def do_HEAD(self):
        token = self.consumer()
        if self.path != "/mcp" or token is None:
            self.send_response(403)
        else:
            self.send_response(204)
            self.send_header("SSMCP-Account-Identity", identities[token])
            self.send_header("Cache-Control", "no-store")
        self.end_headers()

    def do_GET(self):
        if self.path == "/__fixture/counts":
            return self.send(200, counts) if self.auth("fixture-owner") else self.send(401)
        if self.path != "/oauth/mobile":
            return self.send(404)
        if self.auth("fixture-owner2"):
            return self.send(200, dict(account="second", requests=[]))
        if not self.auth("fixture-owner"):
            return self.send(401)
        counts["mobile.list"] += 1
        for key in list(pending):
            if key in actions:
                action_status(key)
        for request in pending.values():
            request.setdefault("expires_at", int(time.time()) + 900)
        self.send(200, dict(account="atelier", requests=list(pending.values())))

    def decide(self, body):
        if not self.auth("fixture-owner"):
            return self.send(401)
        request = pending.get(body.get("id"))
        if not request or request.get("expires_at", time.time() + 1) <= time.time():
            return self.send(410)
        if body.get("decision") not in ("approve", "deny"):
            return self.send(400)
        if body["decision"] == "approve" and request["mode"] == "number" and body.get("number") != "4827":
            return self.send(400)
        if request["id"] in actions:
            actions[request["id"]]["status"] = "completed" if body["decision"] == "approve" else "rejected"
        counts["mobile." + body["decision"]] += 1
        del pending[request["id"]]
        self.send(200, {"ok": True})

    def do_DELETE(self):
        sid = self.headers.get("Mcp-Session-Id")
        token = self.consumer()
        if token is None:
            return self.send(401)
        if sessions.get(sid) != (self.path, token):
            return self.send(404)
        del sessions[sid]
        self.send(204)

    def do_POST(self):
        try:
            size = int(self.headers.get("Content-Length", 0))
            if not 0 < size <= 65536:
                return self.send(400)
            body = json.loads(self.rfile.read(size))
            if self.path == "/oauth/mobile":
                return self.decide(body)
            if self.path not in roots:
                return self.send(404)
            token = self.consumer()
            if token is None:
                return self.send(401)
            self.mcp(body, token)
        except (KeyError, ValueError, TypeError, AttributeError):
            self.send(400)

    def mcp(self, body, token):
        method, params = body["method"], body.get("params", {})
        if method in ("initialize", "tools/list", "tools/call", "resources/list", "resources/read"):
            counts[method] += 1
        sid = self.headers.get("Mcp-Session-Id")
        reply = {"jsonrpc": "2.0", "id": body.get("id")}
        if method == "initialize":
            sid = token_hex(16)
            sessions[sid] = (self.path, token)
            result = dict(protocolVersion="2025-11-25", capabilities={"tools": {}, "resources": {}},
                          serverInfo={"name": "ssmcp-filesystem", "version": "0.20.2"})
        elif sessions.get(sid) != (self.path, token):
            return self.send(404)
        elif method == "notifications/initialized":
            return self.send(202)
        elif method == "tools/list":
            result = {"tools": [{"name": "shell", "description": "浏览挂载资源",
                                 "inputSchema": {"type": "object", "properties": {"command": {"type": "string"}}}}]}
        elif method == "tools/call" and params.get("name") == "shell":
            result = browse(second_root if token == "demo2" else roots[self.path], params["arguments"]["command"])
        elif method == "resources/list":
            result = {"resources": [dict(uri=k, name=v[0], mimeType="text/plain") for k, v in resources.items()]}
        elif method == "resources/read":
            uri = params["uri"]
            result = {"contents": [dict(uri=uri, text=resources[uri][1], mimeType="text/plain")]}
        else:
            return self.send(200, dict(reply, error={"code": -32601, "message": "Method unavailable"}))
        self.send(200, dict(reply, result=result), sid if method == "initialize" else None)


if __name__ == "__main__":
    HTTPServer(("127.0.0.1", 18777), Fixture).serve_forever()

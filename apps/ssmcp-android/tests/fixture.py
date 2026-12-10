#!/usr/bin/env python3
"""Loopback fixture for adb reverse tcp:18777 tcp:18777. No host resources are accessed."""
import json
import time
from http.server import BaseHTTPRequestHandler, HTTPServer
from secrets import token_hex


def catalog(hosts):
    guide = "# SSMCP\n\n从 /_hosts 选择设备，浏览已授权的目录和文件。\n"
    return {"SKILLS.md": guide, "_hosts": {
        name: {
            "projects": {
                "notes": {"README.md": f"# {name}\n\n工作笔记与项目资料。\n",
                          "研究 & 设计 ; 02.md": "文件名中的符号会作为普通文本处理。"},
                "motion": {"timing.json": '{\n  "duration": 180,\n  "easing": "ease-out"\n}'},
            },
            "documents": {"日程.txt": "周一 10:00  设计评审\n周三 16:00  产品演示"},
            "SKILLS.md": guide, "bash": None,
        } for name in hosts}}


roots = {"/mcp": catalog(["light", "Studio", "pixel-9", "relay-01"]),
         "/mcp/other": catalog(["archive", "lab"])}
resources = {"relay://guide": ("使用指南", "点击设备名称，打开挂载目录。"),
             "relay://workspace": ("工作区说明", "只读预览可用，设备上的文件保持不变。")}
pending = {
    "login": dict(id="login", title="登录新设备", detail="MacBook Air · macOS", mode="number", digits=4),
    "notes": dict(id="notes", title="读取项目文档", detail="Studio · /projects/notes", mode="tap"),
}
sessions = {}


def browse(root, command):
    verb, raw = command.split(" ", 1)
    args = json.loads(raw)
    path = args["path"]
    item = root
    if path != "/":
        for part in path[1:].split("/"):
            item = item[part]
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
            entries.append(entry)
        data.update(entries=entries, kind="directory", mode="0555")
    elif verb == "read" and isinstance(item, str):
        size = len(item.encode())
        data.update(text=item, offset=0, size=size, next_offset=size, eof=True)
    else:
        return {"isError": True, "content": [{"type": "text", "text": "Permission denied"}]}
    return {"structuredContent": data, "content": [{"type": "text", "text": data.get("text", json.dumps(data))}]}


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

    def do_GET(self):
        if self.path != "/oauth/mobile":
            return self.send(404)
        if not self.auth("fixture-owner"):
            return self.send(401)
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
        del pending[request["id"]]
        self.send(200, {"ok": True})

    def do_DELETE(self):
        sid = self.headers.get("Mcp-Session-Id")
        if not self.auth("demo"):
            return self.send(401)
        if sessions.get(sid) != self.path:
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
            if not self.auth("demo"):
                return self.send(401)
            self.mcp(body)
        except (KeyError, ValueError, TypeError, AttributeError):
            self.send(400)

    def mcp(self, body):
        method, params = body["method"], body.get("params", {})
        sid = self.headers.get("Mcp-Session-Id")
        reply = {"jsonrpc": "2.0", "id": body.get("id")}
        if method == "initialize":
            sid = token_hex(16)
            sessions[sid] = self.path
            result = dict(protocolVersion="2025-11-25", capabilities={"tools": {}, "resources": {}},
                          serverInfo={"name": "ssmcpd", "version": "0.20.2"})
        elif sessions.get(sid) != self.path:
            return self.send(404)
        elif method == "notifications/initialized":
            return self.send(202)
        elif method == "tools/list":
            result = {"tools": [{"name": "shell", "description": "浏览挂载资源",
                                 "inputSchema": {"type": "object", "properties": {"command": {"type": "string"}}}}]}
        elif method == "tools/call" and params.get("name") == "shell":
            result = browse(roots[self.path], params["arguments"]["command"])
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

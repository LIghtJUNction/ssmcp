#!/usr/bin/env python3
"""Only synthetic files, isolated loopback receiver for the preview UI fixture."""
import base64
import json
import time
from http.server import ThreadingHTTPServer
import fixture as f


# Fixed 4×3 synthetic RGB PNG; exact bytes are stable across host zlib versions.
image = bytes.fromhex(
    "89504e470d0a1a0a0000000d49484452000000040000000308020000003b963991"
    "0000001049444154789c6350ea3803470c3839004e1a1189333c70990000000049454e44ae426082"
)
original = f.browse
for root in (f.roots["/mcp"], f.second_root):
    for host in root["_hosts"].values():
        host["preview-fixture"] = {"small.png": "synthetic-image",
                                   "slow.png": "synthetic-image",
                                   "wrong.png": "synthetic-image"}


def browse(root, command):
    verb, _, arg = command.partition(" ")
    if verb == "read" and arg.startswith("{"):
        args = json.loads(arg)
        path = args.get("path", "")
        parts = path[1:].split("/")
        if (len(parts) == 4 and parts[0] == "_hosts" and parts[1] in root["_hosts"]
                and parts[2] == "preview-fixture" and parts[3] in ("small.png", "slow.png", "wrong.png")):
            if parts[3] == "slow.png":
                time.sleep(2)
            body = b"not an image" if parts[3] == "wrong.png" else image
            start, limit = args.get("offset", 0), args.get("limit", 128 * 1024)
            data = body[start:start + limit]
            return f.result(dict(path=path, size=len(body), offset=start,
                                 next_offset=start+len(data), eof=start+len(data)==len(body),
                                 base64=base64.b64encode(data).decode()))
    return original(root, command)


if __name__ == "__main__":
    f.browse = browse
    ThreadingHTTPServer(("127.0.0.1", 18777), f.Fixture).serve_forever()

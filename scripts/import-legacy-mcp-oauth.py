#!/usr/bin/env python3
"""Import active public-client grants for the same /mcp audience while Meter is stopped."""

import argparse
import base64
import fcntl
import hashlib
import json
import os
from pathlib import Path
import re
import stat
import tempfile
import time
import tomllib

MAX_FILE = 16 * 1024 * 1024
MAX_GRANTS = 16_384


def private(path, flags=os.O_RDONLY):
    fd = os.open(path, flags | os.O_NOFOLLOW | os.O_NONBLOCK)
    info = os.fstat(fd)
    if (
        not stat.S_ISREG(info.st_mode)
        or stat.S_IMODE(info.st_mode) != 0o600
        or info.st_uid != os.geteuid()
        or info.st_nlink != 1
        or info.st_size > MAX_FILE
    ):
        os.close(fd)
        raise ValueError("Expected a private, service-owned OAuth state file")
    return os.fdopen(fd, "rb" if flags == os.O_RDONLY else "r+b")


def b64(value):
    return base64.urlsafe_b64encode(value).decode("ascii").rstrip("=")


def digest(value):
    result = bytes(value)
    if len(result) != 32:
        raise ValueError("Invalid legacy grant digest")
    return result


def legacy_grants(registry, issuer):
    with private(registry.with_name(registry.name + ".lock")) as lease:
        fcntl.flock(lease, fcntl.LOCK_SH | fcntl.LOCK_NB)
        with private(registry) as file:
            clients = tomllib.load(file)
        with private(registry.with_name(registry.name + ".grants.json")) as file:
            grants = json.load(file)
    if any(doc["version"] != 1 or doc["issuer"] != issuer for doc in (clients, grants)):
        raise ValueError("Legacy issuer or state version does not match")

    now = time.time_ns() // 1_000_000
    resource = f"{issuer}/mcp"
    families = {digest(family["key"]): family for family in grants["families"]}
    if len(families) != len(grants["families"]):
        raise ValueError("Duplicate legacy grant family")

    imports = {}
    seen = set()
    for refresh in grants["refresh"]:
        key = digest(refresh["key"])
        if key in seen:
            raise ValueError("Duplicate legacy refresh digest")
        seen.add(key)
        family = families[digest(refresh["family"])]
        if refresh["used"] or family["resource"] != resource or family["provider"] != "github":
            continue
        client_id = family["client_id"]
        client = clients["clients"].get(client_id)
        if (
            not re.fullmatch(r"client_[A-Za-z0-9_-]{43}", client_id)
            or not client
            or client["method"] != "none"
            or client.get("secret_hash") is not None
            or not client["refresh"]
        ):
            continue
        subject = family["subject"]
        if not re.fullmatch(r"[1-9][0-9]{0,19}", subject) or int(subject) > 2**64 - 1:
            continue
        expires = min(
            refresh["expires_at_ms"], family["expires_at_ms"],
            family["absolute_expires_at_ms"], client["expires_unix"] * 1000,
        )
        if expires // 1000 <= now // 1000:
            continue
        imports[b64(key)] = {
            "subject": subject, "client": b64(hashlib.sha256(client_id.encode()).digest()),
            "scope": "mcp", "resource": resource, "expires": expires // 1000,
        }
    return imports


def install(registry, state_dir, issuer):
    info = state_dir.lstat()
    if not stat.S_ISDIR(info.st_mode) or info.st_uid != os.geteuid() or stat.S_IMODE(info.st_mode) != 0o700:
        raise ValueError("Expected a private, service-owned Meter directory")
    path = state_dir / "oauth-refresh.json"
    marker = state_dir / "oauth-legacy-import.done"
    with private(state_dir / "accounts.lock", os.O_RDWR) as lease:
        fcntl.flock(lease, fcntl.LOCK_EX | fcntl.LOCK_NB)
        if marker.exists():
            raise ValueError("Legacy OAuth grants were already imported")
        imports = legacy_grants(registry, issuer)
        try:
            with private(path) as file:
                current = json.load(file)
        except FileNotFoundError:
            current = {}
        merged = {**imports, **current}
        count = len(merged) - len(current)
        if not count:
            return 0
        data = json.dumps(merged, separators=(",", ":")).encode()
        if len(merged) > MAX_GRANTS or len(data) > MAX_FILE:
            raise ValueError("Imported grant state exceeds Meter's limits")
        fd, stage = tempfile.mkstemp(prefix=".oauth-import-", dir=state_dir)
        try:
            with os.fdopen(fd, "wb") as file:
                file.write(data)
                file.flush()
                os.fsync(file.fileno())
            with marker.open("x") as file:
                os.fchmod(file.fileno(), 0o600)
                print(count, file=file)
                file.flush()
                os.fsync(file.fileno())
            directory = os.open(state_dir, os.O_RDONLY | os.O_DIRECTORY)
            try:
                os.fsync(directory)
                os.replace(stage, path)
                os.fsync(directory)
            finally:
                os.close(directory)
        finally:
            Path(stage).unlink(missing_ok=True)
        return count


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--registry", type=Path, required=True)
    parser.add_argument("--state-dir", type=Path, required=True)
    parser.add_argument("--issuer", required=True)
    args = parser.parse_args()
    try:
        count = install(args.registry, args.state_dir, args.issuer)
    except (OSError, ValueError, KeyError, TypeError) as error:
        parser.exit(1, f"Could not import legacy OAuth state ({type(error).__name__}).\n")
    print(f"Imported {count} active legacy MCP refresh grants")

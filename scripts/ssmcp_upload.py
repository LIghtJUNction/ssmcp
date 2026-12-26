#!/usr/bin/env python3
"""Upload a cloud-agent file through an authorized SSMCP account root.

Local files use a binary HTTPS transfer ticket. A host-provided expanded file
reference uses the existing receive_file tool. Neither path puts file bytes in
MCP JSON, and a failure never starts a second transfer using another route.
"""
import argparse
from collections.abc import Mapping
from contextlib import closing
import hashlib
import http.client
import json
import os
from pathlib import Path
import re
import ssl
import stat
import sys
import time
from urllib.parse import urlsplit

MAX_SIZE = 8 * 1024**3
MAX_REPLY = 128 * 1024
PROTOCOL = "2026-07-28"
HASH = re.compile(r"[0-9a-fA-F]{64}\Z")
TICKET = re.compile(r"/mcp/_transfer/[0-9a-f]{64}\Z")
JOB = re.compile(r"[0-9a-f]{32}\Z")
RECOVERABLE_HTTP = {408, 409, 425, 429, 500, 502, 503, 504}
RECOVERABLE_IO = (OSError, http.client.HTTPException)


class UploadError(RuntimeError):
    """A deliberately redacted diagnostic (no token, URL, or raw response)."""


def clean_url(value):
    if (not isinstance(value, str) or "#" in value
            or any(ord(c) <= 32 or ord(c) == 127 for c in value)):
        raise UploadError("invalid HTTPS URL")
    try:
        url = urlsplit(value)
        valid = (url.scheme == "https" and url.hostname and not url.username
                 and not url.password and not url.fragment and "@" not in url.netloc
                 and "\\" not in url.netloc and (url.port is None or 0 < url.port <= 65535))
        if not valid:
            raise UploadError("invalid HTTPS URL")
        return url
    except ValueError:
        raise UploadError("invalid HTTPS URL") from None


def origin(url):
    return url.scheme, url.hostname, url.port or 443


def destination_path(path):
    if not isinstance(path, str):
        raise UploadError("destination must be a mounted file path")
    parts = path.split("/")
    if (len(parts) < 6 or parts[:2] != ["", "_users"] or parts[2].startswith("_")
            or len(path.encode()) > 4096
            or any(part in ("", ".", "..") or "\x00" in part or "\\" in part
                   for part in parts[2:])):
        raise UploadError("destination must be /_users/<owner>/DEVICE/MOUNT/FILE")
    return path


def expected_values(size, sha):
    if size is not None and (type(size) is not int or not 0 <= size <= MAX_SIZE):
        raise UploadError("invalid expected size")
    if sha is not None and (not isinstance(sha, str) or not HASH.fullmatch(sha)):
        raise UploadError("invalid expected SHA-256")
    return size, sha.lower() if sha is not None else None


def parse_json(body):
    try:
        result = json.loads(body)
    except (ValueError, UnicodeError):
        raise UploadError("invalid JSON response") from None
    if not isinstance(result, dict):
        raise UploadError("invalid JSON response")
    return result


def integer(value, message):
    if type(value) is not int or value < 0:
        raise UploadError(message)
    return value


def signature(file):
    info = os.fstat(file.fileno())
    if not stat.S_ISREG(info.st_mode) or not 0 <= info.st_size <= MAX_SIZE:
        raise UploadError("source must be a regular file of at most 8 GiB")
    return (info.st_dev, info.st_ino, info.st_size, info.st_mtime_ns, info.st_ctime_ns)


class Progress:
    """Optional, redacted stderr telemetry; never an authorization or receipt."""

    def __init__(self, enabled):
        self.enabled = enabled
        self.last_time = None
        self.last_stage = None

    def emit(self, stage, total, offset, *, attempt=None, periodic=False):
        if not self.enabled:
            return
        now = time.monotonic()
        if (periodic and self.last_stage == stage and self.last_time is not None
                and now - self.last_time < 0.5):
            return
        event = {"stage": stage, "total_bytes": total, "offset": offset}
        if attempt is not None:
            event["attempt"] = attempt
        try:
            print(json.dumps(event, separators=(",", ":")), file=sys.stderr, flush=True)
        except (OSError, ValueError):
            # A closed/failed progress sink must not interrupt a prepared
            # transfer or turn a verified receipt into an uncertain outcome.
            self.enabled = False
            return
        self.last_stage, self.last_time = stage, now


class BoundedReader:
    def __init__(self, file, remaining, observe=None):
        self.file = file
        self.remaining = remaining
        self.observe = observe

    def read(self, count=64 * 1024):
        count = min(count if count >= 0 else 64 * 1024, 64 * 1024, self.remaining)
        if not count:
            return b""
        chunk = self.file.read(count)
        if not chunk:
            raise UploadError("source changed during upload")
        self.remaining -= len(chunk)
        if self.observe is not None:
            self.observe(self.remaining)
        return chunk


class Uploader:
    """Reuse one explicit account endpoint and its issuing consumer credential."""

    def __init__(self, endpoint, token, *, context=None, timeout=30, progress=False):
        self.endpoint = clean_url(endpoint)
        if self.endpoint.path != "/mcp" or self.endpoint.query or "?" in endpoint:
            raise UploadError("use an authenticated account root HTTPS /mcp endpoint")
        if not isinstance(token, str) or not token or any(not 33 <= ord(c) <= 126 for c in token):
            raise UploadError("missing or invalid MCP consumer token")
        self.token = token
        self.context = context or ssl.create_default_context()
        self._require_verified_context()
        self.timeout = timeout
        self.sequence = 0
        if type(progress) is not bool:
            raise UploadError("progress must be boolean")
        self.progress = Progress(progress)

    def _require_verified_context(self):
        if self.context.verify_mode != ssl.CERT_REQUIRED or not self.context.check_hostname:
            raise UploadError("HTTPS certificate and hostname verification are required")

    def _request(self, method, url, body=None, headers=None):
        self._require_verified_context()
        if origin(url) != origin(self.endpoint):
            raise UploadError("transfer URL must have the same HTTPS origin as MCP")
        # http.client does not follow redirects, does not use HTTP_PROXY, and
        # validates the selected origin's certificate before sending headers.
        with closing(http.client.HTTPSConnection(
            url.hostname, url.port or 443, timeout=self.timeout,
            context=self.context,
        )) as connection:
            target = url.path + ("?" + url.query if url.query else "")
            connection.request(method, target, body=body, headers=headers or {})
            with connection.getresponse() as response:
                if 300 <= response.status < 400:
                    raise UploadError("redirect refused")
                data = response.read(MAX_REPLY + 1)
                if len(data) > MAX_REPLY:
                    raise UploadError("oversized control response")
                return response.status, response.headers, data

    def _rpc(self, name, arguments):
        self.sequence += 1
        payload = json.dumps({
            "jsonrpc": "2.0", "id": self.sequence, "method": "tools/call",
            "params": {"name": name, "arguments": arguments,
                       "_meta": {"io.modelcontextprotocol/protocolVersion": PROTOCOL,
                                 "io.modelcontextprotocol/clientCapabilities": {}}},
        }).encode()
        if len(payload) > MAX_REPLY:
            raise UploadError("oversized MCP control request")
        try:
            status, _, body = self._request("POST", self.endpoint, payload, {
                "Authorization": "Bearer " + self.token,
                "Content-Type": "application/json", "Accept": "application/json",
                "Mcp-Method": "tools/call", "Mcp-Name": name,
                "MCP-Protocol-Version": PROTOCOL,
            })
        except RECOVERABLE_IO:
            # A lost RPC response may already have prepared an upload/job.
            raise UploadError("MCP response unavailable; request not replayed") from None
        if status != 200:
            raise UploadError(f"MCP rejected request (HTTP {status})")
        reply = parse_json(body)
        if (reply.get("jsonrpc") != "2.0" or type(reply.get("id")) is not int
                or reply["id"] != self.sequence or "error" in reply):
            raise UploadError("MCP rejected request")
        result = reply.get("result")
        if (not isinstance(result, dict) or result.get("isError")
                or not isinstance(result.get("structuredContent"), dict)):
            raise UploadError("MCP did not authorize or complete the requested operation")
        return result["structuredContent"]

    def _ticket(self, path, size, sha, overwrite):
        result = self._rpc("shell", {"command": "upload " + json.dumps({
            "path": path, "size": size, "sha256": sha, "overwrite": overwrite,
        })})
        url = clean_url(result.get("url"))
        if (origin(url) != origin(self.endpoint) or "?" in result["url"]
                or not TICKET.fullmatch(url.path)
                or result.get("method") != "PUT" or result.get("status") != "ready"
                or result.get("path") != path or integer(result.get("size"), "invalid ticket size") != size
                or result.get("sha256") != sha or integer(result.get("offset"), "invalid ticket offset") != 0
                or type(result.get("expires_in")) is not int
                or not 0 < result["expires_in"] <= 900):
            raise UploadError("invalid or cross-origin upload ticket")
        requires = result.get("requires_authorization", False)
        if type(requires) is not bool or (self.token.startswith("wag-oauth1.") and not requires):
            raise UploadError("invalid workload authorization requirement")
        headers = {"Authorization": "Bearer " + self.token} if requires else {}
        return url, headers, time.monotonic() + result["expires_in"]

    def _head(self, url, headers, size):
        status, response, _ = self._request("HEAD", url, headers=headers)
        if status in RECOVERABLE_HTTP:
            return None
        if status != 200:
            raise UploadError(f"upload status rejected (HTTP {status})")
        try:
            offset, total = int(response["Upload-Offset"]), int(response["Upload-Length"])
        except (TypeError, ValueError):
            raise UploadError("invalid upload status headers") from None
        done = response["Upload-Complete"]
        if total != size or not 0 <= offset <= size or done not in ("true", "false"):
            raise UploadError("invalid upload status headers")
        if done == "true" and offset != size:
            raise UploadError("inconsistent completion")
        return offset, done == "true"

    def _local(self, source, path, overwrite, expected_size, expected_sha):
        # Reject a symlink/other special file and a final-component
        # replacement between inspection and open; hash and send one handle.
        # Nonblocking open also avoids waiting if a race replaces it with FIFO.
        flags = (os.O_RDONLY | getattr(os, "O_BINARY", 0)
                 | getattr(os, "O_NONBLOCK", 0) | getattr(os, "O_NOFOLLOW", 0))
        try:
            before = os.lstat(source)
            if not stat.S_ISREG(before.st_mode):
                raise UploadError("source must be a regular file, not a symlink")
            fd = os.open(source, flags)
        except OSError:
            raise UploadError("could not open local file") from None
        try:
            after = os.fstat(fd)
            if (not stat.S_ISREG(after.st_mode)
                    or (after.st_dev, after.st_ino) != (before.st_dev, before.st_ino)):
                raise UploadError("source was replaced before opening")
            file = os.fdopen(fd, "rb")
        except BaseException:
            os.close(fd)
            raise
        with file:
            initial = signature(file)
            size = initial[2]
            digest = hashlib.sha256()
            remaining = size
            self.progress.emit("hashing", size, 0)
            while remaining:
                chunk = file.read(min(256 * 1024, remaining))
                if not chunk:
                    raise UploadError("source changed while hashing")
                digest.update(chunk)
                remaining -= len(chunk)
                self.progress.emit("hashing", size, size - remaining, periodic=True)
            sha = digest.hexdigest()
            if file.read(1) or signature(file) != initial:
                raise UploadError("source changed while hashing")
            if ((expected_size is not None and size != expected_size)
                    or (expected_sha is not None and sha != expected_sha)):
                raise UploadError("local source does not match expected size or digest")
            url, auth, deadline = self._ticket(path, size, sha, overwrite)
            self.progress.emit("prepared", size, 0)
            offset = confirmed = 0
            need_head = False
            for attempt in range(7):
                if time.monotonic() >= deadline:
                    break
                if signature(file) != initial:
                    raise UploadError("source changed; upload not retried")
                try:
                    if need_head:
                        head = self._head(url, auth, size)
                        if head is None:
                            time.sleep(min(1 << attempt, 8))
                            continue
                        offset, complete = head
                        if offset < confirmed:
                            raise UploadError("upload status regressed")
                        confirmed = offset
                        self.progress.emit("server_confirmed", size, confirmed, attempt=attempt + 1)
                        if complete:
                            # HEAD proves that the original prepared, size/hash
                            # bound ticket published its bytes, even if PUT's
                            # successful response was lost.
                            return self._complete(path, size, sha)
                    file.seek(offset)
                    self.progress.emit("reading_for_send", size, offset, attempt=attempt + 1)
                    reader = BoundedReader(file, size - offset, lambda remaining:
                        self.progress.emit("reading_for_send", size, size - remaining,
                                           attempt=attempt + 1, periodic=True))
                    status, _, body = self._request("PUT", url, reader, {
                        **auth, "Content-Type": "application/octet-stream",
                        "Content-Length": str(size - offset),
                        "Upload-Offset": str(offset),
                    })
                    if status == 200:
                        receipt = parse_json(body)
                        received = integer(receipt.get("offset"), "invalid upload receipt")
                        if (not offset <= received <= size
                                or integer(receipt.get("size"), "invalid upload receipt") != size
                                or receipt.get("sha256") != sha
                                or receipt.get("status") not in ("partial", "complete")):
                            raise UploadError("invalid upload receipt")
                        complete = receipt["status"] == "complete"
                        if complete and received != size:
                            raise UploadError("inconsistent completion")
                        confirmed = received
                        self.progress.emit("server_confirmed", size, confirmed, attempt=attempt + 1)
                        if complete:
                            return self._complete(path, size, sha)
                    elif status not in RECOVERABLE_HTTP:
                        raise UploadError(f"binary upload rejected (HTTP {status})")
                    # The next request is HEAD on the original ticket, never a
                    # replacement ticket and never blindly repeated PUT.
                except RECOVERABLE_IO:
                    pass
                need_head = True
                self.progress.emit("retrying_same_ticket", size, confirmed, attempt=attempt + 1)
                if attempt < 6:
                    time.sleep(min(1 << attempt, 8))
            if need_head and time.monotonic() < deadline:
                try:
                    head = self._head(url, auth, size)
                    if head == (size, True):
                        self.progress.emit("server_confirmed", size, size)
                        return self._complete(path, size, sha)
                except RECOVERABLE_IO:
                    pass
            raise UploadError("upload completion unconfirmed; original ticket not replaced")

    def _complete(self, path, size, sha):
        self.progress.emit("complete", size, size)
        return {"route": "https_put", "status": "complete", "destination": path,
                "size": size, "offset": size, "sha256": sha}

    def upload_file(self, source, destination, *, overwrite=False,
                    expected_size=None, expected_sha256=None):
        """Select by source type, not by probing/failing a second transfer.

        A path-like value is read by the client process. A Mapping is the
        expanded reference supplied by a trusted file platform (never a path,
        bare ID, or guessed URL). The latter returns an asynchronous job.
        """
        path = destination_path(destination)
        size, sha = expected_values(expected_size, expected_sha256)
        if type(overwrite) is not bool:
            raise UploadError("overwrite must be boolean")
        if isinstance(source, Mapping):
            if (set(source) - {"download_url", "file_id", "mime_type", "file_name"}
                    or not all(isinstance(source.get(key), str) for key in ("download_url", "file_id"))
                    or any(key in source and not isinstance(source[key], str)
                           for key in ("mime_type", "file_name"))):
                raise UploadError("platform file reference was not expanded by the host")
            source_url = clean_url(source["download_url"])
            if source_url.port not in (None, 443):
                raise UploadError("platform file URL must use HTTPS port 443")
            arguments = {"file": dict(source), "destination": path, "overwrite": overwrite}
            if size is not None:
                arguments["expected_size"] = size
            if sha is not None:
                arguments["expected_sha256"] = sha
            job = self._rpc("receive_file", arguments)
            identity = job.get("id")
            if not isinstance(identity, str) or not JOB.fullmatch(identity):
                raise UploadError("invalid receive_file job receipt")
            status = job.get("status")
            if status not in ("preparing", "downloading", "running", "paused",
                              "complete", "failed", "cancelled", "cancelling"):
                raise UploadError("invalid receive_file job state")
            return {"route": "receive_file", "job_id": identity, "status": status,
                    "destination": path}
        if not isinstance(source, (str, os.PathLike)):
            raise UploadError("source must be a local file or platform-expanded reference")
        return self._local(source, path, overwrite, size, sha)

    def transfer_status(self, job_id):
        if not isinstance(job_id, str) or not JOB.fullmatch(job_id):
            raise UploadError("invalid job id")
        result = self._rpc("shell", {"command": "transfer status " + job_id})
        if result.get("id") != job_id:
            raise UploadError("unmatched transfer job receipt")
        return {key: result[key] for key in ("id", "status", "size", "offset", "sha256", "source_verified")
                if key in result}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path, help="local sandbox file path")
    parser.add_argument("destination", help="/_users/<owner>/DEVICE/MOUNT/FILE")
    parser.add_argument("--remote", required=True, help="HTTPS account root MCP endpoint")
    parser.add_argument("--token-env", default="SSMCP_MCP_TOKEN",
                        help="name of environment variable containing consumer token")
    parser.add_argument("--overwrite", action="store_true")
    parser.add_argument("--progress", action="store_true",
                        help="emit redacted progress events to stderr; stdout remains the verified receipt")
    parser.add_argument("--expected-size", type=int)
    parser.add_argument("--expected-sha256")
    args = parser.parse_args()
    try:
        client = Uploader(args.remote, os.environ.get(args.token_env, ""), progress=args.progress)
        result = client.upload_file(args.source, args.destination, overwrite=args.overwrite,
                                    expected_size=args.expected_size,
                                    expected_sha256=args.expected_sha256)
    except UploadError as error:
        print(f"upload-file: {error}", file=sys.stderr)
        return 1
    except (OSError, ValueError, http.client.HTTPException):
        print("upload-file: local file or transport error", file=sys.stderr)
        return 1
    print(json.dumps(result, ensure_ascii=False))
    return 0


if __name__ == "__main__":
    sys.exit(main())

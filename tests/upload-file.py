#!/usr/bin/env python3
"""Focused cloud helper contract tests (no production access)."""
from contextlib import redirect_stderr
import hashlib
import io
import json
import os
from pathlib import Path
import runpy
import ssl
import tempfile
import unittest
from unittest.mock import patch

SDK = runpy.run_path(str(Path(__file__).resolve().parents[1] / "scripts/ssmcp_upload.py"))
Uploader, UploadError = SDK["Uploader"], SDK["UploadError"]
ENDPOINT = "https://receiver.example/mcp"
DEST = "/_users/me/test/files/archive.bin"
PAYLOAD = b"test fixture bytes"
SHA = hashlib.sha256(PAYLOAD).hexdigest()
TICKET = "https://receiver.example/mcp/_transfer/" + "a" * 64
JOB = "b" * 32


class TestUploader(Uploader):
    def __init__(self, token="safe-fixture", *, progress=False, **changes):
        super().__init__(ENDPOINT, token, progress=progress)
        self.changes = changes
        self.calls = []

    def _rpc(self, name, args):
        self.calls.append((name, args))
        if name == "receive_file":
            return {"id": JOB, "status": "downloading"}
        if args["command"].startswith("transfer status "):
            return {"id": JOB, "status": "complete", "sha256": SHA,
                    "size": len(PAYLOAD), "offset": len(PAYLOAD), "source_verified": True}
        return {"url": TICKET, "path": DEST, "method": "PUT",
                "status": "ready", "size": len(PAYLOAD), "sha256": SHA,
                "offset": 0, "expires_in": 900, **self.changes}

    def _request(self, method, url, body=None, headers=None):
        self.calls.append((method, headers))
        assert method == "PUT" and body.read(1024) == PAYLOAD and body.read(1024) == b""
        return 200, {}, json.dumps({"status": "complete", "offset": len(PAYLOAD),
            "size": len(PAYLOAD), "sha256": SHA}).encode()


class Contract(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.source = Path(self.temp.name) / "file.bin"
        self.source.write_bytes(PAYLOAD)

    def test_unverified_tls_context_is_refused_before_transport(self):
        context = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
        context.check_hostname = False
        with self.assertRaisesRegex(UploadError, "verification"):
            Uploader(ENDPOINT, "safe-fixture", context=context)
        context.verify_mode = ssl.CERT_NONE
        with self.assertRaisesRegex(UploadError, "verification"):
            Uploader(ENDPOINT, "safe-fixture", context=context)
        context = ssl.create_default_context()
        client = Uploader(ENDPOINT, "safe-fixture", context=context)
        context.check_hostname = False
        with patch("http.client.HTTPSConnection") as connection:
            with self.assertRaisesRegex(UploadError, "verification"):
                client._request("POST", client.endpoint)
            connection.assert_not_called()

    def test_ticket_origin_method_metadata_and_redirect_policy(self):
        for changes in ({"url": TICKET.replace("receiver.example", "evil.example")},
                        {"url": TICKET.replace("https:", "http:")},
                        {"url": TICKET.replace("receiver.example", "a@receiver.example")},
                        {"url": TICKET + "?token=secret"},
                        {"url": TICKET + "#secret"}, {"method": "GET"},
                        {"sha256": "0" * 64}, {"offset": 1},
                        {"size": len(PAYLOAD) - 1}, {"expires_in": 901}):
            with self.subTest(changes=changes):
                client = TestUploader(**changes)
                with self.assertRaises(UploadError):
                    client.upload_file(self.source, DEST)
                self.assertEqual(len(client.calls), 1)
        with patch("http.client.HTTPSConnection") as connection:
            response = connection.return_value.getresponse.return_value.__enter__.return_value
            response.status = 302
            client = Uploader(ENDPOINT, "safe-fixture")
            with self.assertRaisesRegex(UploadError, "redirect refused"):
                client._request("POST", client.endpoint)
            connection.assert_called_once()

    def test_workload_token_only_on_verified_ticket(self):
        client = TestUploader("wag-oauth1.fixture", requires_authorization=True)
        result = client.upload_file(self.source, DEST)
        self.assertEqual(result["status"], "complete")
        self.assertEqual(client.calls[1][1]["Authorization"], "Bearer wag-oauth1.fixture")
        self.assertNotIn("wag-oauth1", json.dumps(result))
        with self.assertRaises(UploadError):
            TestUploader("wag-oauth1.fixture").upload_file(self.source, DEST)
        malicious = TestUploader("wag-oauth1.fixture", requires_authorization=True,
                                  url=TICKET.replace("receiver.example", "evil.example"))
        with self.assertRaises(UploadError):
            malicious.upload_file(self.source, DEST)
        self.assertEqual(len(malicious.calls), 1)  # no PUT/HEAD or credential disclosure
        ordinary = TestUploader()
        ordinary.upload_file(self.source, DEST)
        self.assertNotIn("Authorization", ordinary.calls[1][1])

    def test_platform_route_does_not_fall_back_to_local_rpc(self):
        client = TestUploader()
        reference = {"download_url": "https://files.example/source?opaque=secret",
                     "file_id": "test-platform-id"}
        result = client.upload_file(reference, DEST, expected_sha256=SHA,
                                    expected_size=len(PAYLOAD))
        self.assertEqual(result, {"route": "receive_file", "job_id": JOB,
                                 "status": "downloading", "destination": DEST})
        self.assertEqual(client.calls[0][0], "receive_file")
        self.assertEqual(client.calls[0][1]["file"], reference)
        self.assertEqual(client.transfer_status(JOB)["status"], "complete")
        self.assertNotIn("secret", json.dumps(result))
        client.calls.clear()
        for bad in ({"file_id": "bare-id"}, {"download_url": "file:///local", "file_id": "a"},
                    {"download_url": "https://files.example:8443/source", "file_id": "a"}):
            with self.assertRaises(UploadError):
                client.upload_file(bad, DEST)
        self.assertFalse(client.calls)

    def test_symlink_source_rejected_before_ticket(self):
        link = self.source.with_name("symlink.bin")
        try:
            link.symlink_to(self.source)
        except (OSError, NotImplementedError):
            self.skipTest("environment cannot create symlinks")
        client = TestUploader()
        with self.assertRaisesRegex(UploadError, "symlink"):
            client.upload_file(link, DEST)
        self.assertFalse(client.calls)

    def test_lstat_open_file_replacement_rejected_before_ticket(self):
        source = self.source
        original_open = os.open
        def swapped(path, flags):
            source.rename(source.with_name("preserved.bin"))
            source.write_bytes(b"unintended replacement")
            return original_open(path, flags)
        client = TestUploader()
        with patch("os.open", side_effect=swapped):
            with self.assertRaisesRegex(UploadError, "replaced"):
                client.upload_file(source, DEST)
        self.assertFalse(client.calls)

    def test_bad_local_input_never_requests_ticket(self):
        client = TestUploader()
        for path in ("invalid", "/_users/me/test/files/../escape", "/_users/test/files/archive.bin"):
            with self.assertRaises(UploadError):
                client.upload_file(self.source, path)
        with self.assertRaises(UploadError):
            client.upload_file(self.source, DEST, expected_sha256="0" * 64)
        with self.assertRaises(UploadError):
            client.upload_file(self.source.with_name("missing"), DEST)
        self.assertFalse(client.calls)

    def test_source_changed_after_ticket_preserves_no_overwrite(self):
        source = self.source
        class Changed(TestUploader):
            def _rpc(self, name, args):
                ticket = super()._rpc(name, args)
                source.write_bytes(b"changed fixture")
                return ticket
        client = Changed()
        with self.assertRaisesRegex(UploadError, "source changed"):
            client.upload_file(self.source, DEST)
        self.assertEqual(len(client.calls), 1)
        command = json.loads(client.calls[0][1]["command"].removeprefix("upload "))
        self.assertFalse(command["overwrite"])

    def test_lost_successful_put_uses_bound_head_receipt(self):
        class LostResponse(TestUploader):
            def _request(self, method, url, body=None, headers=None):
                self.calls.append((method, headers))
                if method == "PUT":
                    raise http.client.RemoteDisconnected("response lost")
                return 200, {"Upload-Offset": str(len(PAYLOAD)),
                             "Upload-Length": str(len(PAYLOAD)),
                             "Upload-Complete": "true"}, b""
        import http.client
        client = LostResponse()
        with patch("time.sleep"):
            result = client.upload_file(self.source, DEST)
        self.assertEqual(result["sha256"], SHA)
        self.assertEqual(result["status"], "complete")
        self.assertEqual([name for name, _ in client.calls], ["shell", "PUT", "HEAD"])

    def test_progress_is_redacted_bounded_and_confirmed_only(self):
        progress = io.StringIO()
        client = TestUploader("fixture-private-token", progress=True)
        with redirect_stderr(progress), patch("time.monotonic", return_value=1.0):
            result = client.upload_file(self.source, DEST)
        events = [json.loads(line) for line in progress.getvalue().splitlines()]
        self.assertEqual([e["stage"] for e in events], [
            "hashing", "prepared", "reading_for_send", "server_confirmed", "complete"])
        self.assertEqual(events[-1]["offset"], len(PAYLOAD))
        self.assertEqual(result["sha256"], SHA)
        for secret in (DEST, TICKET, "fixture-private-token", self.source.name, SHA):
            self.assertNotIn(secret, progress.getvalue())
        self.assertEqual([name for name, _ in client.calls], ["shell", "PUT"])
        closed = io.StringIO()
        closed.close()
        with redirect_stderr(closed):
            self.assertEqual(TestUploader(progress=True).upload_file(self.source, DEST)["status"], "complete")
        quiet = io.StringIO()
        with redirect_stderr(quiet):
            self.assertEqual(TestUploader().upload_file(self.source, DEST)["status"], "complete")
        self.assertEqual(quiet.getvalue(), "")

    def test_periodic_progress_coalesces_without_hiding_phase_change(self):
        output = io.StringIO()
        progress = SDK["Progress"](True)
        times = iter([0.0, 0.1, 0.49, 0.5, 0.51, 0.52])
        with redirect_stderr(output), patch("time.monotonic", side_effect=lambda: next(times)):
            progress.emit("hashing", 100, 0)
            progress.emit("hashing", 100, 1, periodic=True)
            progress.emit("hashing", 100, 2, periodic=True)
            progress.emit("hashing", 100, 80, periodic=True)
            progress.emit("prepared", 100, 0)
            progress.emit("reading_for_send", 100, 0)
        self.assertEqual([(e["stage"], e["offset"]) for e in map(json.loads, output.getvalue().splitlines())],
                         [("hashing", 0), ("hashing", 80), ("prepared", 0), ("reading_for_send", 0)])

    def test_invalid_complete_receipt_has_no_confirmed_progress(self):
        class BadReceipt(TestUploader):
            def _request(self, method, url, body=None, headers=None):
                self.calls.append((method, headers))
                assert method == "PUT" and body.read(1024) == PAYLOAD
                return 200, {}, json.dumps({"status": "complete", "offset": 1,
                                            "size": len(PAYLOAD), "sha256": SHA}).encode()
        output = io.StringIO()
        with redirect_stderr(output), self.assertRaisesRegex(UploadError, "inconsistent completion"):
            BadReceipt(progress=True).upload_file(self.source, DEST)
        events = [json.loads(line) for line in output.getvalue().splitlines()]
        self.assertFalse(any(e["stage"] in ("server_confirmed", "complete") for e in events))

    def test_invalid_head_completion_has_no_confirmed_progress(self):
        class InvalidStatus(TestUploader):
            def _request(self, method, url, body=None, headers=None):
                self.calls.append((method, headers))
                if method == "PUT":
                    assert body.read(1024) == PAYLOAD
                    raise OSError("fixture response lost")
                assert method == "HEAD"
                return 200, {"Upload-Offset": "1", "Upload-Length": str(len(PAYLOAD)),
                             "Upload-Complete": "true"}, b""
        output = io.StringIO()
        client = InvalidStatus(progress=True)
        with redirect_stderr(output), patch("time.sleep"), self.assertRaisesRegex(UploadError, "inconsistent completion"):
            client.upload_file(self.source, DEST)
        events = [json.loads(line) for line in output.getvalue().splitlines()]
        self.assertFalse(any(e["stage"] in ("server_confirmed", "complete") for e in events))
        self.assertEqual([name for name, _ in client.calls], ["shell", "PUT", "HEAD"])

    def test_progress_never_claims_completion_when_unconfirmed(self):
        class Lost(TestUploader):
            def _request(self, method, url, body=None, headers=None):
                self.calls.append((method, headers))
                if method == "PUT":
                    assert body.read(1024) == PAYLOAD  # local read is not an acknowledgement
                raise OSError("fixture response lost")
        client = Lost(progress=True)
        output = io.StringIO()
        with redirect_stderr(output), patch("time.sleep"), self.assertRaises(UploadError):
            client.upload_file(self.source, DEST)
        events = [json.loads(line) for line in output.getvalue().splitlines()]
        self.assertIn("retrying_same_ticket", [e["stage"] for e in events])
        self.assertFalse(any(e["stage"] in ("server_confirmed", "complete") for e in events))
        self.assertEqual(sum(name == "shell" for name, _ in client.calls), 1)

    def test_no_second_ticket_when_transport_is_lost(self):
        class Lost(TestUploader):
            def _request(self, method, url, body=None, headers=None):
                self.calls.append((method, headers))
                raise OSError("fixture failed")
        client = Lost()
        with patch("time.sleep"), self.assertRaisesRegex(UploadError, "completion unconfirmed"):
            client.upload_file(self.source, DEST)
        self.assertEqual([name for name, _ in client.calls][:3], ["shell", "PUT", "HEAD"])
        self.assertEqual(sum(name == "shell" for name, _ in client.calls), 1)
        self.assertEqual(sum(name == "PUT" for name, _ in client.calls), 1)


if __name__ == "__main__":
    unittest.main()

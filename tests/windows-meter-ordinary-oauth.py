#!/usr/bin/env python3
"""Exercise ordinary OAuth with real SSMCP and Meter, only on an isolated loopback.

The native client performs discovery, signed TLS pinning, authorization and token
polling. A Linux sidecar only supplies a disposable consent session and reports
nonsecret results via stdin/stdout. This never enables a terminal or starts a
relay, user shell, vendor account, billing flow, or downloaded executable.
"""
import argparse
import base64
import contextlib
import hashlib
import json
import os
from pathlib import Path
import queue
import re
import shutil
import subprocess
import sys
import tempfile
import threading
from urllib.parse import urlsplit


def require(predicate, reason):
    if not predicate:
        raise RuntimeError(reason)


def send(value):
    print(json.dumps(value), flush=True)


def meter_helpers(source):
    sys.dont_write_bytecode = True
    sys.path.insert(0, str(source / "tests"))
    from device_login import api_checks
    from mount_browser import Provider, run
    return api_checks, Provider, run


def generated_provider(root, provider, run):
    fixture = root / "fixture"
    fixture.mkdir(mode=0o700)
    key = fixture / "test-rsa-private.pem"  # Helper fixture interface.
    run("openssl", "genpkey", "-algorithm", "RSA", "-pkeyopt", "rsa_keygen_bits:2048", "-out", str(key))
    key.chmod(0o600)
    return provider(root, fixture)


def random_keys():
    names = ("MOUNT_TEST_SESSION", "MOUNT_TEST_RECEIVER", "MOUNT_TEST_INTERNAL", "MOUNT_TEST_GITHUB")
    return {name: os.urandom(32).hex() for name in names}


def browser_contract(meter_path, source):
    api_checks, provider, run = meter_helpers(source)
    with tempfile.TemporaryDirectory(prefix="ssmcp-browser-") as directory, contextlib.ExitStack() as stack:
        root = Path(directory)
        generated = generated_provider(root, provider, run)
        stack.callback(generated.close)
        checks = api_checks(meter_path, root, generated, random_keys())
        require(len(checks) >= 15, "expected the pinned public device and PKCE checks")
    print(f"PASS {sys.platform} real Meter OAuth: {len(checks)} device, consent and PKCE checks.")


def sidecar(meter_path, source):
    _, Provider, run = meter_helpers(source)
    from device_login import TLSProxy, begin_browser, decision, request
    from mount_browser import Meter, signed_cookie

    with tempfile.TemporaryDirectory(prefix="ssmcp-meter-auth-") as directory:
        root = Path(directory)
        # Keep private state on the Linux filesystem, not on a shared WSL mount.
        binary = root / "meter"
        shutil.copyfile(meter_path, binary)
        binary.chmod(0o700)
        with contextlib.ExitStack() as stack:
            provider = generated_provider(root, Provider, run)
            stack.callback(provider.close)
            proxy = TLSProxy(root, provider)
            stack.callback(proxy.close)
            keys = random_keys()
            site = Meter(binary, root / "meter-state", proxy.origin, keys)
            stack.callback(site.close)
            proxy.site = site
            pem = run("openssl", "x509", "-in", str(root / "leaf.pem"), "-pubkey", "-noout")
            der = run("openssl", "pkey", "-pubin", "-outform", "DER", data=pem)
            pin = "SHA256:" + base64.b64encode(hashlib.sha256(der).digest()).decode().rstrip("=")
            send({"schema": "ssmcp-meter-ordinary-ci-v1", "origin": proxy.origin,
                  "ca": provider.ca_cert.read_text(), "pin": pin})
            for raw in sys.stdin:
                command = json.loads(raw)
                if command == {"op": "exit"}:
                    send({"stopped": True})
                    return
                if command == {"op": "check"}:
                    send({"device_grants": len(proxy.grants), "publisher_started": proxy.publishing.is_set(),
                          "device_requests": proxy.paths.count("/oauth/device/code"),
                          "token_requests": proxy.paths.count("/oauth/token")})
                    continue
                require(command.get("op") == "approve" and len(proxy.grants) == 1,
                        "expected one ordinary device grant")
                grant = proxy.grants[0]
                require(command.get("code") == grant["user_code"],
                        "client did not report the same short code as Meter")
                session = signed_cookie(keys["MOUNT_TEST_SESSION"], "gh-web1", "github-123")
                cookies = begin_browser(site, "/oauth", grant, session)
                status, _, page = request(site, "/oauth/device", cookie=cookies)
                require(status == 200 and "native-ordinary-fixture" in page,
                        "ordinary device consent missing or tied to another client")
                flow = re.search(r'name=flow value="([^"]+)"', page)
                require(flow is not None, "ordinary device consent missing its state")
                require(decision(site, "/oauth", cookies, flow[1])[0] == 200,
                        "ordinary device consent failed")
                send({"approved": True})


def timeout_reader(src, output):
    try:
        for line in src:
            output.put(line)
    finally:
        output.put(None)


def receive(output, timeout=25):
    try:
        line = output.get(timeout=timeout)
    except queue.Empty:
        raise RuntimeError("fixture handshake exceeded its deadline") from None
    require(line is not None, "fixture stopped before returning its receipt")
    return line


def kill(process):
    if process.poll() is None:
        process.kill()
    process.wait(timeout=6)


def wsl_path(wsl, path):
    return subprocess.check_output(wsl + ["wslpath", "-a", str(path)],
                                   stderr=subprocess.DEVNULL, encoding="utf-8", timeout=12).strip()


def client(binary, meter, source, distro):
    phase = "prepare"
    try:
        with tempfile.TemporaryDirectory(prefix="ssmcp-native-meter-") as directory, contextlib.ExitStack() as stack:
            root = Path(directory)
            env = {k: v for k, v in os.environ.items()
                   if not any(x in k.upper() for x in ("PROXY", "SSMCP_", "GITHUB_TOKEN", "GH_TOKEN", "WSLENV"))}
            env.update(XDG_CONFIG_HOME=str(root / "config"), XDG_STATE_HOME=str(root / "state"),
                       SSMCP_DESKTOP_EVENTS="1", NO_PROXY="localhost,127.0.0.1")
            if distro:
                wsl = [str(Path(os.environ["SystemRoot"]) / "System32" / "wsl.exe"),
                       "--distribution", distro, "--exec"]
                assert os.name == "nt" and distro == "Ubuntu-24.04"
                command = wsl + ["python3", "-u"] + [wsl_path(wsl, x) for x in
                          (Path(__file__).resolve(), meter, source)]
            else:
                command = [sys.executable, "-u", str(Path(__file__).resolve()), str(meter), str(source)]
            # The positional files are the only inputs accepted by the sidecar.
            phase = "launch sidecar"
            side = subprocess.Popen(command + ["--sidecar"], text=True, encoding="utf-8",
                                    stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                    stderr=subprocess.DEVNULL, cwd=root, env=env)
            stack.callback(kill, side)
            channel = queue.Queue()
            threading.Thread(target=timeout_reader, args=(side.stdout, channel), daemon=True).start()
            receipt = json.loads(receive(channel, 30))
            require(receipt.get("schema") == "ssmcp-meter-ordinary-ci-v1", "invalid fixture receipt")
            origin = urlsplit(receipt.get("origin", ""))
            require(origin.scheme == "https" and origin.netloc == f"localhost:{origin.port}"
                    and origin.port and not (origin.path or origin.query or origin.fragment),
                    "fixture did not bind it to loopback HTTPS")
            pin = receipt.get("pin", "")
            require(re.fullmatch(r"SHA256:[A-Za-z0-9+/]{43}", pin), "invalid local TLS pin")
            cert = root / "fixture-ca.pem"
            ca = receipt.get("ca", "")
            require(re.fullmatch(r"-----BEGIN CERTIFICATE-----\n[A-Za-z0-9+/=\n]{700,4500}"
                                 r"-----END CERTIFICATE-----\n", ca), "invalid local CA")
            cert.write_text(ca, encoding="ascii")
            config = root / "client.toml"
            config.write_text('[hosts."fixture-user@localhost"]\n'
                              f'server_port = {origin.port}\npublisher_name = "native-ordinary-fixture"\n'
                              f'ca_file = {json.dumps(cert.as_posix())}\n', encoding="utf-8")
            prefix = [str(binary), "-F", str(config)]
            target = "fixture-user@localhost"

            def call(*args):
                return subprocess.run(args, cwd=root, env=env, stdin=subprocess.DEVNULL,
                                      capture_output=True, encoding="utf-8", errors="replace", timeout=16)

            def ask(value):
                side.stdin.write(json.dumps(value) + "\n")
                side.stdin.flush()
                return json.loads(receive(channel))

            phase = "pin loopback TLS"
            require(call(str(binary), "trust", "add", origin.netloc, pin).returncode == 0,
                    "ordinary fixture TLS pin not accepted")

            phase = "authorize native publisher"
            live = subprocess.Popen(prefix + ["login", target, "--device-code"], cwd=root, env=env,
                                    stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                                    text=True, encoding="utf-8", errors="replace")
            stack.callback(kill, live)
            events = queue.Queue()
            threading.Thread(target=timeout_reader, args=(live.stdout, events), daemon=True).start()
            # Never copy device codes, full response bodies, bearer tokens or callback URLs to CI logs.
            code = None
            for _ in range(10):
                line = receive(events)
                if line.startswith("ssmcp-event-v1 "):
                    event = json.loads(line.removeprefix("ssmcp-event-v1 "))
                    if event.get("type") == "device_code":
                        code = event.get("code", "")
                        link = urlsplit(event.get("url", ""))
                        require(link.scheme == "https" and link.netloc == origin.netloc
                                and link.path == "/oauth/device", "invalid native consent endpoint")
                        break
            require(code and re.fullmatch(r"[A-HJ-NP-Z2-9]{4}-[A-HJ-NP-Z2-9]{4}", code),
                    "missing ordinary publisher device consent event")
            require(ask({"op": "approve", "code": code}) == {"approved": True},
                    "Meter did not record synthetic consent")
            require(live.wait(timeout=22) == 0, "native client did not finish device authorization")
            auth = root / "state" / "ssmcp" / "oauth"
            saved = list(auth.glob("*.json"))
            require(len(saved) == 1, "publisher authorization was not isolated in a single entry")
            payload = json.loads(saved[0].read_text(encoding="utf-8"))
            require(all(payload.get(k) for k in ("access_token", "refresh_token", "client_id", "expires")),
                    "native CLI saved no valid ordinary credential")
            previous = saved[0].read_bytes()

            before = ask({"op": "check"})
            require(before["device_requests"] == 1 and before["token_requests"] >= 1,
                    "Meter did not observe a native device exchange")
            phase = "fail closed on nonpublisher device grant"
            forbidden = call(*prefix, "route", "login", target, "--device-code")
            require(forbidden.returncode != 0 and "OAuth endpoint returned HTTP 400" in forbidden.stderr,
                    "ordinary publisher credential did not stay separate from relay consumption")
            require(list(auth.glob("*.json")) == saved and saved[0].read_bytes() == previous,
                    "denied consumer operation wrote or changed OAuth state")
            require(ask({"op": "check"}) == {"device_grants": 1, "publisher_started": False,
                                             "device_requests": 2, "token_requests": before["token_requests"]},
                    "unexpected consumer approval or publisher startup")
            require(ask({"op": "exit"}) == {"stopped": True} and side.wait(timeout=10) == 0,
                    "test-only sidecar failed to stop cleanly")
    except (AssertionError, OSError, ValueError, RuntimeError, subprocess.SubprocessError) as exc:
        print(f"FAIL {phase}: {type(exc).__name__}; fixture output deliberately withheld", file=sys.stderr)
        return 1
    print(f"PASS {sys.platform} native CLI ordinary device-code login; "
          "consumer device grant denied; isolated cache unchanged.")
    return 0


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("meter", type=Path)
    parser.add_argument("source", type=Path)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--sidecar", action="store_true")
    mode.add_argument("--browser-contract", action="store_true")
    parser.add_argument("--client", type=Path)
    parser.add_argument("--wsl", choices=["Ubuntu-24.04"])
    args = parser.parse_args()
    if args.sidecar:
        require(args.client is None and args.wsl is None, "unexpected sidecar options")
        sidecar(args.meter.resolve(), args.source.resolve())
    elif args.browser_contract:
        require(args.client is None and args.wsl is None, "unexpected browser-contract options")
        try:
            browser_contract(args.meter.resolve(), args.source.resolve())
        except (AssertionError, OSError, ValueError, RuntimeError, subprocess.SubprocessError) as exc:
            print(f"FAIL browser contract: {type(exc).__name__}; fixture output deliberately withheld", file=sys.stderr)
            raise SystemExit(1) from None
    else:
        require(args.client is not None, "provide a real native CLI executable")
        raise SystemExit(client(args.client.resolve(), args.meter.resolve(), args.source.resolve(), args.wsl))

#!/usr/bin/env python3
"""Run the native CLI only against an explicitly provisioned loopback fixture."""
import argparse
from contextlib import contextmanager, redirect_stdout
from http import HTTPStatus
import json
from io import StringIO
import os
from pathlib import Path
from queue import Empty, Queue
import re
import stat
import subprocess
import sys
from tempfile import TemporaryDirectory
from threading import Thread
from time import monotonic
import unittest
from unittest.mock import patch
from urllib.error import HTTPError
from urllib.parse import parse_qs, urlsplit
from urllib.request import build_opener, HTTPRedirectHandler, ProxyHandler, Request

SCHEMA = 'ssmcp-meter-native-fixture-v1'
EVENT = b'ssmcp-event-v1 '
MAX_EVENT = 16_384
MAX_RESPONSE = 8_192
PROBE_CMD = ('cmd', 'echo SSMCP-METER-LAB-CMD', 'SSMCP-METER-LAB-CMD')
PROBE_PS = ('powershell', "Write-Output 'SSMCP-METER-LAB-PS'", 'SSMCP-METER-LAB-PS')
REPEATED_PROBES = {
    'cmd': ('echo SSMCP-CMD-OUT & echo SSMCP-CMD-ERR 1>&2 & exit /b 7',
            'echo SSMCP-CMD-RECOVERED', 'SSMCP-CMD-OUT', 'SSMCP-CMD-ERR',
            'SSMCP-CMD-RECOVERED'),
    'powershell': ("Write-Output 'SSMCP-PS-OUT'; [Console]::Error.WriteLine('SSMCP-PS-ERR'); exit 7",
                   "Write-Output 'SSMCP-PS-RECOVERED'", 'SSMCP-PS-OUT', 'SSMCP-PS-ERR',
                   'SSMCP-PS-RECOVERED'),
}

MAX_READY = 16_384
# Owner commands have an 8s TLS connect and 75s CLI exchange budget.
# The fixture must not kill the controller before it can return a definitive
# response or its own timeout. Other cases keep the shorter fail-closed bound.
OWNER_PROCESS_TIMEOUT = 100
OTHER_PROCESS_TIMEOUT = 35


class LabError(RuntimeError):
    pass


def require(ok, what):
    if not ok:
        raise LabError(what)


def url(value, scheme, hosts):
    require(isinstance(value, str) and bool(re.fullmatch(r'[\x21-\x7e]{8,8192}', value)), 'Invalid fixture URL')
    parts = urlsplit(value)
    require(parts.scheme == scheme and parts.hostname in hosts and parts.port is not None and
            0 < parts.port <= 65535 and not parts.username and not parts.password and not parts.fragment
            and parts.netloc == f'{parts.hostname}:{parts.port}', 'Unexpected fixture host or port')
    return parts


def regular(path, limit):
    data = path.lstat()
    require(stat.S_ISREG(data.st_mode) and not data.st_nlink > 1
            and not getattr(data, 'st_file_attributes', 0) & 0x400
            and 0 < data.st_size <= limit, 'Invalid fixture file')
    with path.open('rb') as f:
        content = f.read(limit + 1)
    require(len(content) <= limit, 'Oversized fixture file')
    return content


def receipt(path):
    require(path.is_absolute(), 'Expected an absolute fixture receipt path')
    p = json.loads(regular(path, MAX_READY))
    expected = {'schema','origin','issuer','control_origin','control_nonce','ca_file','spki',
                'publisher_client_id','consumer_client_id','callback','owner','device'}
    require(isinstance(p, dict) and set(p) == expected and p['schema'] == SCHEMA, 'Unrecognized fixture receipt')
    origin = url(p['origin'], 'https', {'localhost', '127.0.0.1'})
    issuer = url(p['issuer'], 'https', {'localhost', '127.0.0.1'})
    control = url(p['control_origin'], 'http', {'127.0.0.1'})
    callback = url(p['callback'], 'http', {'127.0.0.1'})
    require(not origin.path and not origin.query and not control.path and not control.query
            and issuer.netloc == origin.netloc and issuer.path in ('', '/', '/ssmcp') and not issuer.query
            and callback.path == '/callback' and not callback.query
            and len({origin.port, control.port, callback.port}) == 3, 'Invalid fixture namespace')
    require(bool(re.fullmatch(r'[A-Za-z0-9_-]{32,128}', p['control_nonce'])), 'Invalid fixture transport nonce')
    require(bool(re.fullmatch(r'[A-Za-z0-9_-]{1,80}\.pem', p['ca_file'])), 'Invalid fixture CA path')
    require(bool(re.fullmatch(r'SHA256:[A-Za-z0-9+/]{43}', p['spki'])), 'Invalid fixture SPKI')
    for field in ('owner','device'):
        require(bool(re.fullmatch(r'fixture-[a-z0-9-]{1,35}', p[field])), 'Expected a synthetic fixture identity')
    for field in ('publisher_client_id','consumer_client_id'):
        require(bool(re.fullmatch(r'[\x21-\x7e]{1,4096}', p[field])), 'Invalid pre-enrolled client ID')
    require(p['publisher_client_id'] != p['consumer_client_id'], 'Role IDs must differ')
    ca = regular(path.parent / p['ca_file'], 32_768)
    require(ca.count(b'-----BEGIN CERTIFICATE-----') == 1 and b'PRIVATE KEY' not in ca, 'Expected one public CA certificate')
    return p, origin, ca


def checked_auth_url(p, event, kind):
    require(event['type'] == kind, 'Unexpected authorization route')
    origin = url(p['origin'], 'https', {'localhost', '127.0.0.1'})
    u = url(event['url'], 'https', {'localhost', '127.0.0.1'})
    path = urlsplit(p['issuer']).path.rstrip('/') + '/oauth'
    require(u.netloc == origin.netloc, 'Authorization did not use the tested fixture')
    q = parse_qs(u.query, strict_parsing=True, max_num_fields=12)
    if kind == 'device_code':
        require(u.path == path + '/device' and set(q) == {'user_code'} and q['user_code'] == [event['code']]
                and bool(re.fullmatch(r'[A-Za-z0-9-]{1,64}', event['code'])), 'Device prompt did not match fixture code')
    else:
        require(u.path == path + '/authorize' and q.get('client_id') == [p['consumer_client_id']]
                and q.get('resource') == [p['origin'] + '/mcp'] and q.get('redirect_uri') == [p['callback']]
                and q.get('scope') == ['mcp'] and q.get('owner_terminal') == ['1']
                and q.get('response_type') == ['code'] and q.get('code_challenge_method') == ['S256'],
                'Browser consent did not bind the pre-enrolled fixture role')
        require(len(q.get('state', [])) == 1 and len(q.get('code_challenge', [])) == 1,
                'Missing native callback safeguards')
    return event['url']


class NoRedirect(HTTPRedirectHandler):
    def redirect_request(self, *_args, **_kwargs):
        return None


HTTP = build_opener(ProxyHandler({}), NoRedirect())


def request(req, label, json_expected):
    try:
        with HTTP.open(req, timeout=12) as incoming:
            require(incoming.status == HTTPStatus.OK, label + ' failed')
            body = incoming.read(MAX_RESPONSE + 1)
            require(len(body) <= MAX_RESPONSE, label + ' response too large')
            return json.loads(body) if json_expected else None
    except (OSError, ValueError, HTTPError) as exc:
        raise LabError(label + ' connection failed') from None


def approve(p, kind, event, actor, *, ordinary=False):
    require(actor in ('owner','other'), 'Invalid synthetic account selection')
    auth_url = checked_auth_url(p, event, kind)
    if ordinary:
        require(kind == 'device_code' and actor == 'owner', 'Unexpected ordinary fixture request')
        suffix = '/approve-ordinary-device'
    else:
        suffix = '/approve-device' if kind == 'device_code' else '/approve-browser'
    response = request(Request(p['control_origin'] + suffix,
        data=json.dumps({'url': auth_url, 'identity': actor}).encode(),
        headers={'Content-Type':'application/json', 'Authorization':'Bearer ' + p['control_nonce']},
        method='POST'), 'Synthetic consent', True)
    require(isinstance(response, dict) and response.get('approved') is True, 'Synthetic consent not completed')
    if kind == 'browser_authorization':
        u = url(response.get('callback_url'), 'http', {'127.0.0.1'})
        got = parse_qs(u.query, strict_parsing=True, max_num_fields=4)
        source = parse_qs(urlsplit(auth_url).query, strict_parsing=True, max_num_fields=12)
        require(u._replace(query='').geturl() == p['callback'] and set(got) == {'code','state'}
                and got['state'] == source['state'] and len(got['code']) == 1, 'Controller returned an invalid callback')
        request(Request(response['callback_url']), 'Loopback OAuth callback', False)


def clean_environment(work, label):
    e = {k:v for k,v in os.environ.items() if not k.upper().startswith(('SSMCP_', 'XDG_', 'GITHUB_', 'ACTIONS_'))}
    home = work / label
    home.mkdir()
    for folder in ('state','config','local','roam'):
        (home / folder).mkdir()
    e.update(HOME=str(home), USERPROFILE=str(home), XDG_STATE_HOME=str(home/'state'),
             XDG_CONFIG_HOME=str(home/'config'), LOCALAPPDATA=str(home/'local'), APPDATA=str(home/'roam'),
             SSMCP_DESKTOP_EVENTS='1', SSMCP_TEST_NO_BROWSER='1')
    return e


def native_diagnostic(proc):
    # Only staged enum labels, decimal exits and allowlisted diagnostic
    # kinds enter public logs. Never publish the original process output.
    status = re.search(rb'Windows terminal request returned HTTP ([1-5][0-9][0-9])', proc.stderr)
    detail = f'HTTP {status[1].decode("ascii")}' if status else 'unclassified failure' if proc.returncode else 'no HTTP error'
    categories = (
        (b'consumer authorization required', 'no enrolled consumer cache'),
        (b'publishing authorization required', 'no enrolled publisher cache'),
        (b'could not refresh publishing authorization', 'credential refresh failed'),
        (b'refusing Meter owner-terminal profile', 'enrollment profile rejected'),
        (b'cached OAuth grant does not match', 'credential client mismatch'),
        (b'cannot discover SSMCP publishing', 'relay discovery failed'),
        (b'expected an exact device name', 'invalid device name'),
        (b'invalid Windows terminal response', 'invalid terminal response'),
        (b'Windows terminal requires', 'invalid terminal route'),
        (b'not supported', 'unsupported operation'),
        (b'connection closed', 'connection closed'),
        (b'incomplete message', 'incomplete response'),
        (b'timed out', 'timeout'),
        (b'elapsed', 'timeout'),
        (b'certificate', 'certificate verification failed'),
    )
    if not status:
        for needle, category in categories:
            if needle.lower() in proc.stderr.lower():
                detail = category
                break
        else:
            stage = re.search(
                rb'(?m)^ssmcp: Windows terminal \[('
                rb'session|profile|authorization|tls-timeout|tls-connect|tls-peer|'
                rb'http-handshake|http-request|http-body|response-json|response-schema|'
                rb'http-connection|exchange-timeout)\]:', proc.stderr)
            if stage:
                detail = 'stage ' + stage[1].decode('ascii')
            if len(proc.stdout) <= MAX_RESPONSE:
                try:
                    value = json.loads(proc.stdout)
                    structured = value.get('structuredContent')
                    if value.get('isError') is True and isinstance(structured, dict):
                        code = structured.get('exitCode')
                        if type(code) is int and 0 <= code <= 4294967295:
                            detail = f'terminal command exit {code}'
                except (ValueError, AttributeError, TypeError):
                    pass
    return detail


def text_run(args, work, env, expected=True, case=None):
    deadline = OWNER_PROCESS_TIMEOUT if case in ('cmd owner', 'powershell owner') else OTHER_PROCESS_TIMEOUT
    try:
        proc = subprocess.run(args, cwd=work, env=env, stdin=subprocess.DEVNULL,
                              stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=deadline)
    except subprocess.TimeoutExpired:
        if case:
            print(f'CHECK native fixture {case}: process deadline expired', flush=True)
        raise LabError('Fixed native command exceeded process deadline') from None
    except OSError:
        if case:
            print(f'CHECK native fixture {case}: process launch failed', flush=True)
        raise LabError('Fixed native command could not start') from None
    if case:
        detail = native_diagnostic(proc)
        print(f'CHECK native fixture {case}: exit={proc.returncode}; {detail}', flush=True)
    require((proc.returncode == 0) == expected, 'Unexpected status from fixed native CLI action')
    return proc


@contextmanager
def events(args, work, env):
    with subprocess.Popen(args, cwd=work, env=env, stdin=subprocess.DEVNULL,
                          stdout=subprocess.DEVNULL, stderr=subprocess.PIPE) as proc:
        q = Queue(maxsize=32)
        def trace():
            for line in iter(proc.stderr.readline, b''):
                if len(line) <= MAX_EVENT and line.startswith(EVENT):
                    try:
                        data = json.loads(line[len(EVENT):])
                        if isinstance(data, dict):
                            q.put_nowait(data)
                    except Exception:
                        continue
        reader = Thread(target=trace, daemon=True)
        reader.start()
        try:
            yield proc, q
        finally:
            if proc.poll() is None:
                proc.terminate()
                try:
                    proc.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    proc.kill()
                    proc.wait(timeout=5)
            reader.join(timeout=5)
            require(not reader.is_alive(), 'Fixture event reader did not stop')


def wait_event(proc, q, predicate, label):
    end = monotonic() + 50
    while monotonic() < end:
        try:
            event = q.get(timeout=0.25)
        except Empty:
            require(proc.poll() is None, 'Native CLI exited before ' + label)
            continue
        if predicate(event):
            return event
    raise LabError('Timed out waiting for ' + label)


def validate_probe(proc, code, out, err):
    # No fixture output, credentials or arbitrary exception details enter public logs.
    require(len(proc.stdout) <= MAX_RESPONSE, 'Fixed benign terminal result too large')
    result = json.loads(proc.stdout)
    require(isinstance(result, dict), 'Fixed benign terminal result is not an object')
    structured = result.get('structuredContent')
    require(result.get('isError') is (code != 0) and isinstance(structured, dict)
            and type(structured.get('exitCode')) is int and structured['exitCode'] == code
            and isinstance(structured.get('stdout'), str) and structured['stdout'].strip() == out
            and isinstance(structured.get('stderr'), str) and structured['stderr'].strip() == err,
            'Fixed benign terminal streams or exit code did not match')


def validate_missing_consumer_grant(proc):
    # A regular mcp grant must not satisfy explicit owner-terminal enrollment.
    # This failure must occur locally, before any terminal request is sent.
    require(proc.returncode == 1 and not proc.stdout
            and proc.stderr.strip() == (
                b'ssmcp: Windows terminal [authorization]: consumer authorization required; '
                b'run ssmcp route login with this address or alias'),
            'Explicit owner profile did not fail closed on missing enrolled state')


def native_lab(cli, ready):
    require(sys.platform == 'win32' and cli.name.lower() == 'ssmcp.exe', 'Expected native Windows CLI')
    p, origin, ca = receipt(ready)
    target = p['owner'] + '@' + origin.hostname
    # Store all temporary credentials beneath the ACL-restricted fixture root.
    # No real user profile or machine-wide temporary directory is needed.
    with TemporaryDirectory(prefix='win-meter-owner-', dir=ready.parent / 'results') as w:
        work = Path(w)
        ca_path = work / 'ca.pem'
        ca_path.write_bytes(ca)
        cfg = work / 'config.toml'
        profile = work / 'owner-pilot.toml'
        cfg.write_text(f'[hosts.{json.dumps(target)}]\nserver_port = {origin.port}\n'
                       f'ca_file = "ca.pem"\npublisher_name = {json.dumps(p["device"])}\n', encoding='utf-8')
        profile.write_text(f'issuer = {json.dumps(p["issuer"])}\n'
                           f'publisher_client = {json.dumps(p["publisher_client_id"])}\n'
                           f'consumer_client = {json.dumps(p["consumer_client_id"])}\n'
                           f'consumer_callback_port = {urlsplit(p["callback"]).port}\n', encoding='utf-8')
        owner_env = clean_environment(work, 'fixture-owner')
        other_env = clean_environment(work, 'fixture-other')
        ordinary_env = clean_environment(work, 'fixture-ordinary')
        baseline = [str(cli), '-F', str(cfg)]
        pinned = baseline + ['--meter-owner-profile', str(profile)]
        for e in (owner_env, other_env, ordinary_env):
            text_run([str(cli), 'trust', 'add', origin.netloc, p['spki']], work, e)
        caps = json.loads(text_run([str(cli), '--windows-shells-capabilities'], work, owner_env).stdout)
        require(caps == {'cmd':True,'powershell':True}, 'Both Windows native shells must be available under the test token')

        with events(baseline + ['route','login',target,'--device-code'], work, ordinary_env) as (proc, q):
            event = wait_event(proc, q, lambda item: item.get('type') == 'device_code', 'ordinary consumer consent')
            approve(p, 'device_code', event, 'owner', ordinary=True)
            require(proc.wait(timeout=25) == 0, 'Native ordinary consumer route login failed after consent')
        ordinary_state = Path(ordinary_env['XDG_STATE_HOME']) / 'ssmcp' / 'oauth'
        ordinary_tokens = [file for file in ordinary_state.glob('*.json')
                           if json.loads(regular(file, MAX_READY)).get('access_token')]
        require(len(ordinary_tokens) == 1, 'Missing valid separate ordinary consumer credential')
        print('PASS independently consented ordinary consumer token; no owner-terminal authority', flush=True)

        for actor, env in (('owner',owner_env), ('other',other_env)):
            with events(pinned + ['route','login',target,'--browser'], work, env) as (proc, q):
                event = wait_event(proc, q, lambda item: item.get('type') == 'browser_authorization', 'browser consent')
                approve(p, 'browser_authorization', event, actor)
                require(proc.wait(timeout=25) == 0, 'Native route login failed after consent')
        print('PASS enrolled native browser consumer grants for two separate synthetic users', flush=True)

        # Use a fresh publisher process and isolated owner state for each shell.
        # The terminal tunnel is one-shot; this avoids making PowerShell depend
        # on the lifetime of the preceding CMD publisher session.
        for shell, operation, marker in (PROBE_CMD, PROBE_PS):
            shell_env = clean_environment(work, f'fixture-shell-{shell}')
            text_run([str(cli), 'trust', 'add', origin.netloc, p['spki']], work, shell_env)
            publication = pinned + ['--windows-shell', shell, target, '--device-code']
            with events(publication, work, shell_env) as (proc, q):
                event = wait_event(proc, q, lambda item: item.get('type') == 'device_code',
                                   f'{shell} publisher device consent')
                approve(p, 'device_code', event, 'owner')
                wait_event(proc, q, lambda item: item.get('type') == 'publisher'
                           and item.get('state') == 'connected' and item.get('target') == target,
                           f'{shell} authenticated publisher')
                print(f'PASS enrolled native publisher device grant: {shell}', flush=True)
                args = ['route','terminal',target,p['device'],shell,operation]
                result = json.loads(text_run(pinned + args, work, owner_env, case=f'{shell} owner').stdout)
                structured = result.get('structuredContent')
                require(result.get('isError') is False and isinstance(structured, dict)
                        and structured.get('exitCode') == 0 and structured.get('stdout','').strip() == marker,
                        'Fixed benign terminal validation did not match')
                forbidden = (
                    (pinned, other_env, b'HTTP 404', 'other'),
                    (baseline, ordinary_env, b'HTTP 403', 'ordinary'),
                    (pinned, ordinary_env, None, 'isolated'),
                )
                for attempt, env, status, role in forbidden:
                    rejected = text_run(attempt + args, work, env, expected=False,
                                        case=f'{shell} {role}')
                    require(marker.encode() not in rejected.stdout,
                            'Denied fixture attempt returned probe output')
                    if status:
                        require(status in rejected.stderr,
                                'Expected authorization denial was not observed')
                    else:
                        validate_missing_consumer_grant(rejected)
                print('PASS fixed benign Windows probe and denied wrong-account and ordinary-cache attempts: ' + shell,
                      flush=True)
                # Keep the same authorized publisher and controller grant, without a
                # new login or restart. Each command is separate, not replayed.
                fail, recover, out, err, recovered = REPEATED_PROBES[shell]
                failed = text_run(pinned + args[:-1] + [fail], work, owner_env,
                                  expected=False, case=f'{shell} owner')
                validate_probe(failed, 7, out, err)
                success = text_run(pinned + args[:-1] + [recover], work, owner_env,
                                   case=f'{shell} owner')
                validate_probe(success, 0, recovered, '')
                require(proc.poll() is None, 'Publisher stopped during repeated commands')
                print('PASS same publisher handles independent commands and recovers after nonzero exit: ' + shell,
                      flush=True)
    # Enter the final PASS only after the temporary state was actually removed.
    print('PASS private Meter native Windows owner fixture; no production relay used', flush=True)


class InputValidation(unittest.TestCase):
    def test_repeated_probe_validates_exit_and_separate_streams(self):
        def response(code, out, err, is_error):
            return subprocess.CompletedProcess([], int(is_error), json.dumps({
                'isError': is_error, 'structuredContent': {
                    'exitCode': code, 'stdout': out, 'stderr': err
                }
            }).encode(), b'')
        validate_probe(response(7, 'OUT\r\n', 'ERR\r\n', True), 7, 'OUT', 'ERR')
        validate_probe(response(0, 'RECOVERED\n', '', False), 0, 'RECOVERED', '')
        for value in (response(0, 'OUT', 'ERR', True),
                      response(7, 'ERR', 'OUT', True),
                      response(7, 'OUT', 'ERR', False)):
            with self.assertRaises(LabError):
                validate_probe(value, 7, 'OUT', 'ERR')

    def test_pins_loopback_and_disables_redirects(self):
        url('http://127.0.0.1:45124/callback', 'http', {'127.0.0.1'})
        for unsafe in ('http://localhost:45124/callback','http://api.lmm.best:45124/callback',
                       'http://127.0.0.1:45124@api.lmm.best:443/callback',
                       'http://name@127.0.0.1:45124/callback','http://127.0.0.1:45124/callback#x'):
            with self.assertRaises(LabError):
                url(unsafe, 'http', {'127.0.0.1'})

    def test_device_code_requires_exact_uri(self):
        p = {'origin':'https://localhost:4443','issuer':'https://localhost:4443/ssmcp'}
        ok = {'type':'device_code','code':'ABC-123','url':'https://localhost:4443/ssmcp/oauth/device?user_code=ABC-123'}
        self.assertEqual(checked_auth_url(p, ok, 'device_code'), ok['url'])
        with self.assertRaises(LabError):
            checked_auth_url(p, dict(ok, code='OTHER'), 'device_code')

    def test_browsing_grants_accept_only_the_exact_return_uri(self):
        p = {'origin':'https://localhost:4443','issuer':'https://localhost:4443',
             'control_origin':'http://127.0.0.1:4444','control_nonce':'n' * 40,
             'consumer_client_id':'consumer-fixture','callback':'http://127.0.0.1:45124/callback'}
        from urllib.parse import urlencode
        values = {'client_id':p['consumer_client_id'], 'resource':p['origin']+'/mcp',
                  'redirect_uri':p['callback'], 'scope':'mcp','owner_terminal':'1','response_type':'code',
                  'code_challenge_method':'S256','state':'fixture-state','code_challenge':'fixture-challenge'}
        event = {'type':'browser_authorization','url':p['origin']+'/oauth/authorize?'+urlencode(values)}
        with patch(__name__+'.request', side_effect=[
            {'approved':True,'callback_url':p['callback']+'?code=fixture&state=fixture-state'}, None
        ]) as mocked:
            approve(p,'browser_authorization',event,'owner')
            self.assertEqual(mocked.call_count,2)
            self.assertEqual(mocked.call_args_list[0].args[0].full_url,p['control_origin']+'/approve-browser')
        for bad in (p['callback']+'?code=fixture&state=wrong',
                    p['callback'].replace('45124','45125')+'?code=fixture&state=fixture-state',
                    'http://example.test:45124/callback?code=fixture&state=fixture-state'):
            with patch(__name__+'.request', return_value={'approved':True,'callback_url':bad}) as mocked:
                with self.assertRaises(LabError):
                    approve(p,'browser_authorization',event,'owner')
                self.assertEqual(mocked.call_count,1)

    def test_native_diagnostics_do_not_emit_credentials_or_untrusted_output(self):
        def report(stderr, stdout=b'', code=1):
            proc = subprocess.CompletedProcess([], code, stdout, stderr)
            return native_diagnostic(proc)
        self.assertEqual(report(b'ssmcp: Windows terminal [http-body]: private data'),
                         'stage http-body')
        self.assertEqual(report(b'ssmcp: Windows terminal [response-json]: private context'),
                         'stage response-json')
        self.assertEqual(report(b'ssmcp: Windows terminal [arbitrary token]: private data'),
                         'unclassified failure')
        self.assertEqual(report(b'ssmcp: Windows terminal request returned HTTP 403 Forbidden'),
                         'HTTP 403')
        self.assertEqual(report(b'ssmcp: Windows terminal [authorization]: publishing authorization required'),
                         'no enrolled publisher cache')
        self.assertEqual(report(b'ssmcp: Windows terminal [authorization]: consumer authorization required'),
                         'no enrolled consumer cache')
        self.assertEqual(report(b'', b'{"isError":true,"structuredContent":{"exitCode":9,"stderr":"secret"}}'),
                         'terminal command exit 9')
        self.assertEqual(report(b'', b'private fixture data', 0), 'no HTTP error')

    def test_missing_owner_enrollment_requires_exact_local_consumer_denial(self):
        expected = (b'ssmcp: Windows terminal [authorization]: consumer authorization required; '
                    b'run ssmcp route login with this address or alias')
        validate_missing_consumer_grant(subprocess.CompletedProcess([], 1, b'', expected + b'\r\n'))
        for status, out, err in (
            (0, b'', expected),
            (2, b'', expected),
            (1, b'probe output', expected),
            (1, b'', expected.replace(b'consumer', b'publishing')),
            (1, b'', expected.replace(b'[authorization]', b'[http-request]')),
            (1, b'', b'Windows terminal request returned HTTP 403 Forbidden'),
            (1, b'', b'unrelated authorization error'),
        ):
            with self.assertRaises(LabError):
                validate_missing_consumer_grant(subprocess.CompletedProcess([], status, out, err))

    def test_native_process_deadlines_are_bounded_and_fail_closed(self):
        captured = StringIO()
        with redirect_stdout(captured):
            completed = subprocess.CompletedProcess([], 0, b'', b'')
            with patch(__name__+'.subprocess.run', return_value=completed) as mocked:
                text_run([], '.', {}, case='powershell owner')
                self.assertEqual(mocked.call_args.kwargs['timeout'], OWNER_PROCESS_TIMEOUT)
                text_run([], '.', {}, case='cmd owner')
                self.assertEqual(mocked.call_args.kwargs['timeout'], OWNER_PROCESS_TIMEOUT)
                text_run([], '.', {}, case='powershell other')
                self.assertEqual(mocked.call_args.kwargs['timeout'], OTHER_PROCESS_TIMEOUT)
            for exc, message in (
                (subprocess.TimeoutExpired([], 100, output=b'private fixture data'), 'exceeded process deadline'),
                (OSError('private fixture data'), 'could not start'),
            ):
                with patch(__name__+'.subprocess.run', side_effect=exc) as mocked:
                    with self.assertRaisesRegex(LabError, message):
                        text_run([], '.', {}, case='powershell owner')
                    self.assertEqual(mocked.call_count, 1)  # never replay a command
        self.assertIn("process deadline expired", captured.getvalue())
        self.assertIn("process launch failed", captured.getvalue())
        self.assertNotIn("private fixture data", captured.getvalue())

    def test_disposable_windows_paths_do_not_get_real_homes(self):
        with TemporaryDirectory() as temp:
            w = Path(temp)
            a = clean_environment(w, 'a')
            b = clean_environment(w, 'b')
            self.assertNotEqual(a['XDG_STATE_HOME'], b['XDG_STATE_HOME'])
            self.assertEqual(Path(a['USERPROFILE']).parent, w)
            self.assertEqual(a['SSMCP_DESKTOP_EVENTS'], '1')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--self-test', action='store_true')
    parser.add_argument('--ready', type=Path)
    parser.add_argument('--cli', type=Path)
    args = parser.parse_args()
    if args.self_test:
        unittest.main(argv=[sys.argv[0]])
    else:
        try:
            require(args.cli is not None and args.ready is not None, 'CLI and absolute receipt are required')
            native_lab(args.cli.resolve(strict=True), args.ready)
        except LabError as exc:
            print('Private Meter fixture failed: ' + str(exc), file=sys.stderr)
            sys.exit(1)
        except OSError:
            print('Private Meter fixture failed: fixture filesystem or cleanup error', file=sys.stderr)
            sys.exit(1)
        except Exception:
            # Exception data may embed the test nonce, authorization URL, callback
            # code, or local test profile details. Never print the exception text.
            print('Private Meter fixture failed with unexpected transport or test data', file=sys.stderr)
            sys.exit(1)

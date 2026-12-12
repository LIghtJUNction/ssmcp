#!/usr/bin/env python3
"""Check filesystem subcommand help through the public CLI, without network."""
import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', required=True, type=Path)
    parser.add_argument('--help-only', action='store_true',
                        help='run only standalone shell and mount help cases')
    args = parser.parse_args()
    binary = args.binary.resolve()
    with tempfile.TemporaryDirectory(prefix='ssmcp-help-') as directory:
        root = Path(directory)
        env = dict(os.environ, HOME=directory,
                   XDG_CONFIG_HOME=str(root / 'config'),
                   XDG_STATE_HOME=str(root / 'state'))

        def check_help(command, flag, launch, **stdin):
            result = subprocess.run(
                [str(binary), *launch, command, flag], env=env, cwd=root,
                capture_output=True, text=True, timeout=5, **stdin)
            assert result.returncode == 0, (command, flag, launch, result)
            assert result.stdout.startswith(f'Usage: ssmcp {command} '), result
            assert 'a local or remote filesystem tree' in result.stdout, result
            assert not result.stderr, result

        # Help must not load a missing file or parse malformed configuration.
        launches = ([], ['-F', str(root / 'missing.toml')], ['-F', '-'],
                    ['--config-toml', 'not TOML'])
        for command in ('shell', 'mount'):
            for flag in ('--help', '-h'):
                for launch in launches:
                    check_help(command, flag, launch, input='not TOML')
                # Keeping the writer open catches a read that waits for EOF
                # even if the CLI would later discard the input.
                reader, writer = os.pipe()
                with os.fdopen(reader, 'rb') as stream, os.fdopen(writer, 'wb'):
                    check_help(command, flag, ['-F', '-'], stdin=stream)
        assert not list(root.iterdir()), list(root.iterdir())
        print('PASS: 20 filesystem help cases')
        if args.help_only:
            return

        def run(*arguments):
            return subprocess.run([str(binary), *arguments], env=env, cwd=root,
                                  capture_output=True, text=True, timeout=5)

        # Ordinary operations and option payloads must keep reaching their own
        # parsers. In particular, a help-looking target is still a target.
        for command in ('shell', 'mount'):
            arguments = (['ls', '/'] if command == 'shell' else [])
            prefix = ([] if command == 'shell' else ['unused-mount'])
            for flag in ('--help', '-h'):
                result = run(command, *prefix, '--target', flag, *arguments)
                assert result.returncode == 1, result
                assert f'no configured alias "{flag}"' in result.stderr, result
                assert not result.stdout, result

        result = run('shell', '--', '--help')
        assert result.returncode == 1, result
        assert 'unknown command or invalid arguments' in result.stderr, result
        result = run('shell', 'help')
        assert result.returncode == 0, result
        assert 'ls [PATH]' in json.loads(result.stdout)['content'][0]['text'], result

        # A normal local read with a help-looking path remains an operation.
        source = root / 'payload.txt'
        source.write_text('ordinary fixture contents', encoding='utf-8')
        config = '[mounts]\n"/--help" = { source = "payload.txt", mode = "0444" }\n'
        result = run('--config-toml', config, 'shell', 'read', '/--help')
        assert result.returncode == 0, result
        assert 'ordinary fixture contents' in result.stdout, result
        assert not result.stderr, result

        # Match portable-smoke.py on Python 3.10, which lacks tomllib.
        manifest = Path(__file__).resolve().parents[1] / 'Cargo.toml'
        expected = re.search(r'^version = "([^"]+)"', manifest.read_text(), re.M)[1]
        for flag in ('--version', '-V'):
            result = run(flag)
            assert result.returncode == 0, result
            assert result.stdout == f'ssmcp {expected}\n', result
            assert not result.stderr, result
        for flag in ('--help', '-h'):
            result = run(flag)
            assert result.returncode == 0, result
            assert 'Usage: ssmcp ' in result.stdout, result
            assert not result.stderr, result
    print('PASS: 11 normal parsing, usage and version cases')


if __name__ == '__main__':
    main()

#!/usr/bin/env python3
"""Check filesystem subcommand help through the public CLI, without network."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import tempfile
import tomllib


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', required=True, type=Path)
    args = parser.parse_args()
    binary = args.binary.resolve()
    with tempfile.TemporaryDirectory(prefix='ssmcp-help-') as directory:
        root = Path(directory)
        env = dict(os.environ, HOME=directory,
                   XDG_CONFIG_HOME=str(root / 'config'),
                   XDG_STATE_HOME=str(root / 'state'))
        # No configuration exists. Help must avoid loading an explicitly
        # missing file or parsing invalid text supplied through stdin.
        for command in ('shell', 'mount'):
            for flag in ('--help', '-h'):
                for launch in ([], ['-F', str(root / 'missing.toml')], ['-F', '-']):
                    result = subprocess.run(
                        [str(binary), *launch, command, flag], env=env,
                        cwd=root, input='not TOML', capture_output=True,
                        text=True, timeout=5)
                    assert result.returncode == 0, (command, flag, launch, result)
                    assert f'Usage: ssmcp {command} ' in result.stdout, result
                    assert 'a local or remote filesystem tree' in result.stdout, result
                    assert not result.stderr, result
        assert not list(root.iterdir()), list(root.iterdir())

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

        expected = tomllib.loads((Path(__file__).resolve().parents[1] / 'Cargo.toml').read_text())['package']['version']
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
    print('PASS: 12 filesystem help cases; 11 normal parsing, usage and version cases')


if __name__ == '__main__':
    main()

#!/usr/bin/env python3
"""Exercise the POSIX installer with synthetic release assets and no network."""
import hashlib
import io
import os
from pathlib import Path
import subprocess
import tarfile
import tempfile
import unittest

INSTALLER = Path(__file__).resolve().parents[1] / 'scripts/install.sh'


class InstallerTests(unittest.TestCase):
    def run_install(self, *, checksum_ok=True, binary_version='1.2.3'):
        with tempfile.TemporaryDirectory(prefix='ssmcp installer ') as directory:
            root = Path(directory)
            fixtures = root / 'fixtures'
            fixtures.mkdir()
            payload = f'#!/bin/sh\nprintf "ssmcp {binary_version}\\n"\n'.encode()
            archive = fixtures / 'archive'
            with tarfile.open(archive, 'w:gz') as output:
                entry = tarfile.TarInfo('ssmcp')
                entry.size = len(payload)
                entry.mode = 0o755
                output.addfile(entry, io.BytesIO(payload))
            digest = hashlib.sha256(archive.read_bytes()).hexdigest() if checksum_ok else '0' * 64
            (fixtures / 'SHA256SUMS').write_text(f'{digest}  ssmcp-x86_64-unknown-linux-gnu.tar.gz\n')
            commands = root / 'commands'
            commands.mkdir()
            # Only download and host detection are substituted. Real extraction,
            # hashing, executable validation and atomic installation still run.
            for name, content in {
                'uname': '#!/bin/sh\ncase "$1" in -s) echo Linux;; -m) echo x86_64;; *) exit 1;; esac\n',
                'curl': '''#!/bin/sh
asset=archive
output=
while [ "$#" -gt 0 ]; do
    case "$1" in
        */SHA256SUMS) asset=SHA256SUMS ;;
        --output) shift; output=$1 ;;
    esac
    shift
done
[ -n "$output" ] || exit 1
cp "$FIXTURES/$asset" "$output"
''',
            }.items():
                path = commands / name
                path.write_text(content)
                path.chmod(0o755)
            destination = root / 'local bin'
            destination.mkdir()
            installed = destination / 'ssmcp'
            installed.write_text('old installation\n')
            env = dict(os.environ, PATH=f'{commands}:{os.environ["PATH"]}', FIXTURES=str(fixtures))
            result = subprocess.run(['sh', str(INSTALLER), '--version', 'v1.2.3', '--dir', str(destination)], env=env, capture_output=True, text=True, timeout=15)
            contents = installed.read_bytes()
            self.assertEqual(list(destination.glob('.ssmcp.*')), [])
            return result, contents, payload

    def test_install_to_path_with_spaces(self):
        result, contents, payload = self.run_install()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(contents, payload)

    def test_missing_values_stop_before_platform_detection(self):
        with tempfile.TemporaryDirectory() as directory:
            # No external commands are needed to diagnose incomplete arguments.
            env = {'HOME': directory, 'PATH': directory}
            for args in [
                ('--dir',), ('--version',),
                ('--dir', '--help'), ('--version', '-h'),
                ('--dir', '--version', 'v1.2.3'), ('--version', '--dir', 'bin'),
            ]:
                with self.subTest(args=args):
                    result = subprocess.run(
                        ['/bin/sh', str(INSTALLER), *args], cwd=directory, env=env,
                        capture_output=True, text=True, timeout=5,
                    )
                    self.assertEqual(result.returncode, 1)
                    self.assertEqual(result.stdout, '')
                    self.assertEqual(result.stderr, f'ssmcp install: {args[0]} requires a value\n')

    def test_checksum_failure_preserves_installation(self):
        result, contents, _ = self.run_install(checksum_ok=False)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('all public download routes failed verification', result.stderr)
        self.assertEqual(contents, b'old installation\n')

    def test_version_mismatch_preserves_installation(self):
        result, contents, _ = self.run_install(binary_version='9.9.9')
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('executable version differs', result.stderr)
        self.assertEqual(contents, b'old installation\n')


if __name__ == '__main__':
    unittest.main()

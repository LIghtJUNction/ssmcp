#!/usr/bin/env python3
"""Exercise the POSIX installer with synthetic release assets and no network."""
import hashlib
import io
import os
from pathlib import Path
import re
import subprocess
import shutil
import tarfile
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
INSTALLER = ROOT / 'scripts/install.sh'
INSTALL_PIPELINE = re.search(r"^```sh\n([^\n]+)\n```", (ROOT / "README.md").read_text(), re.M)[1]


class InstallerTests(unittest.TestCase):
    def run_install(self, *, checksum_ok=True, binary_version='1.2.3',
                    default=False, path_mode='missing', collision='normal', component='ssmcp'):
        with tempfile.TemporaryDirectory(prefix='ssmcp installer ') as directory:
            root = Path(directory)
            fixtures = root / 'fixtures'
            fixtures.mkdir()
            payload = f'#!/bin/sh\nprintf "{component} {binary_version}\\n"\n'.encode()
            archive = fixtures / 'archive'
            with tarfile.open(archive, 'w:gz') as output:
                entry = tarfile.TarInfo(component)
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
        https://github.com/LIghtJUNction/ssmcp/releases/latest/download/install.sh)
            cat "$INSTALLER"
            exit
            ;;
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
            home = root / 'home dir'
            destination = home / '.local/bin' if default else root / 'local bin'
            destination.mkdir(parents=True)
            installed = destination / component
            old = b'#!/bin/sh\nprintf "ssmcp 1.2.2\\n"\n'
            if collision == 'symlink':
                foreign = root / 'foreign'
                foreign.write_bytes(old)
                installed.symlink_to(foreign)
            elif collision != 'absent':
                installed.write_bytes(old)
                if collision == 'normal':
                    installed.chmod(0o755)
            legacy_dir = home / '.local/opt/ssmcp/bin'
            legacy_dir.mkdir(parents=True)
            legacy = legacy_dir / 'ssmcp'
            legacy.write_bytes(old)
            legacy.chmod(0o755)
            # Keep the PATH assertion independent of any ssmcp executable
            # installed on the host running the test. The real utilities remain
            # available through a private directory, while this directory has
            # no ssmcp entry to shadow the freshly installed destination.
            system_tools = root / 'system tools'
            system_tools.mkdir()
            for name in ('awk', 'cat', 'chmod', 'cp', 'dirname', 'grep', 'gzip',
                         'mkdir', 'mktemp', 'mv', 'rm', 'sha256sum', 'sh', 'tar'):
                source = shutil.which(name)
                if source:
                    (system_tools / name).symlink_to(source)
            dirs = [str(commands)]
            if path_mode == 'shadow':
                dirs.append(str(legacy_dir))
            if path_mode in ('ready', 'shadow'):
                dirs.append(str(destination))
            dirs.append(str(system_tools))
            env = dict(os.environ, HOME=str(home), PATH=os.pathsep.join(dirs),
                       FIXTURES=str(fixtures), INSTALLER=str(INSTALLER))
            env.pop('SSMCP_VERSION', None)
            env.pop('SSMCP_INSTALL_DIR', None)
            command = ['/bin/sh', str(INSTALLER), '--component', component, '--version', 'v1.2.3', '--dir', str(destination)]
            if default:
                # Use the README pipeline, stubbing only the HTTP transport.
                command = ['/bin/sh', '-c', INSTALL_PIPELINE]
            result = subprocess.run(command, env=env, capture_output=True, text=True, timeout=15)
            contents = installed.read_bytes()
            self.assertEqual(list(destination.glob('.ssmcp.*')), [])
            self.assertEqual(legacy.read_bytes(), old)
            self.assertEqual(installed.is_symlink(), collision == 'symlink')
            return result, contents, payload

    def test_install_receiver(self):
        result, contents, payload = self.run_install(component='ssmcpd')
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(contents, payload)
        self.assertIn('ssmcpd 1.2.3', result.stdout)

    def test_install_to_path_with_spaces(self):
        result, contents, payload = self.run_install()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(contents, payload)

    def test_pipeline_default_destination_and_missing_path(self):
        result, contents, payload = self.run_install(default=True, collision='absent')
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(contents, payload)
        self.assertIn('home dir/.local/bin/ssmcp', result.stdout)
        self.assertIn('add this directory to PATH', result.stdout)
        self.assertNotIn('then run: ssmcp', result.stdout)

    def test_pipeline_default_with_path(self):
        result, contents, payload = self.run_install(default=True, path_mode='ready')
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(contents, payload)
        self.assertIn('SSMCP Installed — Quickstart', result.stdout)
        self.assertIn('ssmcp rescue', result.stdout)
        self.assertNotIn('add this directory to PATH', result.stdout)

    def test_pipeline_does_not_replace_a_shadowing_legacy_copy(self):
        result, contents, payload = self.run_install(default=True, path_mode='shadow')
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(contents, payload)
        self.assertIn('Your PATH currently selects a different ssmcp', result.stdout)
        self.assertIn('home dir/.local/opt/ssmcp/bin/ssmcp', result.stdout)
        self.assertIn('Use the new executable directly:', result.stdout)

    def test_refuses_foreign_file_or_link(self):
        for collision in ('regular', 'symlink'):
            with self.subTest(collision=collision):
                result, contents, _ = self.run_install(default=True, collision=collision)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn('refusing to replace', result.stderr)
                self.assertEqual(contents, b'#!/bin/sh\nprintf "ssmcp 1.2.2\\n"\n')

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
        self.assertEqual(contents, b'#!/bin/sh\nprintf "ssmcp 1.2.2\\n"\n')

    def test_version_mismatch_preserves_installation(self):
        result, contents, _ = self.run_install(binary_version='9.9.9')
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('executable version differs', result.stderr)
        self.assertEqual(contents, b'#!/bin/sh\nprintf "ssmcp 1.2.2\\n"\n')


if __name__ == '__main__':
    unittest.main()

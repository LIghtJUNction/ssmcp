#!/usr/bin/env python3
"""Offline Linux smoke test of native metadata through the public local shell.

Uses only synthetic files, the Python standard library and a built ssmcp binary.
No listener, upstream, saved account or device is needed.
"""

import argparse
import json
import os
from pathlib import Path
import stat
import struct
import subprocess
import sys
import tempfile


def snapshot(path):
    metadata = path.stat()
    return (
        metadata.st_uid,
        metadata.st_gid,
        stat.S_IMODE(metadata.st_mode),
        {name: os.getxattr(path, name) for name in os.listxattr(path)},
    )


def acl(group=4):
    # The mapped UID works in both ordinary and single-UID cloud namespaces.
    entries = [
        (1, 6, 0xFFFFFFFF),
        (2, 4, os.getuid()),
        (4, group, 0xFFFFFFFF),
        (16, 4, 0xFFFFFFFF),
        (32, 0, 0xFFFFFFFF),
    ]
    return struct.pack("<I", 2) + b"".join(
        struct.pack("<HHI", *entry) for entry in entries
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--ssmcp", default="target/debug/ssmcp")
    args = parser.parse_args()
    if sys.platform != "linux":
        parser.error("this smoke test requires Linux with POSIX ACL support")
    binary = Path(args.ssmcp).resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix="ssmcp-native-metadata-") as directory:
        scratch = Path(directory)
        files = scratch / "files"
        files.mkdir()
        note = files / "note"
        note.write_bytes(b"original note")
        note.chmod(0o640)
        os.setxattr(note, "system.posix_acl_access", acl())
        os.setxattr(note, "user.description", b"ordinary file metadata")
        os.setxattr(note, "user.empty", b"")
        expected = snapshot(note)

        plain = files / "plain"
        plain.write_bytes(b"plain")
        plain.chmod(0o640)
        plain_expected = snapshot(plain)
        os.setxattr(files, "system.posix_acl_default", acl(group=0))

        config = scratch / "config.toml"
        config.write_text(
            '[mounts]\n"/files" = { source = '
            + json.dumps(str(files))
            + ', mode = "0700" }\n',
            encoding="utf-8",
        )

        def shell(verb, values, succeeds=True):
            command = verb + " " + json.dumps(values)
            result = subprocess.run(
                [str(binary), "-F", str(config), "shell", command],
                capture_output=True,
                text=True,
                timeout=20,
            )
            if (result.returncode == 0) != succeeds:
                raise AssertionError(
                    f"{verb} returned {result.returncode}: "
                    f"{result.stdout}{result.stderr}"
                )

        shell("write", {"path": "/files/note", "text": "updated note"})
        assert note.read_bytes() == b"updated note"
        assert snapshot(note) == expected
        shell(
            "edit",
            {"path": "/files/note", "old_text": "updated", "new_text": "edited"},
        )
        assert note.read_bytes() == b"edited note"
        assert snapshot(note) == expected
        inode = note.stat().st_ino
        shell(
            "edit",
            {"path": "/files/note", "old_text": "missing", "new_text": "unused"},
            succeeds=False,
        )
        assert note.read_bytes() == b"edited note"
        assert note.stat().st_ino == inode
        assert snapshot(note) == expected
        shell("write", {"path": "/files/plain", "text": "complete"})
        assert plain.read_bytes() == b"complete"
        assert snapshot(plain) == plain_expected
        assert sorted(path.name for path in files.iterdir()) == ["note", "plain"]
    print("PASS: local shell write/edit preserve metadata; failed edit publishes nothing")


if __name__ == "__main__":
    main()

"""Check the package handoff without changing the host package database."""
import os
from pathlib import Path
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
BACKEND = ROOT / "native/foundation/target/debug/desktop-foundationctl"
PACKAGE = "desktop-foundation-oo7-prompt-fix"


class Oo7Package(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.directory = Path(temporary.name)
        self.bin = self.directory / "bin"
        self.bin.mkdir()
        self.log = self.directory / "log"
        self.env = dict(os.environ, PATH=f"{self.bin}:{os.environ['PATH']}",
                        XDG_CACHE_HOME=str(self.directory / "cache"),
                        TEST_LOG=str(self.log), TEST_STOCK="0.7.3-2.1", TEST_FIX="")
        self.stub("pacman", f'''
case "$*" in
    '-Q oo7') printf 'oo7 %s\\n' "$TEST_STOCK" ;;
    '-Q {PACKAGE}') [ -n "$TEST_FIX" ] && printf '{PACKAGE} %s\\n' "$TEST_FIX" ;;
    '-Qp '*) [ -f "$2" ] && printf '{PACKAGE} %s\\n' "${{TEST_ARCHIVE_VERSION:-0.7.3-1}}" ;;
    *) exit 99 ;;
esac
''')
        self.stub("makepkg", f'''
archive="$PKGDEST/{PACKAGE}-0.7.3-1-x86_64.pkg.tar.zst"
case "$1" in
    --packagelist) printf '%s\\n' "$archive" ;;
    --force) test -f PKGBUILD && test -f prompt.patch && touch "$archive" &&
        printf 'build\\n' >> "$TEST_LOG" ;;
    *) exit 99 ;;
esac
''')
        self.stub("sudo", '''
test "$1" = /usr/bin/pacman && test "$2" = -U && test -f "$4" &&
    printf 'install\\n' >> "$TEST_LOG"
''')
        self.stub("systemctl", '''
printf '%s\\n' "$*" >> "$TEST_LOG"
''')

    def stub(self, name, body):
        path = self.bin / name
        path.write_text("#!/bin/sh\n" + body)
        path.chmod(0o700)

    def invoke(self, **changes):
        return subprocess.run(
            [BACKEND, "--root", ROOT, "keyring", "install-prompt-fix"],
            env=dict(self.env, **changes), capture_output=True, text=True, timeout=10,
        )

    def test_builds_and_installs_for_affected_version_without_restarting_daemon(self):
        result = self.invoke()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.log.read_text().splitlines(),
                         ["build", "install", "--user daemon-reload"])

    def test_skips_existing_backport_and_other_stock_versions(self):
        for changes in ({"TEST_FIX": "0.7.3-1"}, {"TEST_STOCK": "0.7.4-1"}):
            result = self.invoke(**changes)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertFalse(self.log.exists())

    def test_rejects_mismatched_archive_before_privilege(self):
        result = self.invoke(TEST_ARCHIVE_VERSION="0.7.4-1")
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(self.log.read_text().splitlines(), ["build"])


if __name__ == "__main__":
    unittest.main()

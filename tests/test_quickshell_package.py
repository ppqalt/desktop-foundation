"""Exercise the actual package check without installing packages."""
from pathlib import Path
import subprocess
import tempfile
import unittest

RECIPE = Path(__file__).resolve().parents[1] / "patches/quickshell/PKGBUILD"


class QuickshellPackage(unittest.TestCase):
    def test_build_gate_and_distribution_release(self):
        with tempfile.TemporaryDirectory() as tmp:
            source = Path(tmp) / "quickshell-4f508be500de"
            executable = source / "build/src/quickshell"
            executable.parent.mkdir(parents=True)
            executable.write_text('#!/bin/sh\n[ "$*" = --private-check-compat ] || exit 99\nexit "$PROBE"\n')
            executable.chmod(0o755)
            for status in (0, 1):
                result = subprocess.run([
                    "bash", "-ec",
                    'DF_QS_RELEASE=1.1; srcdir=$1; export PROBE=$2; source "$3"; '
                    'test "$pkgname-$pkgver-$pkgrel" = quickshell-0.3.2-1.1; cd "$srcdir"; prepare; check',
                    "fixture", tmp, str(status), str(RECIPE)
                ])
                self.assertEqual(result.returncode, status)

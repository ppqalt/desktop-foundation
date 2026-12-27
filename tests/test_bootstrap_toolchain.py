"""Execute actual bootstrap with inert package, privilege and rustup tools."""
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]


class BootstrapToolchain(unittest.TestCase):
    def run_bootstrap(self, missing='', dev=False, install_fails=False, build_only=False, standard=False, packages_missing=False, catalog=""):
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            scripts = base / 'repo/scripts'
            scripts.mkdir(parents=True)
            shutil.copy2(ROOT / 'scripts/bootstrap', scripts / 'bootstrap')
            shutil.copytree(ROOT / 'packages', base / 'repo/packages')
            tools = base / 'bin'
            tools.mkdir()
            log = base / 'commands'
            for name, content in {
                'pacman': 'if [ "$1" = -Sl ]; then printf "%s\\n" "$CATALOG"; exit 0; fi; [ "$1" != -T ] || [ "$PACKAGES_MISSING" != 1 ] || exit 1; printf "pacman %s\\n" "$*" >> "$LOG"; exit 0',
                'sudo': 'printf "sudo %s\\n" "$*" >> "$LOG"',
                'rustup': '''printf 'rustup %s\\n' "$*" >> "$LOG"
if [ "$1" = run ] && [ "$4" = --version ] && [ "$3" = "$MISSING" ]; then exit 1; fi
if [ "$1 $2" = 'toolchain install' ] && [ "$FAIL_INSTALL" = 1 ]; then exit 1; fi
''',
            }.items():
                path = tools / name
                path.write_text('#!/bin/sh\n' + content + '\n')
                path.chmod(0o755)
            env = dict(os.environ, PATH=str(tools) + os.pathsep + os.environ['PATH'],
                       LOG=str(log), MISSING=missing, FAIL_INSTALL=str(int(install_fails)), PACKAGES_MISSING=str(int(packages_missing)), CATALOG=catalog)
            # Private copy redirects only Qt executable presence probes. Actual
            # option, package and toolchain logic remains the production script.
            if dev:
                text = (scripts / 'bootstrap').read_text().replace('test -x "/usr/lib/qt6/bin/$tool"', ': "$tool"')
                (scripts / 'bootstrap').write_text(text)
            result = subprocess.run(['bash', str(scripts / 'bootstrap')] + (['--dev'] if dev else []) + (['--build-only'] if build_only else []) + (['--standard', '--firmware', '--recording', '--niri-build'] if standard else []),
                                    env=env, text=True, capture_output=True, timeout=10)
            return result, log.read_text().splitlines() if log.exists() else []

    def test_standard_uses_one_solver_transaction_for_all_selected_packages(self):
        result, commands = self.run_bootstrap(standard=True, packages_missing=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        installs = [c for c in commands if c.startswith('sudo pacman ')]
        self.assertEqual(len(installs), 1, installs)
        words = installs[0].split()
        for token in ['-Syu', '--needed', '--noconfirm', '--ask=4', 'paru',
                      'brave-origin-bin', 'chatgpt-desktop-bin', 'vesktop-bin',
                      'nautilus', 'mkinitcpio-firmware', 'gpu-screen-recorder',
                      'libarchive', 'rustup']:
            self.assertIn(token, words)
        self.assertEqual(len(words), len(set(words)))

    def test_cachyos_equivalents_follow_enabled_repository_order(self):
        catalog = 'extra paru 1\ncachyos-v3 paru 1\ncachyos paru 1\nextra rustup 1\ncachyos rustup 1'
        result, commands = self.run_bootstrap(standard=True, packages_missing=True, catalog=catalog)
        self.assertEqual(result.returncode, 0, result.stderr)
        installs = [c.split() for c in commands if c.startswith('sudo pacman ')]
        self.assertEqual(len(installs), 1)
        self.assertIn('cachyos-v3/paru', installs[0])
        self.assertNotIn('cachyos/paru', installs[0])
        self.assertIn('cachyos/rustup', installs[0])
        self.assertIn('nautilus', installs[0])

    def test_core_provisions_video_wallpaper_and_repair_build_tools(self):
        result, commands = self.run_bootstrap(packages_missing=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        installs = [command for command in commands if command.startswith('sudo pacman ')]
        self.assertEqual(len(installs), 1)
        recipe = subprocess.check_output([
            'bash', '-ec', 'DF_QS_RELEASE=1; source "$1"; printf "%s\n" "${makedepends[@]}"',
            'fixture', ROOT / 'patches/quickshell/PKGBUILD',
        ], text=True).splitlines()
        for package in ['mpvpaper', 'base-devel', 'git', *recipe]:
            self.assertIn(package, installs[0].split())

    def test_build_bootstrap_does_not_install_runtime_or_start_services(self):
        result, commands = self.run_bootstrap(build_only=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn('pacman -T rustup', commands)
        for package in ('make', 'cmake', 'qt6-declarative', 'mpv'):
            self.assertIn(f'pacman -T {package}', commands)
        self.assertIn('pacman -T sqlite', commands)
        self.assertIn('pacman -T dav1d', commands)
        self.assertIn('pacman -T wayland', commands)
        self.assertFalse(any('quickshell' in command or 'bluetooth' in command or 'systemctl' in command for command in commands))

    def test_complete_pinned_toolchain_is_reused(self):
        result, commands = self.run_bootstrap()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn('rustup run 1.98.1 rustc --version', commands)
        self.assertIn('rustup run 1.98.1 cargo --version', commands)
        self.assertFalse(any('toolchain install' in c for c in commands))

    def test_missing_or_partial_toolchain_is_installed_and_failure_stops(self):
        for missing in ['rustc', 'cargo']:
            with self.subTest(missing=missing):
                result, commands = self.run_bootstrap(missing=missing)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertIn('rustup toolchain install 1.98.1 --profile minimal', commands)
        result, commands = self.run_bootstrap(missing='cargo', install_fails=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertFalse(any('enable --now' in c for c in commands))

    def test_dev_tools_use_pin_without_changing_global_default(self):
        result, commands = self.run_bootstrap(dev=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn('rustup component add --toolchain 1.98.1 rustfmt clippy rust-analyzer', commands)
        self.assertIn('rustup run 1.98.1 cargo clippy --version', commands)
        self.assertFalse(any(c.startswith('rustup default ') for c in commands))
        for tool in ['rustc', 'cargo', 'rustfmt', 'rust-analyzer']:
            self.assertIn(f'rustup run 1.98.1 {tool} --version', commands)

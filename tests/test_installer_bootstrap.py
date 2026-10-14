"""Isolated bootstrap transport and wrapper regression coverage; never install packages."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest


ROOT = Path(__file__).resolve().parent.parent
BOOTSTRAP = ROOT / 'scripts/install-desktop'


@unittest.skipIf(os.geteuid() == 0, 'bootstrap deliberately refuses root')
class BootstrapTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix='foundation-bootstrap-test-')
        self.addCleanup(self.temp.cleanup)
        self.base = Path(self.temp.name)
        self.remote = self.base / 'remote'
        self.remote.mkdir()
        self.git('init', '--quiet', '--initial-branch=main', self.remote)
        scripts = self.remote / 'scripts'
        scripts.mkdir()
        self.write(scripts / 'fixture-installer', '''#!/usr/bin/env python3
import json, os, sys
from pathlib import Path
Path(os.environ['TEST_BOOTSTRAP_LOG']).write_text(json.dumps({'argv': sys.argv[1:]}))
''')
        self.write(scripts / 'build-installer', '''#!/usr/bin/env bash
set -euo pipefail
root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
mkdir -p "$root/native/installer/target/release"
cp "$root/scripts/fixture-installer" "$root/native/installer/target/release/foundation-installer"
''')
        self.write(scripts / 'universal-install', '''#!/usr/bin/env bash
set -euo pipefail
root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
"$root/scripts/build-installer"
if [[ $# == 0 || $1 == -* ]]; then set -- install "$@"; fi
exec "$root/native/installer/target/release/foundation-installer" --root "$root" "$@"
''')
        self.git('-C', self.remote, 'add', 'scripts')
        self.git('-C', self.remote, '-c', 'user.name=Fixture', '-c', 'user.email=fixture@example.invalid',
                 'commit', '--quiet', '-m', 'fixture source')
        self.commit = self.git('-C', self.remote, 'rev-parse', 'HEAD').stdout.strip()
        self.checkout = self.base / 'home/Projects/desktop-foundation'
        self.log = self.base / 'invocation.json'
        self.env = dict(os.environ, HOME=str(self.base / 'home'),
                        XDG_STATE_HOME=str(self.base / 'state'),
                        DF_INSTALLER_BOOTSTRAP_TEST='1',
                        DF_BOOTSTRAP_TEST_SOURCE=str(self.remote),
                        TEST_BOOTSTRAP_LOG=str(self.log))
        self.env.pop('DF_BOOTSTRAP_TEST_UID', None)

    def git(self, *args):
        return subprocess.run(['git', *map(str, args)], capture_output=True,
                              text=True, check=True, timeout=15)

    def write(self, path, text):
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)
        path.chmod(0o755)

    def run_bootstrap(self, *args, env=None):
        return subprocess.run(['bash', str(BOOTSTRAP), *map(str, args)],
                              env=env or self.env, capture_output=True, text=True, timeout=30)

    def invocation(self):
        return json.loads(self.log.read_text())['argv']

    def clone_owner(self):
        owner = self.base / 'managed-owner'
        self.git('clone', '--quiet', self.remote, owner)
        return owner

    def test_fresh_transport_pins_complete_git_commit_before_execution(self):
        result = self.run_bootstrap('--dry-run', '--json')
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.git('-C', self.checkout, 'rev-parse', 'HEAD').stdout.strip(), self.commit)
        self.assertEqual(self.invocation(), ['--root', str(self.checkout), 'install', '--dry-run', '--json'])
        self.assertFalse(list(self.checkout.parent.glob('.desktop-foundation-bootstrap.*')))

    def test_documented_single_command_downloads_verifies_and_executes(self):
        tools = self.base / 'curl-fixture'
        tools.mkdir()
        self.write(tools / 'curl', '''#!/usr/bin/env python3
import os, shutil, sys
from pathlib import Path
target = Path(sys.argv[sys.argv.index('--output') + 1])
shutil.copyfile(os.environ['TEST_BOOTSTRAP_SOURCE'], target)
Path(os.environ['TEST_DOWNLOAD_LOG']).write_text(str(target))
if os.environ.get('TEST_DOWNLOAD_CORRUPT'):
    target.write_bytes(target.read_bytes() + b'\\necho must-not-execute\\n')
''')
        command = (ROOT / 'docs/bootstrap.md').read_text().split('```sh\n', 1)[1].split('```', 1)[0]
        download_log = self.base / 'download-path'
        env = dict(self.env, PATH=str(tools) + os.pathsep + os.environ['PATH'],
                   TEST_BOOTSTRAP_SOURCE=str(BOOTSTRAP), TEST_DOWNLOAD_LOG=str(download_log))
        result = subprocess.run(['bash', '-c', command], env=env,
                                capture_output=True, text=True, timeout=30)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.invocation(), ['--root', str(self.checkout), 'install'])
        self.assertFalse(Path(download_log.read_text()).exists(), 'temporary script must be removed')

    def test_documented_command_rejects_changed_download_before_execution(self):
        tools = self.base / 'curl-fixture'
        tools.mkdir()
        self.write(tools / 'curl', '''#!/usr/bin/env python3
import os, sys
from pathlib import Path
target = Path(sys.argv[sys.argv.index('--output') + 1])
target.write_bytes(Path(os.environ['TEST_BOOTSTRAP_SOURCE']).read_bytes() + b'\\necho unsafe\\n')
Path(os.environ['TEST_DOWNLOAD_LOG']).write_text(str(target))
''')
        command = (ROOT / 'docs/bootstrap.md').read_text().split('```sh\n', 1)[1].split('```', 1)[0]
        download_log = self.base / 'download-path'
        env = dict(self.env, PATH=str(tools) + os.pathsep + os.environ['PATH'],
                   TEST_BOOTSTRAP_SOURCE=str(BOOTSTRAP), TEST_DOWNLOAD_LOG=str(download_log))
        result = subprocess.run(['bash', '-c', command], env=env,
                                capture_output=True, text=True, timeout=10)
        self.assertNotEqual(result.returncode, 0)
        self.assertNotIn('unsafe', result.stdout)
        self.assertFalse(self.log.exists())
        self.assertFalse(self.checkout.exists())
        self.assertFalse(Path(download_log.read_text()).exists())

    def test_annotated_tag_is_peeled_to_commit(self):
        self.git('-C', self.remote, '-c', 'user.name=Fixture', '-c', 'user.email=fixture@example.invalid',
                 'tag', '-a', 'fixture-release', '-m', 'fixture tag')
        result = self.run_bootstrap('--revision', 'fixture-release', '--dry-run')
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn(self.commit, result.stdout)

    def test_download_failure_cleans_partial_source_without_execution(self):
        result = self.run_bootstrap('--revision', '1' * 40, '--dry-run')
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('download failed', result.stderr.lower())
        self.assertFalse(self.checkout.exists())
        self.assertFalse(self.log.exists())
        self.assertFalse(list(self.checkout.parent.glob('.desktop-foundation-bootstrap.*')))

    def test_missing_ref_fails_before_checkout_creation(self):
        result = self.run_bootstrap('--revision', 'does-not-exist', '--dry-run')
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('Could not resolve', result.stderr)
        self.assertFalse(self.checkout.exists())
        self.assertFalse(self.log.exists())

    def test_existing_checkout_work_and_branch_are_preserved_until_engine(self):
        owner = self.clone_owner()
        self.git('-C', owner, 'switch', '--quiet', '-c', 'local-development')
        note = owner / 'user-note.txt'
        note.write_text('preserve this local work\n')
        before = self.git('-C', owner, 'status', '--porcelain').stdout
        result = self.run_bootstrap('--checkout', owner, '--dry-run')
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.git('-C', owner, 'branch', '--show-current').stdout.strip(), 'local-development')
        self.assertEqual(self.git('-C', owner, 'status', '--porcelain').stdout, before)
        argv = self.invocation()
        self.assertEqual(argv[:2], ['--root', str(owner)])
        self.assertEqual(argv[4:7], ['--update-ref', self.commit, 'install'])
        staged = Path(argv[3])
        self.assertFalse(staged.exists(), 'private staged checkout must be cleaned after execution')
        self.assertEqual(note.read_text(), 'preserve this local work\n')

    def test_existing_local_commit_is_not_discarded(self):
        owner = self.clone_owner()
        (owner / 'local.txt').write_text('local commit\n')
        self.git('-C', owner, 'add', 'local.txt')
        self.git('-C', owner, '-c', 'user.name=Fixture', '-c', 'user.email=fixture@example.invalid',
                 'commit', '--quiet', '-m', 'local work')
        local = self.git('-C', owner, 'rev-parse', 'HEAD').stdout
        result = self.run_bootstrap('--checkout', owner, '--dry-run')
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.git('-C', owner, 'rev-parse', 'HEAD').stdout, local)
        self.assertEqual(self.invocation()[5], self.commit)

    def test_deployment_journal_owner_precedes_default_or_requested_checkout(self):
        owner = self.clone_owner()
        manifest = Path(self.env['XDG_STATE_HOME']) / 'desktop-foundation/manifest.json'
        manifest.parent.mkdir(parents=True)
        manifest.write_text(json.dumps({'root': str(owner), 'entries': []}))
        result = self.run_bootstrap('--checkout', self.base / 'other', '--dry-run')
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.invocation()[:2], ['--root', str(owner)])
        self.assertFalse((self.base / 'other').exists())
        self.assertEqual(json.loads(manifest.read_text())['root'], str(owner))

    def test_explicit_use_existing_avoids_checkout_update(self):
        owner = self.clone_owner()
        (owner / 'user-settings').write_text('personal')
        result = self.run_bootstrap('--checkout', owner, '--use-existing', '--dry-run')
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertNotIn('--update-ref', self.invocation())
        self.assertEqual((owner / 'user-settings').read_text(), 'personal')

    def test_occupied_destination_is_not_replaced(self):
        self.checkout.parent.mkdir(parents=True)
        self.checkout.write_text('user data')
        result = self.run_bootstrap('--dry-run')
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(self.checkout.read_text(), 'user data')
        self.assertFalse(self.log.exists())

    def test_symlink_destination_is_not_followed(self):
        self.checkout.parent.mkdir(parents=True)
        target = self.base / 'target'
        target.mkdir()
        self.checkout.symlink_to(target, target_is_directory=True)
        result = self.run_bootstrap('--dry-run')
        self.assertNotEqual(result.returncode, 0)
        self.assertTrue(self.checkout.is_symlink())
        self.assertFalse(list(target.iterdir()))

    def test_wrong_origin_is_refused_without_source_changes(self):
        owner = self.clone_owner()
        self.git('-C', owner, 'remote', 'set-url', 'origin', 'https://example.invalid/foreign.git')
        result = self.run_bootstrap('--checkout', owner, '--dry-run')
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('unexpected origin', result.stderr)
        self.assertFalse(self.log.exists())

    def test_root_refusal_is_before_transport_or_package_operations(self):
        env = dict(self.env, DF_BOOTSTRAP_TEST_UID='0')
        result = self.run_bootstrap('--dry-run', env=env)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('never root', result.stderr)
        self.assertFalse(self.checkout.exists())
        self.assertFalse(self.log.exists())

    def test_missing_build_prerequisites_dry_run_never_uses_sudo(self):
        tools = self.base / 'minimal-path'
        tools.mkdir()
        for name in ['bash', 'git', 'python3', 'stat']:
            (tools / name).symlink_to(shutil.which(name))
        env = dict(self.env, PATH=str(tools))
        result = self.run_bootstrap('--dry-run', env=env)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('dry-run will not install', result.stderr)
        self.assertFalse(self.checkout.exists())
        self.assertFalse(self.log.exists())

    def test_forwarded_internal_source_options_cannot_override_journal_owner(self):
        for option in ['--root', '--source-root', '--update-ref', '--root=/tmp/foreign']:
            with self.subTest(option=option):
                result = self.run_bootstrap('--dry-run', '--', option, '/tmp/foreign')
                self.assertNotEqual(result.returncode, 0)
                self.assertIn('managed by the bootstrap', result.stderr)
                self.assertFalse(self.checkout.exists())
                self.assertFalse(self.log.exists())

    def test_malformed_journal_fails_without_replacing_it(self):
        manifest = Path(self.env['XDG_STATE_HOME']) / 'desktop-foundation/manifest.json'
        manifest.parent.mkdir(parents=True)
        manifest.write_text('{broken')
        result = self.run_bootstrap('--dry-run')
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('existing deployment owner', result.stderr)
        self.assertEqual(manifest.read_text(), '{broken')
        self.assertFalse(self.checkout.exists())


class EntryPointTests(unittest.TestCase):
    def test_wrappers_share_one_engine_and_preserve_arguments(self):
        with tempfile.TemporaryDirectory(prefix='foundation-wrapper-test-') as directory:
            root = Path(directory)
            scripts = root / 'scripts'
            scripts.mkdir()
            for name in ['install', 'install-core', 'install-all', 'install-module', 'universal-install', 'bootstrap', 'paru-bootstrap']:
                shutil.copy2(ROOT / 'scripts' / name, scripts / name)
            (scripts / 'build-installer').write_text('#!/bin/bash\ntouch "$(dirname -- "$0")/built-marker"\n')
            (scripts / 'build-installer').chmod(0o755)
            binary = root / 'native/installer/target/release/foundation-installer'
            binary.parent.mkdir(parents=True)
            binary.write_text('#!/usr/bin/env python3\nimport json, sys\nprint(json.dumps(sys.argv[1:]))\n')
            binary.chmod(0o755)
            for name, options, expected in [
                ('install', ['--dry-run'], ['install', '--dry-run']),
                ('install-core', ['--dry-run'], ['install', '--mode', 'standard', '--dry-run']),
                ('install-all', ['--json'], ['install', '--mode', 'all', '--json']),
                ('install-module', ['geode', '--dry-run'], ['module', 'geode', '--dry-run']),
                ('universal-install', ['inspect', '--json'], ['inspect', '--json']),
                ('bootstrap', ['--dry-run'], ['install', '--packages-only', '--dry-run']),
                ('paru-bootstrap', ['--dry-run'], ['module', 'paru', '--dry-run']),
            ]:
                with self.subTest(name=name):
                    result = subprocess.run([str(scripts / name), *options], capture_output=True,
                                            text=True, check=True, timeout=10)
                    self.assertEqual(json.loads(result.stdout), ['--root', str(root), *expected])
                    self.assertTrue((scripts / 'built-marker').exists(), 'cached engines must still reconcile current source')

    def test_transport_is_https_only_outside_explicit_fixture_channel(self):
        source = BOOTSTRAP.read_text()
        self.assertIn('source_url=https://github.com/ppqalt/desktop-foundation.git', source)
        self.assertIn('http.sslVerify=true', source)
        self.assertIn('protocol.allow=never', source)
        self.assertIn('protocol.https.allow=always', source)
        self.assertIn('http.followRedirects=false', source)
        self.assertNotIn('curl |', source)


if __name__ == '__main__':
    unittest.main()

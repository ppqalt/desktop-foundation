"""Compatibility for the shared Rust installer and read-only legacy diagnostics.

All provisioning, planning and installation state belongs to foundation-installer.
These small readers remain for doctor until its diagnostic adapters are migrated.
"""
import json
import os
from pathlib import Path
import subprocess
import sys

from application_roles import ownership_conflicts

ROOT = Path(__file__).resolve().parent.parent


def read_json(path, limit=1024 * 1024):
    if not path.is_file() or path.stat().st_size > limit:
        raise ValueError('Expected a bounded regular JSON file: ' + str(path))
    with path.open('rb') as stream:
        data = stream.read(limit + 1)
    if len(data) > limit:
        raise ValueError('JSON file exceeds size limit: ' + str(path))
    return json.loads(data)


def app_modifications():
    """Read configured optional adapters; never provision or invoke them."""
    enabled = {}
    override = Path(os.environ.get('XDG_CONFIG_HOME', Path.home() / '.config')) / 'desktop-foundation/app-mods.json'
    for path in [ROOT / 'config/app-mods.json', override]:
        if path == override and not path.exists() and not path.is_symlink():
            continue
        entries = read_json(path, 16 * 1024)
        if not isinstance(entries, dict):
            raise ValueError('Application modifications must be a JSON object')
        for name, entry in entries.items():
            if (name not in {'spicetify', 'geode'} or not isinstance(entry, dict)
                    or set(entry) != {'enabled'} or type(entry['enabled']) is not bool):
                raise ValueError('Invalid application modification configuration')
            enabled[name] = entry['enabled']
    return [name for name in ['spicetify', 'geode'] if enabled.get(name, False)]


def deployment_conflicts():
    """Inspect existing ownership only; preserve journals and originals."""
    from deploy import STATE, owned
    path = STATE / 'manifest.json'
    try:
        if not path.exists() and not path.is_symlink():
            return ownership_conflicts()
        saved = read_json(path)
        if not isinstance(saved, dict) or not isinstance(saved.get('entries'), list):
            raise ValueError('Invalid deployment journal')
        if saved.get('root') != str(ROOT):
            return ['A different checkout owns deployment; use its recorded checkout or the universal installer owner-adoption plan']
        return [entry['path'] for entry in saved['entries'] if not owned(entry)] + ownership_conflicts()
    except (OSError, ValueError, KeyError, TypeError) as error:
        return ['Deployment ownership could not be inspected: ' + str(error)]


def main(argv=None):
    """Forward existing Python callers to the single installation engine."""
    arguments = list(sys.argv[1:] if argv is None else argv)
    return subprocess.run([str(ROOT / 'scripts/universal-install'), *arguments], check=False).returncode


def cli():
    try:
        return main()
    except (OSError, subprocess.SubprocessError) as error:
        print('Cannot start the shared Rust installer: ' + str(error), file=sys.stderr)
        return 1


if __name__ == '__main__':
    raise SystemExit(cli())

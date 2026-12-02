"""Activate AppArmor in existing Limine entries without replacing boot images."""
import fcntl
import json
import os
from pathlib import Path
import re
import stat

from boot_integration import atomic, command, optional, protected, safe_parents

DEFAULTS = Path('/etc/default/limine')
BLI = Path('/sys/firmware/efi/efivars')
BLI_GUID = '4a67b082-0a4c-41cf-b6c7-440b29bb8c4f'
ENTRY_TOOL = '/usr/bin/limine-entry-tool'
ENROLL = '/usr/bin/limine-enroll-config'
BOOT_LOCK = Path('/run/lock/boot-partition.lock')
BEGIN = '# BEGIN Desktop Foundation AppArmor'
END = '# END Desktop Foundation AppArmor'
ENTRY = re.compile(r'^\s*(/+)[^/\s]')
CMDLINE = re.compile(r'^\s*cmdline:[ \t]*')
KEY = r'[a-zA-Z0-9._+@-]+'
# Keep quotes, spacing within arguments, and the original spelling of values.
TOKEN = re.compile(r"""(?:[^\s"']|"[^"]*"|'[^']*')+""")


def tokens(line):
    words = TOKEN.findall(line)
    if TOKEN.sub('', line).strip():
        raise ValueError('Unbalanced quoting in Limine kernel arguments')
    return words


def enable(line, kernel_lsms):
    words = tokens(line)
    if sum(word.startswith('root=') and word != 'root=' for word in words) != 1:
        raise ValueError('Limine command line must contain one unambiguous root= parameter')
    if any('snapshot' in word for word in words if word.startswith(('root=', 'rootflags='))):
        raise ValueError('Boot the normal root before configuring AppArmor')
    if '--' in words:
        raise ValueError('Custom init arguments require review before activating AppArmor')
    policy = [word for word in words if word.startswith(('lsm=', 'apparmor=', 'security='))]
    if any(word.startswith('apparmor=') and word != 'apparmor=1' for word in policy) or any(
            word.startswith('security=') and word != 'security=apparmor' for word in policy):
        raise ValueError('Existing kernel security policy conflicts with AppArmor activation')
    lists = [word[4:] for word in policy if word.startswith('lsm=')]
    if len(lists) > 1:
        raise ValueError('Ambiguous Limine LSM policy')
    lsms = (lists[0] if lists else kernel_lsms).split(',')
    if not all(re.fullmatch(r'[a-z0-9_]+', name) for name in lsms) or any(
            name in ('selinux', 'smack', 'tomoyo') for name in lsms):
        raise ValueError('Existing Limine LSM policy requires review')
    if 'apparmor' not in lsms:
        lsms.insert(lsms.index('bpf') if 'bpf' in lsms else len(lsms), 'apparmor')
    result = line
    setting = 'lsm=' + ','.join(lsms)
    if lists:
        result = TOKEN.sub(lambda match: setting if match[0] == 'lsm=' + lists[0] else match[0], result)
    else:
        result += ' ' + setting
    if 'apparmor=1' not in policy:
        result += ' apparmor=1'
    return result


def machine_ids(lines):
    return {machine for line in lines if line.lstrip().startswith('comment:')
            for machine in re.findall(r'(?<!\S)machine-id=([a-f0-9]{32})(?!\S)', line)}


def entries(lines, machine, kernels):
    headings = [(i, len(match[1])) for i, line in enumerate(lines) if (match := ENTRY.match(line))]
    owners = {
        i: machine_ids(lines[start + 1:headings[i + 1][0] if i + 1 < len(headings) else len(lines)])
        for i, (start, depth) in enumerate(headings) if depth == 1
    }
    hosts = [i for i, ids in owners.items() if ids == {machine}]
    # CachyOS Calamares writes the ownership comment immediately above its
    # first OS heading. That header applies only to the initial untagged group.
    if not hosts and owners.get(0) == set() and machine_ids(lines[:headings[0][0]]) == {machine}:
        hosts = [0]
    if len(hosts) != 1:
        raise ValueError('Cannot identify the installed OS menu in Limine')
    found = {}
    for i in range(hosts[0] + 1, len(headings)):
        start, depth = headings[i]
        if depth == 1:
            break
        if depth != 2:
            continue  # Snapshot and other nested recovery entries belong to their native tools.
        end = headings[i + 1][0] if i + 1 < len(headings) else len(lines)
        options = [line.strip() for line in lines[start + 1:end]]
        ids = [line.removeprefix('comment: kernel-id=') for line in options if
               line.startswith('comment: kernel-id=')]
        if len(ids) != 1 or ids[0].removesuffix('-fallback') not in kernels:
            continue
        name = ids[0]
        cmdlines = [index for index in range(start + 1, end) if
                    CMDLINE.match(lines[index])]
        if ('protocol: linux' not in options or len(cmdlines) != 1 or name in found
                or not any(line.startswith('module_path:') for line in options)):
            raise ValueError(f'Limine entry {name} has no unambiguous Linux initramfs and command line')
        found[name] = cmdlines[0]
    return found


def native_cmdline(name):
    result = command(ENTRY_TOOL, '--get-cmdline', name, '--quiet')
    line = result.stdout.strip()
    if not line or '\n' in line:
        raise ValueError(f'Limine did not return a command line for {name}')
    return line


def source_options(line):
    # Limine extracts initrd= into module_path entries. Keep it in the source;
    # all existing module_path entries are passed through byte for byte.
    return list(dict.fromkeys(word for word in tokens(line) if not word.startswith('initrd=')))


def root_options(line):
    return [word for word in tokens(line) if word in ('ro', 'rw') or word.startswith((
        'root=', 'rootflags=', 'rootfstype=', 'cryptdevice=', 'cryptkey=', 'rd.luks.',
        'luks.', 'rd.dm.', 'rd.lvm.', 'rd.md.'))]


def plan_install(menu, machine, lsms, running, running_cmdline):
    lines = menu.splitlines(keepends=True)
    found = entries(lines, machine, lsms)
    if running not in found:
        raise ValueError('The running kernel has no managed Linux entry on the mounted Limine ESP')
    originals, replacements, overrides = {}, {}, {}
    for name, index in found.items():
        prefix = CMDLINE.match(lines[index])[0]
        line = lines[index][len(prefix):].rstrip('\r\n')
        if name == running and root_options(line) != root_options(running_cmdline):
            raise ValueError('The Limine entry differs from the running root or encryption options')
        native = native_cmdline(name)
        if source_options(native) != tokens(line):
            raise ValueError(f'Limine source options for {name} differ from the installed entry; boot files preserved')
        kernel_lsms = lsms[name.removesuffix('-fallback')]
        updated = enable(line, kernel_lsms)
        configured = enable(native, kernel_lsms)
        if configured == native:
            continue
        if not re.fullmatch(KEY, name) or '+=' in configured or '\r' in configured:
            raise ValueError(f'Unsupported Limine command-line encoding for {name}')
        originals[name], replacements[name], overrides[name] = line, updated, configured
        lines[index] = prefix + updated + lines[index][len(prefix) + len(line):]
    block = '\n' + BEGIN + '\n' + ''.join(
        f'KERNEL_CMDLINE[{name}]="{value}"\n' for name, value in overrides.items()) + END + '\n'
    return ''.join(lines), block, originals, replacements, overrides


def plan_restore(menu, machine, originals, replacements):
    lines = menu.splitlines(keepends=True)
    found = entries(lines, machine, {name.removesuffix('-fallback') for name in originals})
    for name, index in found.items():
        if name not in originals:
            continue
        prefix = CMDLINE.match(lines[index])[0]
        line = lines[index][len(prefix):].rstrip('\r\n')
        if tokens(line) == tokens(originals[name]):
            continue
        if tokens(line) != tokens(replacements[name]):
            raise ValueError(f'AppArmor arguments for {name} changed outside Desktop Foundation')
        lines[index] = prefix + originals[name] + lines[index][len(prefix) + len(line):]
    return ''.join(lines)


def loader_value(name):
    try:
        # The boot loader interface exposes the active loader even when the ESP
        # is root-only and bootctl status exits nonzero while listing entries.
        return (BLI / (name + '-' + BLI_GUID)).read_bytes()[4:].decode('utf-16-le').rstrip('\0')
    except (OSError, UnicodeError):
        return ''


def running_loader():
    return loader_value('LoaderInfo')


def installation_plan(menu, machine, lsms):
    modules = Path('/usr/lib/modules')
    selected = loader_value('LoaderEntrySelected')
    names = lsms.keys() | {name + '-fallback' for name in lsms}
    matching = [name for name in names if selected == name or selected.endswith('.' + name)]
    # The initial package transaction may remove the module metadata for the
    # running release. In that case the active Limine entry still identifies it.
    if len(matching) == 1:
        running = matching[0]
    else:
        running = (modules / os.uname().release / 'pkgbase').read_text().strip()
    running_cmdline = Path('/proc/cmdline').read_text().strip()
    return plan_install(menu, machine, lsms, running, running_cmdline)


def machine_id():
    machine = Path('/etc/machine-id').read_text().strip()
    if not re.fullmatch('[a-f0-9]{32}', machine):
        raise RuntimeError('Invalid machine identity for Limine')
    return machine


def settings():
    files = [*sorted(Path('/usr/share/limine-entry-tool.d').glob('*.conf')),
             Path('/etc/limine-entry-tool.conf'),
             *sorted(Path('/etc/limine-entry-tool.d').glob('*.conf')), DEFAULTS]
    result = {}
    for path in files:
        if path.is_file():
            for line in path.read_text().splitlines():
                match = re.fullmatch(r'\s*(ESP_PATH|ENABLE_ENROLL_LIMINE_CONFIG)\s*=\s*(.*?)\s*', line)
                if match:
                    result[match[1]] = match[2].removeprefix('"').removesuffix('"')
    return result


def discover():
    if not Path(ENTRY_TOOL).is_file():
        raise RuntimeError('Limine activation requires the installed Limine entry tool')
    path = optional('/usr/bin/bootctl', '--print-esp-path')
    config = settings()
    if not path or not Path(path).is_absolute() or config.get('ESP_PATH', path) != path:
        raise RuntimeError('Cannot identify the mounted Limine ESP')
    mount = optional('/usr/bin/findmnt', '-rn', '--mountpoint', path, '-o', 'FSTYPE,UUID,PARTUUID') or ''
    fields = mount.split()
    if len(fields) not in (2, 3) or fields[0] != 'vfat':
        raise RuntimeError('Mount the installed Limine ESP before AppArmor setup')
    active_partition = loader_value('LoaderDevicePartUUID').lower()
    partition = fields[2].lower() if len(fields) == 3 else ''
    if active_partition and active_partition != partition:
        raise RuntimeError('Mounted ESP differs from the partition that started Limine')
    uuid = fields[1]
    if not re.fullmatch('[a-fA-F0-9-]+', uuid):
        raise RuntimeError('Cannot identify the mounted Limine filesystem')
    enroll = config.get('ENABLE_ENROLL_LIMINE_CONFIG') == 'yes'
    if enroll and not Path(ENROLL).is_file():
        raise RuntimeError('Limine config enrollment is enabled but its native helper is missing')
    return Path(path) / 'limine.conf', partition or uuid, enroll


def read_config(path, absent=False, limit=4 * 1024 * 1024):
    if absent and not path.exists() and not path.is_symlink():
        return None
    info = protected(path)
    if not stat.S_ISREG(info.st_mode) or info.st_size > limit:
        raise RuntimeError(f'Invalid boot configuration file: {path}')
    return path.read_bytes().decode('utf-8')


def publish(path, content):
    if read_config(path, absent=True) == content:
        return
    if content is None:
        path.unlink()
    else:
        mode = stat.S_IMODE(path.stat().st_mode) if path.exists() else 0o644
        atomic(path, content, mode)


def read_journal(journal, identity):
    safe_parents(journal)
    saved = read_config(journal, absent=True, limit=32 * 1024 * 1024)
    record = json.loads(saved) if saved is not None else {}
    if record and (record['identity'] != identity or record['version'] != 1):
        raise RuntimeError('Limine journal belongs to a different boot partition or version')
    return record


def check_pending(pending, menu):
    for path, old, new in zip((DEFAULTS, menu), pending['before'], pending['after'], strict=True):
        if read_config(path, absent=path == DEFAULTS) not in (old, new):
            raise ValueError(f'Boot configuration changed since the pending operation: {path}')


def check(state, lsms):
    menu, uuid, _ = discover()
    if os.geteuid() == 0:
        machine = machine_id()
        record = read_journal(state / 'limine.json', [str(menu), machine, uuid])
        if 'pending' in record:
            check_pending(record['pending'], menu)
        else:
            installation_plan(read_config(menu), machine, lsms)


def finish(journal, pending, menu, enroll):
    paths = (DEFAULTS, menu)
    before, after = pending['before'], pending['after']
    check_pending(pending, menu)
    try:
        publish(DEFAULTS, after[0])
        for name, expected in pending['verify'].items():
            if tokens(native_cmdline(name)) != tokens(expected):
                raise ValueError(f'Limine did not retain the complete command line for {name}')
        publish(menu, after[1])
        if read_config(menu) != after[1]:
            raise RuntimeError('Limine boot menu failed readback')
        if enroll:
            command(ENROLL, timeout=120)
    except Exception:
        for path, original in zip(paths, before, strict=True):
            publish(path, original)
        if enroll:
            command(ENROLL, timeout=120)
        raise
    if pending['keep'] is None:
        journal.unlink()
    else:
        atomic(journal, json.dumps(pending['keep']) + '\n')


def manage(action, state, lsms):
    menu, uuid, enroll = discover()
    machine = machine_id()
    safe_parents(state / 'limine.json')
    state.mkdir(parents=True, exist_ok=True, mode=0o700)
    protected(state, True)
    journal = state / 'limine.json'
    with os.fdopen(os.open(BOOT_LOCK, os.O_CREAT | os.O_RDWR | os.O_NOFOLLOW, 0o600), 'r+') as lock:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        identity = [str(menu), machine, uuid]
        record = read_journal(journal, identity)
        if 'pending' in record:
            pending = record['pending']
            finish(journal, pending, menu, enroll)
            if pending['action'] == action:
                return
            record = pending['keep'] or {}
        defaults, current = read_config(DEFAULTS, absent=True), read_config(menu)
        if action == 'install':
            if record and (defaults or '').count(record['block']) != 1:
                raise ValueError('The owned Limine AppArmor block was edited outside Desktop Foundation')
            updated, block, originals, replacements, overrides = installation_plan(current, machine, lsms)
            if not overrides:
                return
            if BEGIN in (defaults or ''):
                raise ValueError('Existing Limine AppArmor settings conflict with the new activation plan')
            keep = {'version': 1, 'identity': identity, 'block': block, 'originals': originals,
                    'replacements': replacements, 'had_defaults': defaults is not None, 'original_menu': current}
            changed_defaults, verify = (defaults or '') + block, overrides
        else:
            if not record:
                return
            if (defaults or '').count(record['block']) != 1:
                raise ValueError('The owned Limine AppArmor block was edited outside Desktop Foundation')
            updated = plan_restore(current, machine, record['originals'], record['replacements'])
            changed_defaults = defaults.replace(record['block'], '', 1)
            if not changed_defaults and not record['had_defaults']:
                changed_defaults = None
            keep, verify = None, {}
        pending = {'action': action, 'before': [defaults, current], 'after': [changed_defaults, updated],
                   'verify': verify, 'keep': keep}
        atomic(journal, json.dumps({'version': 1, 'identity': identity, 'pending': pending}) + '\n')
        finish(journal, pending, menu, enroll)

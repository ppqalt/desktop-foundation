"""Protected file writes and bounded commands for Limine configuration."""
import os
from pathlib import Path
import stat
import subprocess
import tempfile

LIMIT = 8 * 1024 * 1024


def command(*args, required=True, interactive=False, timeout=30, input=None):
    # No shell, caller-supplied executable, inherited loader path or sudo inside
    # the helper. Package/authentication prompts keep the user's terminal.
    env = {'PATH': '/usr/bin:/bin', 'LC_ALL': 'C.UTF-8', 'HOME': '/root' if os.geteuid() == 0 else str(Path.home())}
    result = subprocess.run(list(args), input=input, text=True, env=env,
                            capture_output=not interactive,
                            timeout=None if interactive else timeout)
    if not interactive and len(result.stdout) + len(result.stderr) > LIMIT:
        raise RuntimeError('Command output exceeds bound: ' + args[0])
    if required and result.returncode:
        detail = '' if interactive else (result.stderr or result.stdout).strip()[-1500:]
        raise RuntimeError(f'{args[0]} failed ({result.returncode}): {detail}')
    return result


def optional(*args):
    try:
        r = command(*args, required=False)
        return r.stdout.strip() if r.returncode == 0 else None
    except (OSError, subprocess.TimeoutExpired):
        return None



def protected(path, directory=False):
    p = Path(path)
    info = p.lstat()
    if info.st_uid != 0 or info.st_mode & 0o022 or stat.S_ISLNK(info.st_mode):
        raise RuntimeError('Expected protected root-owned path: ' + str(p))
    if directory and not stat.S_ISDIR(info.st_mode):
        raise RuntimeError('Expected directory: ' + str(p))
    return info


def safe_parents(path):
    for parent in reversed(Path(path).parents):
        if parent.exists():
            protected(parent, True)


def atomic(path, data, mode=0o600):
    p = Path(path)
    safe_parents(p)
    if p.exists() or p.is_symlink():
        protected(p)
    p.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
    safe_parents(p)
    fd, tmp = tempfile.mkstemp(prefix='.' + p.name, dir=p.parent)
    try:
        with os.fdopen(fd, 'wb') as stream:
            stream.write(data if isinstance(data, bytes) else data.encode())
            os.fchmod(stream.fileno(), mode)
            stream.flush()
            os.fsync(stream.fileno())
        os.replace(tmp, p)
        fd = os.open(p.parent, os.O_RDONLY | os.O_DIRECTORY)
        try:
            os.fsync(fd)
        finally:
            os.close(fd)
    finally:
        if os.path.exists(tmp):
            os.unlink(tmp)

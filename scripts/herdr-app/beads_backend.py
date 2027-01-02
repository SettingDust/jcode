"""Temporarily serve a local embedded Beads store. The caller owns the Windows job."""
import contextlib
import json
import os
from pathlib import Path
import re
import socket
import subprocess
import tempfile
import time

HOST = '127.0.0.1'


def _atomic(path, data):
    with tempfile.NamedTemporaryFile(dir=path.parent, delete=False) as out:
        tmp = Path(out.name)
        out.write(data)
        out.flush()
        os.fsync(out.fileno())
    try:
        tmp.replace(path)
    finally:
        tmp.unlink(missing_ok=True)


@contextlib.contextmanager
def _exclusive(path):
    with path.open('a+b') as f:
        f.seek(0)
        if os.name == 'nt':
            import msvcrt
            msvcrt.locking(f.fileno(), msvcrt.LK_NBLCK, 1)
        else:
            import fcntl
            fcntl.flock(f, fcntl.LOCK_EX | fcntl.LOCK_NB)
        yield


def _free(port):
    if type(port) is not int or not 1024 <= port <= 65535:
        raise ValueError('Expected a fixed unprivileged SQL port')
    with socket.socket() as sock:
        if os.name == 'nt':
            sock.setsockopt(socket.SOL_SOCKET, socket.SO_EXCLUSIVEADDRUSE, 1)
        sock.bind((HOST, port))


def _metadata(original):
    meta = json.loads(original)
    if (meta.get('backend') != 'dolt' or meta.get('database') != 'dolt'
            or meta.get('dolt_mode') != 'embedded'
            or not re.fullmatch(r'[A-Za-z0-9_-]+', meta.get('dolt_database', ''))
            or meta.get('dolt_server_host', HOST) != HOST
            or any(k.startswith('dolt_server_') and k != 'dolt_server_host' for k in meta)):
        raise ValueError('Expected local embedded Dolt metadata')
    meta.update(dolt_mode='server', dolt_server_host=HOST)
    return (json.dumps(meta, indent=2) + '\n').encode()


def _restore(root):
    journal = root / 'herdr-recovery.lock'
    if not journal.exists():
        return
    state = json.loads(journal.read_bytes())
    original = state['embedded'].encode()
    active = _metadata(original)
    meta, marker = root / 'metadata.json', root / 'dolt-server.port'
    current = meta.read_bytes()
    port = state['port']
    _free(port)
    if current not in (original, active) or (marker.exists() and marker.read_bytes().strip() != str(port).encode()):
        raise RuntimeError('Beads configuration changed externally, keeping recovery journal')
    if current == active:
        _atomic(meta, original)
    marker.unlink(missing_ok=True)
    journal.unlink()


def _snapshot(repo):
    result = subprocess.run(['bd', 'list', '--all', '--limit', '0', '--json'], cwd=repo,
                            env={**os.environ, 'BEADS_DOLT_AUTO_START': 'false'},
                            stdin=subprocess.DEVNULL, capture_output=True, timeout=60)
    if result.returncode:
        raise RuntimeError(result.stderr.decode(errors='replace')[-1000:])
    rows = json.loads(result.stdout)
    return {row['id']: row for row in rows}


def _ready(process, data, port):
    deadline = time.monotonic() + 15
    while time.monotonic() < deadline:
        if process.poll() is not None:
            raise RuntimeError(f'Dolt exited during startup ({process.returncode})')
        try:
            info = (data / '.dolt/sql-server.info').read_bytes()
            if info.startswith(f'{process.pid}:{port}:'.encode()):
                with socket.create_connection((HOST, port), timeout=.5) as conn:
                    if conn.recv(5, socket.MSG_PEEK)[4:] == b'\x0a':
                        return
        except OSError:
            pass
        time.sleep(.1)
    raise TimeoutError('No matching local Dolt SQL listener')


@contextlib.contextmanager
def server(repo: Path, dolt: Path, port: int):
    """Yield the owned SQL process after comparing all issues in both modes."""
    repo = Path(repo).resolve(strict=True)
    dolt = Path(dolt).resolve(strict=True)
    root = repo / '.beads'
    data = root / 'embeddeddolt'
    meta, marker = root / 'metadata.json', root / 'dolt-server.port'
    journal = root / 'herdr-recovery.lock'
    if any(p.resolve() != p for p in (root, data, meta, marker, journal)) or (root / 'redirect').exists():
        raise ValueError('Redirected Beads store')
    if any(k.startswith('BEADS_DOLT_') and k != 'BEADS_DOLT_AUTO_START'
           or k in ('BEADS_DIR', 'BEADS_DB') for k in os.environ):
        raise ValueError('Remove Beads database overrides before switching')
    with _exclusive(root / 'herdr-backend.lock'), tempfile.TemporaryDirectory() as work:
        _free(port)
        _restore(root)
        original = meta.read_bytes()
        active = _metadata(original)
        database = data / json.loads(original)['dolt_database'] / '.dolt'
        if (database.resolve() != database or not (database / 'noms/manifest').is_file()
                or marker.exists() or (root / 'dolt-server.pid').exists()
                or any(p != database for p in data.glob('*/.dolt'))):
            raise RuntimeError('Missing, shared or busy Dolt store')
        for path in (root / 'config.yaml', data / 'config.yaml'):
            if path.exists():
                for line in path.read_text(encoding='utf-8').splitlines():
                    value = line.split('#')[0].strip()
                    if path.parent == data:
                        if value and value not in ('listener:', 'host: ' + HOST, f'port: {port}'):
                            raise ValueError('Unexpected Dolt listener configuration')
                    elif re.search(r'dolt|server.host|server.port|^db:', value, re.I):
                        raise ValueError('Unexpected Beads database configuration')
        if json.loads((database / 'repo_state.json').read_bytes()).get('remotes'):
            raise ValueError('Remote Dolt repository')
        with _exclusive(database / 'noms/LOCK'):
            pass  # Release before opening the same store through bd.
        before = _snapshot(repo)
        if meta.read_bytes() != original or marker.exists():
            raise RuntimeError('Beads changed during startup')
        files = Path(work) / 'files'
        files.mkdir()
        config = Path(work) / 'server.yaml'
        config.write_text(json.dumps({
            'listener': {'host': HOST, 'port': port},
            'system_variables': {'secure_file_priv': str(files)},
        }), encoding='utf-8')
        process = subprocess.Popen([str(dolt), 'sql-server', '--config', str(config)],
                                   cwd=data, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                                   stderr=subprocess.DEVNULL, creationflags=getattr(subprocess, 'CREATE_NO_WINDOW', 0))
        try:
            _ready(process, data, port)
            if meta.read_bytes() != original or marker.exists():
                raise RuntimeError('Beads changed during Dolt startup')
            _atomic(journal, json.dumps(dict(embedded=original.decode(), port=port)).encode())
            _atomic(marker, f'{port}\n'.encode())
            _atomic(meta, active)
            if _snapshot(repo) != before or process.poll() is not None:
                raise RuntimeError('Dolt issue verification failed')
            yield process
        finally:
            if process.poll() is None:
                process.terminate()
                try:
                    process.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait(timeout=5)
            _restore(root)

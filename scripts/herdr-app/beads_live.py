"""Jcode shared stdio MCP service for one explicitly enrolled local Beads project."""

import argparse
import contextlib
import http.client
import json
import os
from pathlib import Path
import secrets
import socket
import subprocess
import sys
import tempfile
import threading
import time
from urllib.parse import urlencode

HOST = "127.0.0.1"


def canonical(root):
    path = str(root).replace("\\", "/").rstrip("/")
    return path.lower() if path[1:2] == ":" else path


def key(root):
    value = 2166136261
    for byte in canonical(root).encode():
        value = (value ^ byte) * 16777619 & 0xFFFFFFFF
    return f"{value:08x}"


def atomic(path, data):
    with tempfile.NamedTemporaryFile(dir=path.parent, delete=False) as out:
        tmp = Path(out.name)
        try:
            out.write(
                json.dumps(data, ensure_ascii=False, separators=(",", ":")).encode()
            )
        finally:
            out.close()
    try:
        os.replace(tmp, path)
    finally:
        tmp.unlink(missing_ok=True)


def issues(get, limit=500):
    result, seen, cursors = [], set(), set()
    query = {"all": "true", "limit": limit}
    while True:
        page = get("issues?" + urlencode(query))
        if not isinstance(page.get("items"), list):
            raise ValueError("invalid issue list")
        for item in page["items"]:
            uid = item.get("id")
            if (
                not isinstance(uid, str)
                or not uid
                or uid in seen
                or not item.get("status")
            ):
                raise ValueError("inconsistent issue list")
            seen.add(uid)
            result.append(item)
        if page.get("has_more") is False:
            return result
        cursor = page.get("next_cursor")
        if not cursor or cursor in cursors or not page["items"]:
            raise ValueError("incomplete issue list")
        cursors.add(cursor)
        query["cursor"] = cursor


def verify(info, repo, project):
    if (
        canonical(info.get("beads_dir", "")) != canonical(repo / ".beads")
        or info.get("project_id") != project
        or info.get("dolt_mode") != "server"
    ):
        raise ValueError("different Beads project")


@contextlib.contextmanager
def api(args):
    with socket.socket() as sock:
        sock.bind((HOST, 0))
        port = sock.getsockname()[1]
    with tempfile.TemporaryDirectory(dir=args.cache) as tmp:
        auth = Path(tmp) / "token"
        token = secrets.token_hex(32)
        auth.write_text(token, encoding="ascii")
        proc = subprocess.Popen(
            [args.bd, "serve", "--addr", f"{HOST}:{port}", "--auth-token-file", auth],
            cwd=args.repo,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0),
        )

        def get(endpoint):
            if proc.poll() is not None:
                raise RuntimeError("bd serve exited")
            # Never follow redirects, consult system proxies or send credentials off loopback.
            conn = http.client.HTTPConnection(HOST, port, timeout=6)
            try:
                conn.request(
                    "GET",
                    "/v0/beads/" + endpoint,
                    headers={"Authorization": "Bearer " + token},
                )
                response = conn.getresponse()
                if response.status != 200:
                    raise OSError(f"Beads HTTP {response.status}")
                return json.load(response)
            finally:
                conn.close()

        try:
            yield proc, get
        finally:
            if proc.poll() is None:
                proc.terminate()
                try:
                    proc.wait(timeout=4)
                except subprocess.TimeoutExpired:
                    proc.kill()
                    proc.wait()


def watch(args, stop, status):
    from beads_backend import server

    snapshot = args.cache / (key(args.repo) + ".json")
    retry = 2
    while not stop.is_set():
        try:
            meta = json.loads((args.repo / ".beads/metadata.json").read_bytes())
            if not args.project or meta.get("project_id") != args.project:
                raise ValueError("project identity changed")
            status.update(state="starting")
            with server(args.repo, args.dolt, args.port) as sql:
                if stop.is_set():
                    return
                with api(args) as (proc, get):
                    deadline = time.monotonic() + 60
                    while not stop.is_set():
                        try:
                            verify(get("context"), args.repo, args.project)
                            get("ready?limit=1")
                            break
                        except OSError:
                            if time.monotonic() >= deadline:
                                raise
                            stop.wait(0.25)
                    failures = 0
                    while not stop.is_set():
                        if sql.poll() is not None:
                            raise RuntimeError("Dolt exited")
                        start = time.monotonic()
                        stamp = time.time_ns() // 1000000
                        try:
                            items = issues(get)
                            if stop.is_set():
                                return
                            if time.monotonic() - start > 12:
                                raise TimeoutError("snapshot too old")
                            atomic(
                                snapshot,
                                dict(
                                    version=1,
                                    root=canonical(args.repo),
                                    generated_ms=stamp,
                                    items=items,
                                ),
                            )
                        except (OSError, ValueError, http.client.HTTPException):
                            failures += 1
                            if failures >= 3:
                                raise
                            stop.wait(1)
                            continue
                        failures, retry = 0, 2
                        status.update(
                            state="ready",
                            count=len(items),
                            generated_ms=stamp,
                            read_ms=round((time.monotonic() - start) * 1000),
                            sql_pid=sql.pid,
                            http_pid=proc.pid,
                        )
                        stop.wait(3)
        except Exception as exc:
            status.clear()
            status.update(
                state="retrying", error=type(exc).__name__ + ": " + str(exc)[:240]
            )
            print("beads-live:", status["error"], file=sys.stderr, flush=True)
            stop.wait(retry)
            retry = min(60, retry * 2)


def job_guard():
    # Keep an unnamed Windows job alive until this supervisor exits. Neither
    # server survives a hard kill, including a forced MCP disconnect.
    if os.name != "nt":
        return
    import ctypes as c
    from ctypes import wintypes as w

    kernel = c.WinDLL("kernel32", use_last_error=True)
    kernel.CreateJobObjectW.restype = w.HANDLE
    job = w.HANDLE(kernel.CreateJobObjectW(None, None))
    # JOBOBJECT_EXTENDED_LIMIT_INFORMATION, BasicLimitInformation.LimitFlags
    buf = c.create_string_buffer(144 if c.sizeof(c.c_void_p) == 8 else 112)
    c.c_uint32.from_buffer(buf, 16).value = 0x2000
    if not (
        job
        and kernel.SetInformationJobObject(job, 9, buf, len(buf))
        and kernel.AssignProcessToJobObject(job, w.HANDLE(-1))
    ):
        raise c.WinError(c.get_last_error())


def supervisor(args):
    job_guard()
    for name in list(os.environ):
        if name.startswith(("BEADS_", "DOLT_", "GIT_")):
            del os.environ[name]
    os.environ.update(BEADS_NO_UPDATE_CHECK="1", GIT_TERMINAL_PROMPT="0")
    os.environ["PATH"] = str(args.bd.parent) + os.pathsep + os.environ["PATH"]
    args.cache.mkdir(mode=0o700, parents=True, exist_ok=True)
    stop, status = threading.Event(), {"state": "starting"}
    threading.Thread(target=lambda: (os.read(0, 1), stop.set()), daemon=True).start()

    def report():
        previous = None
        while not stop.is_set():
            if previous != status:
                previous = status.copy()
                try:
                    atomic(
                        state_path(args),
                        dict(previous, worker_pid=os.getpid(), project=args.project),
                    )
                except OSError:
                    previous = None
            stop.wait(0.25)

    threading.Thread(target=report, daemon=True).start()
    watch(args, stop, status)


def state_path(args):
    return args.cache / (key(args.repo) + ".state.json")


def service_status(args):
    try:
        data = json.loads(state_path(args).read_bytes())
        if data.get("project") == args.project:
            if (
                data.get("state") == "ready"
                and time.time() * 1000 - data["generated_ms"] > 15000
            ):
                return {"state": "stale"}
            return data
    except (ValueError, KeyError, OSError):
        pass
    return {"state": "starting"}


def elect(args, stop):
    # Shared stdio connections may defer for 24h. Session adapters elect one owner.
    from beads_backend import _exclusive

    args.cache.mkdir(mode=0o700, parents=True, exist_ok=True)
    lock = args.cache / (key(args.repo) + ".owner.lock")
    while not stop.is_set():
        try:
            with _exclusive(lock):
                state_path(args).unlink(missing_ok=True)
                with subprocess.Popen(
                    [
                        sys.executable,
                        "-I",
                        str(Path(__file__).resolve()),
                        *sys.argv[1:],
                        "--worker",
                    ],
                    stdin=subprocess.PIPE,
                    stdout=subprocess.DEVNULL,
                    creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0),
                ) as proc:
                    while not stop.wait(1) and proc.poll() is None:
                        pass
                    proc.stdin.close()
                    proc.wait()
        except OSError:
            pass
        stop.wait(2)


def mcp(args):
    stop = threading.Event()
    manager = threading.Thread(target=elect, args=(args, stop))
    manager.start()
    try:
        for line in sys.stdin.buffer:
            request = json.loads(line)
            if "id" not in request:
                continue
            method = request.get("method")
            params = request.get("params") or {}
            reply = {"jsonrpc": "2.0", "id": request["id"]}
            if method == "initialize":
                result = {
                    "protocolVersion": params.get("protocolVersion", "2024-11-05"),
                    "capabilities": {"tools": {}},
                    "serverInfo": {"name": "beads-live", "version": "1.0"},
                }
            elif method == "ping":
                result = {}
            elif method == "tools/list":
                result = {
                    "tools": [
                        {
                            "name": "beads_live_status",
                            "description": "Local Beads supervisor status and last snapshot timing",
                            "inputSchema": {
                                "type": "object",
                                "properties": {},
                                "additionalProperties": False,
                            },
                        }
                    ]
                }
            elif method == "tools/call" and params.get("name") == "beads_live_status":
                result = {
                    "content": [
                        {"type": "text", "text": json.dumps(service_status(args))}
                    ]
                }
            else:
                result = None
                reply["error"] = {"code": -32601, "message": "Method not found"}
            if result is not None:
                reply["result"] = result
            print(json.dumps(reply), flush=True)
    finally:
        stop.set()
        manager.join()


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    for arg in ("repo", "bd", "dolt", "cache"):
        parser.add_argument("--" + arg, required=True, type=Path)
    parser.add_argument("--project", required=True)
    parser.add_argument("--port", required=True, type=int)
    parser.add_argument("--worker", action="store_true")
    args = parser.parse_args()
    sys.path.insert(0, str(Path(__file__).resolve().parent))
    if args.worker:
        supervisor(args)
    else:
        mcp(args)

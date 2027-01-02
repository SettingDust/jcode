import json
import os
from pathlib import Path
import socket
import subprocess as sp
import sys
import tempfile
import time
import unittest
from unittest.mock import Mock

import beads_live as live


class TestLive(unittest.TestCase):
    def test_key_and_identity(self):
        self.assertEqual(live.key("E:\\Projects\\jcode\\"), "a069aa7d")
        info = dict(
            beads_dir="E:/Projects/jcode/.beads", project_id="one", dolt_mode="server"
        )
        live.verify(info, Path("E:/Projects/jcode"), "one")
        with self.assertRaises(ValueError):
            live.verify(info, Path("E:/Projects/jcode"), "two")
        with self.assertRaises(ValueError):
            live.verify(info, Path("E:/other"), "one")

    def test_pages(self):
        first = dict(
            items=[dict(id="parent", status="open")], has_more=True, next_cursor="a+b"
        )
        last = dict(
            items=[dict(id="child", status="closed", parent="parent")], has_more=False
        )
        get = Mock(side_effect=[first, last])
        self.assertEqual(live.issues(get), first["items"] + last["items"])
        self.assertIn("all=true", get.call_args.args[0])
        self.assertIn("cursor=a%2Bb", get.call_args.args[0])
        for bad in (
            [first, first],
            [dict(items=[], has_more=True)],
            [dict(items=[])],
            [dict(items=[{}])],
        ):
            with self.assertRaises(ValueError):
                live.issues(Mock(side_effect=bad))

    @unittest.skipUnless(
        os.getenv("HERDR_TEST_BD") and os.getenv("HERDR_TEST_DOLT"), "needs bd and dolt"
    )
    def test_service(self):
        with tempfile.TemporaryDirectory() as temp:
            repo = Path(temp) / "trial repo"
            repo.mkdir()
            env = {
                k: v
                for k, v in os.environ.items()
                if not k.startswith(("BEADS_", "BD_", "DOLT_", "GIT_", "XDG_"))
            }
            env.update(
                dict.fromkeys(
                    "HOME USERPROFILE APPDATA LOCALAPPDATA TMP TEMP".split(), temp
                )
            )
            env.update(
                GIT_AUTHOR_NAME="test",
                GIT_AUTHOR_EMAIL="t@example.invalid",
                GIT_COMMITTER_NAME="test",
                GIT_COMMITTER_EMAIL="t@example.invalid",
                BEADS_NO_UPDATE_CHECK="1",
            )
            bd = env["HERDR_TEST_BD"]

            def run(*cmd):
                return sp.check_output(
                    cmd, cwd=repo, env=env, timeout=150, stdin=sp.DEVNULL
                )

            run("git", "init", "-q")
            run(
                bd,
                "init",
                "--stealth",
                "--no-adopt",
                "--skip-hooks",
                "--skip-agents",
                "-p",
                "trial",
            )
            parent = json.loads(run(bd, "create", "Root", "--json"))["id"]
            meta = repo / ".beads/metadata.json"
            original = meta.read_bytes()
            with socket.socket() as sock:
                sock.bind((live.HOST, 0))
                port = sock.getsockname()[1]
            args = [
                sys.executable,
                "-I",
                live.__file__,
                "--repo",
                repo,
                "--bd",
                bd,
                "--dolt",
                env["HERDR_TEST_DOLT"],
                "--port",
                str(port),
                "--project",
                json.loads(original)["project_id"],
                "--cache",
                temp,
            ]
            snap = Path(temp) / (live.key(repo) + ".json")
            with sp.Popen(
                args, cwd=temp, env=env, stdin=sp.PIPE, stdout=sp.PIPE
            ) as proc:

                def request(method, params):
                    proc.stdin.write(
                        (
                            json.dumps(
                                dict(jsonrpc="2.0", id=1, method=method, params=params)
                            )
                            + "\n"
                        ).encode()
                    )
                    proc.stdin.flush()
                    return json.loads(proc.stdout.readline())["result"]

                def status():
                    return json.loads(
                        request("tools/call", dict(name="beads_live_status"))[
                            "content"
                        ][0]["text"]
                    )

                def ready(old=None):
                    until = time.monotonic() + 120
                    while time.monotonic() < until:
                        st = status()
                        if st["state"] == "ready" and st["http_pid"] != old:
                            return st
                        if st["state"] == "stopped":
                            self.fail(st)
                        time.sleep(0.5)
                    self.fail(st)

                try:
                    self.assertIn("capabilities", request("initialize", {}))
                    self.assertEqual(
                        request("tools/list", {})["tools"][0]["name"],
                        "beads_live_status",
                    )
                    first = ready()
                    self.assertEqual(first["count"], 1)
                    child = json.loads(
                        run(bd, "create", "Child", "--parent", parent, "--json")
                    )["id"]
                    run(bd, "close", child, "--reason", "checked", "--json")
                    for i in range(40):
                        items = {
                            r["id"]: r for r in json.loads(snap.read_bytes())["items"]
                        }
                        if items.get(child, {}).get("status") == "closed":
                            break
                        time.sleep(0.5)
                    self.assertEqual(items[child]["parent"], parent)
                    self.assertEqual(items[child]["close_reason"], "checked")
                    import signal

                    with sp.Popen(
                        args, cwd=temp, env=env, stdin=sp.PIPE, stdout=sp.PIPE
                    ) as second:
                        second.stdin.write(
                            b'{"id":1,"method":"tools/call","params":{"name":"beads_live_status"}}\n'
                        )
                        second.stdin.flush()
                        peer = json.loads(
                            json.loads(second.stdout.readline())["result"]["content"][
                                0
                            ]["text"]
                        )
                        self.assertEqual(first["sql_pid"], peer["sql_pid"])
                    os.kill(first["http_pid"], signal.SIGTERM)
                    restarted = ready(first["http_pid"])
                    self.assertEqual(restarted["count"], 2)
                    if os.name == "nt":
                        os.kill(restarted["worker_pid"], signal.SIGTERM)
                        self.assertEqual(ready(restarted["http_pid"])["count"], 2)
                finally:
                    proc.stdin.close()
                    self.assertEqual(proc.wait(timeout=100), 0)
            self.assertEqual(meta.read_bytes(), original)
            with socket.socket() as sock:
                self.assertNotEqual(sock.connect_ex((live.HOST, port)), 0)
            self.assertEqual(len(json.loads(run(bd, "list", "--json", "--all"))), 2)

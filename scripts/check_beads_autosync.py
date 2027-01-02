"""Run two real Jcode sessions against a local model fixture and a disposable bd database."""

from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import sys
import os
import threading
import subprocess
import tempfile
import pathlib
import json
import time

mode = "task"
calls = 0
restored = False


class TrialModel(BaseHTTPRequestHandler):
    def do_GET(self):
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.end_headers()
        self.wfile.write(b'{"data":[{"id":"trial"}]}')

    def do_POST(self):
        global calls, restored
        req = json.loads(self.rfile.read(int(self.headers["content-length"])))
        tools = [t.get("function", {}).get("name") for t in req.get("tools", [])]
        print("call", mode, calls, tools[:12], flush=True)
        if mode == "read" and "trial-final-352" in json.dumps(req["messages"]):
            restored = True
        act = {
            "title": "Verify project automation",
            "objective": "project-bd",
            "status": "completed",
            "events": [
                {
                    "kind": "result",
                    "title": "trial-final-352",
                    "verification": "cycle-ok",
                }
            ],
        }
        tc = {
            "index": 0,
            "id": "call_bd",
            "type": "function",
            "function": {
                "name": "timeline" if "timeline" in tools else "todo",
                "arguments": json.dumps(
                    {"intent": "record test result", "activity": act}
                ),
            },
        }
        send_tool = mode == "task" and calls == 0
        calls += 1
        delta = {"tool_calls": [tc]} if send_tool else {"content": "ok"}
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        for d, finish in [
            ({"role": "assistant"}, None),
            (delta, None),
            ({}, "tool_calls" if send_tool else "stop"),
        ]:
            chunk = {
                "id": "chatcmpl-trial",
                "object": "chat.completion.chunk",
                "created": int(time.time()),
                "model": "trial",
                "choices": [{"index": 0, "delta": d, "finish_reason": finish}],
            }
            self.wfile.write(("data: " + json.dumps(chunk) + "\n\n").encode())
        self.wfile.write(b"data: [DONE]\n\n")


if __name__ == "__main__":
    if len(sys.argv) != 2:
        raise SystemExit("usage: python scripts/check_beads_autosync.py path/to/jcode")
    binary = str(pathlib.Path(sys.argv[1]).resolve(strict=True))
    sessions = set()
    srv = ThreadingHTTPServer(("127.0.0.1", 0), TrialModel)
    threading.Thread(target=srv.serve_forever, daemon=True).start()
    with tempfile.TemporaryDirectory() as d:
        root = pathlib.Path(d) / "trial"
        root.mkdir()
        env = {
            k: v
            for k, v in os.environ.items()
            if k.upper()
            in [
                "PATH",
                "SYSTEMROOT",
                "WINDIR",
                "TEMP",
                "TMP",
                "PATHEXT",
                "COMSPEC",
                "SYSTEMDRIVE",
                "PROGRAMDATA",
                "USERNAME",
                "PROGRAMFILES",
                "PROCESSOR_ARCHITECTURE",
            ]
        }
        env.update(
            {
                k: d
                for k in [
                    "HOME",
                    "USERPROFILE",
                    "APPDATA",
                    "LOCALAPPDATA",
                    "JCODE_HOME",
                ]
            }
        )
        env.update(
            JCODE_NO_TELEMETRY="1",
            BEADS_NO_UPDATE_CHECK="1",
            GIT_TERMINAL_PROMPT="0",
            JCODE_RUN_MCP="0",
            JCODE_OPENAI_COMPAT_API_BASE="http://127.0.0.1:%s/v1" % srv.server_port,
            JCODE_OPENAI_COMPAT_API_KEY_NAME="BD_TRIAL_MODEL",
            BD_TRIAL_MODEL="local-test-only",
            JCODE_OPENAI_COMPAT_LOCAL_ENABLED="1",
            JCODE_OPENAI_COMPAT_DEFAULT_MODEL="trial",
            JCODE_NO_UPDATE_CHECK="1",
            BEADS_ACTOR="trial",
            GIT_AUTHOR_NAME="trial",
            GIT_AUTHOR_EMAIL="trial@example.invalid",
            GIT_COMMITTER_NAME="trial",
            GIT_COMMITTER_EMAIL="trial@example.invalid",
            NO_PROXY="127.0.0.1,localhost",
        )

        def run(*cmd):
            p = subprocess.run(cmd, cwd=root, env=env, capture_output=True, timeout=185)
            if p.returncode:
                raise RuntimeError(p.stderr.decode(errors="replace"))
            return p.stdout

        run("git", "init", "-q")
        for mode in ["task", "read"]:
            calls = 0
            record = json.loads(
                run(
                    binary,
                    "run",
                    "-p",
                    "openai-compatible",
                    "--model",
                    "trial",
                    "--json",
                    "--tools",
                    "timeline",
                    "check local tasks",
                )
            )
            sessions.add(record["session_id"])
            rows = json.loads(run("bd", "list", "--all", "--json"))
            assert (
                len(rows) == 1
                and rows[0]["status"] == "closed"
                and "trial-final-352" in rows[0]["close_reason"]
            )
        assert restored and len(sessions) == 2, (
            "missing project context in fresh session"
        )
        print("Verified automatic creation, closure and recovery in a second session.")

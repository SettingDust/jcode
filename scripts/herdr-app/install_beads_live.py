"""Enroll one local repository in Jcode's Windows Beads supervisor."""

import argparse
import json
from pathlib import Path
import shutil
import sys
import tempfile

from beads_backend import _metadata, _free
from beads_live import atomic


def install(repo, dolt, bd, port, home):
    repo = repo.resolve(strict=True)
    store = repo / ".beads"
    if (
        str(repo).startswith(("\\\\", "//"))
        or not (repo / ".git").is_dir()
        or store.resolve() != store
    ):
        raise ValueError("Expected the local main Git checkout")
    meta = json.loads(_metadata((store / "metadata.json").read_bytes()))
    if not meta.get("project_id"):
        raise ValueError("Missing project_id")
    _free(port)
    root = home / "beads-live"
    config = home / "mcp.json"
    original = config.read_bytes() if config.exists() else None
    settings = json.loads(original or b"{}")
    servers = settings.setdefault("mcpServers", {})
    name = "beads-live"
    command = dict(
        command=sys.executable,
        type="stdio",
        shared=False,
        args=[
            "-I",
            str(root / "beads_live.py"),
            "--repo",
            str(repo),
            "--project",
            meta["project_id"],
            "--dolt",
            str(root / "dolt.exe"),
            "--bd",
            str(bd.resolve(strict=True)),
            "--cache",
            str(root),
            "--port",
            str(port),
        ],
    )
    if name in servers and servers[name] != command:
        raise ValueError("Refusing to overwrite an existing beads-live configuration")
    servers[name] = command
    root.mkdir(mode=0o700, parents=True, exist_ok=True)
    if root.resolve() != root or config.resolve() != config:
        raise ValueError("Redirected installation path")
    with tempfile.TemporaryDirectory(dir=root) as work:
        for fname, src in [
            ("dolt.exe", dolt),
            ("beads_backend.py", Path(__file__).with_name("beads_backend.py")),
            ("beads_live.py", Path(__file__).with_name("beads_live.py")),
        ]:
            dst = Path(work) / fname
            shutil.copyfile(src, dst)
            dst.replace(root / fname)
    if (config.read_bytes() if config.exists() else None) != original:
        raise RuntimeError("MCP configuration changed while installing")
    atomic(config, settings)
    return command


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--repo", type=Path, required=True)
    parser.add_argument("--dolt", type=Path, required=True)
    parser.add_argument("--port", type=int, default=56619)
    opts = parser.parse_args()
    if sys.platform != "win32" or not shutil.which("bd.exe"):
        parser.error("Windows and bd.exe are required")
    print(
        json.dumps(
            install(
                opts.repo,
                opts.dolt,
                Path(shutil.which("bd.exe")),
                opts.port,
                Path.home() / ".jcode",
            )
        )
    )

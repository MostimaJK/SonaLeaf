"""Verify the running Windows package and stdio MCP without reading any meeting.

Usage: python Test-SonaLeaf-Running.py LocalBuild/SonaLeaf
Requires psutil and a running copy of this package. Uses only process metadata,
the portable CLI's doctor and mcp-config, and the MCP handshake and tools/list.
"""

import argparse
import json
import subprocess
from pathlib import Path

import psutil

READ_TOOLS = {
    "list_meetings",
    "list_folders",
    "get_meeting",
    "get_meeting_transcript",
    "get_recurring_meeting_history",
    "export_meeting",
}


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "package",
        type=Path,
        nargs="?",
        default=Path(__file__).resolve().parent / "LocalBuild" / "SonaLeaf",
    )
    root = parser.parse_args().package.resolve(strict=True)
    desktop = next(
        (
            p
            for p in psutil.process_iter(["name", "exe"])
            if p.info["name"] == "SonaLeaf.exe"
            and p.info["exe"]
            and Path(p.info["exe"]).resolve() == root / "SonaLeaf.exe"
        ),
        None,
    )
    require(desktop is not None, "This package is not running")
    exe = root / "SonaLeaf-CLI.exe"

    def cli(*args):
        return json.loads(
            subprocess.check_output([str(exe), *args], cwd=root.parent, timeout=15)
        )

    info = cli("--json", "doctor")["data"]
    require(
        info["ready"] and info["database"]["opened_read_only"],
        "Expected a ready, read-only CLI",
    )
    db = Path(info["database"]["path"]).resolve(strict=True)
    require(
        all(
            Path(info["runtime"][key]).resolve().is_relative_to(root)
            for key in ("temp", "cache", "model_cache")
        ),
        "Runtime paths escaped the package",
    )
    require(
        info["runtime"]["sqlite_temp_in_memory"], "SQLite scratch should be in memory"
    )

    def has_database(process):
        return any(
            Path(f.path).resolve() == db
            for f in process.open_files()
            if Path(f.path).name.lower() == db.name.lower()
        )

    require(has_database(desktop), "Desktop and CLI database paths differ")
    print(
        "PASS running desktop and CLI share a database; read-only doctor and local caches"
    )
    entry = cli("mcp-config")["mcpServers"]["sonaleaf"]
    require(
        Path(entry["command"]) == exe and entry["args"] == ["mcp"],
        "MCP command points to a different package",
    )
    requests = [
        {
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": {"name": "path-check", "version": "1"},
            },
        },
        {"method": "notifications/initialized", "params": {}},
        {"id": 2, "method": "tools/list", "params": {}},
    ]
    # A child thread reads only the two protocol responses so a broken MCP server
    # cannot leave the test blocked on readline forever.
    from queue import Queue
    from threading import Thread

    replies = Queue()
    with subprocess.Popen(
        [str(exe), "mcp"],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        text=True,
        encoding="utf8",
        cwd=root.parent,
    ) as child:

        def receive():
            for _ in range(2):
                replies.put(child.stdout.readline())

        try:
            Thread(target=receive, daemon=True).start()
            for request in requests:
                child.stdin.write(json.dumps({"jsonrpc": "2.0", **request}) + "\n")
                child.stdin.flush()
                if "id" in request:
                    result = json.loads(replies.get(timeout=15))
                    require(
                        result["id"] == request["id"] and "result" in result,
                        "Unexpected MCP response",
                    )
                    if request["id"] == 1:
                        require(
                            result["result"]["serverInfo"]["name"] == "sonaleaf",
                            "Unexpected MCP server",
                        )
                    else:
                        require(
                            {t["name"] for t in result["result"]["tools"]}
                            == READ_TOOLS,
                            "Unexpected MCP tools",
                        )
            server = psutil.Process(child.pid)
            require(has_database(server), "MCP and CLI database paths differ")
            require(
                not any(
                    s.status == psutil.CONN_LISTEN
                    for s in server.net_connections(kind="tcp")
                ),
                "Unexpected MCP listener",
            )
            print(
                "PASS stdio MCP shares database; six read tools; no TCP listener at inspection"
            )
        finally:
            child.stdin.close()
            try:
                child.wait(timeout=10)
            except subprocess.TimeoutExpired:
                child.kill()
                child.wait()
        require(child.returncode == 0, "MCP did not exit cleanly")
    print("PASS MCP exited cleanly; no meeting content requested")


if __name__ == "__main__":
    main()

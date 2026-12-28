"""Local CLI/stdio MCP contract test using the synthetic Mandarin Whisper run.
Run python -X utf8 Test-SonaLeaf-Agent.py after the Mandarin regression.
Only use an isolated database. Segment IDs, timestamps and name assignments
are fixtures, not measured recognition or real speaker identification.
"""

import argparse
import hashlib
import json
import platform
import queue
import re
import sqlite3
import subprocess
import tempfile
import threading
from contextlib import closing, contextmanager
from pathlib import Path

ROOT = Path(__file__).resolve().parent
BUILD = ROOT / "LocalBuild"
CLI = BUILD / "SonaLeaf" / "SonaLeaf-CLI.exe"
MEETING = "synthetic-zh"


def seed(db, fixture):
    if fixture:
        # Packaging checks CLI/MCP pagination without a speech model or previous run.
        lines = [("0", "请确认会议时间"), ("1", "周一上午十点"), ("0", "我来准备资料"),
                 ("1", "我会发送邀请"), ("0", "下周见")]
    else:
        log = (BUILD / "cn-isolated.log").read_text(encoding="utf-8-sig")
        assert "test result: ok. 2 passed" in log
        lines = re.findall(r"websocket ([01]): ([^\r\n]+)", log)
    assert len(lines) >= 4 and {c for c, _ in lines} == {"0", "1"}
    words = [
        dict(id=f"w{i}", text=text, start_ms=i * 1000, end_ms=i * 1000 + 900,
             channel=int(channel))
        for i, (channel, text) in enumerate(lines)
    ]
    hint = dict(type="user_speaker_assignment",
                word_id=next(w["id"] for w in words if w["channel"] == 1),
                value=dict(human_id="far", scope="speaker", channel=1, speaker_index=None))
    with closing(sqlite3.connect(db)) as con, con:
        for migration in sorted((ROOT / "crates/db-app/migrations").glob("*.sql")):
            con.executescript(migration.read_text(encoding="utf-8"))
        con.execute("INSERT INTO sessions(id,title,started_at) VALUES(?, '双轨测试', '2026-12-28')",
                    (MEETING,))
        con.execute("INSERT INTO humans(id,name) VALUES ('far','测试远端')")
        con.execute("INSERT INTO session_participants(id,session_id,human_id,display_name) "
                    "VALUES ('part',?,'far','测试远端')", (MEETING,))
        con.execute("INSERT INTO transcripts(id,session_id,started_at_ms,words_json,speaker_hints_json) "
                    "VALUES ('zh',?,0,?,?)", (MEETING, json.dumps(words), json.dumps([hint])))
        con.execute("INSERT INTO session_attachments(id,session_id,source_type,source_id,metadata_json) "
                    "VALUES (?,?,'session_audio','primary',?)",
                    ("session-audio:" + MEETING, MEETING, json.dumps(dict(transcript_status="complete"))))
    return words


@contextmanager
def connect(command):
    with subprocess.Popen([*command, "mcp", "--meeting", MEETING], stdin=subprocess.PIPE,
                          stdout=subprocess.PIPE, stderr=subprocess.PIPE, encoding="utf-8") as proc:
        lines = queue.Queue()
        def read_lines():
            for line in proc.stdout:
                lines.put(line)

        reader = threading.Thread(target=read_lines, daemon=True)
        reader.start()
        seq = 0

        def request(method, params, notification=False):
            nonlocal seq
            frame = dict(jsonrpc="2.0", method=method, params=params)
            if not notification:
                seq += 1
                frame["id"] = seq
            proc.stdin.write(json.dumps(frame) + "\n")
            proc.stdin.flush()
            if not notification:
                response = json.loads(lines.get(timeout=10))
                assert response["id"] == seq, response
                if "error" in response:
                    assert method == "tools/call" and response["error"]["code"] == -32602, response
                    return {"isError": True, "error": response["error"]}
                return response["result"]

        try:
            info = request("initialize", dict(protocolVersion="2025-06-18", capabilities={},
                                             clientInfo=dict(name="klein-zh-check", version="1")))
            assert info["serverInfo"]["name"] == "sonaleaf"
            request("notifications/initialized", {}, True)
            tools = request("tools/list", {})["tools"]
            assert {t["name"] for t in tools} == {"get_meeting", "get_meeting_transcript"}
            assert all(t["annotations"]["readOnlyHint"] for t in tools)

            def call(name, **args):
                return request("tools/call", dict(name=name, arguments=dict(meeting_id=MEETING, **args)))

            yield call
            proc.stdin.close()
            assert proc.wait(timeout=10) == 0
            reader.join(timeout=2)
            assert not reader.is_alive() and lines.empty()
        finally:
            if proc.poll() is None:
                proc.kill()
                proc.wait(timeout=5)


def verify_summary_access(db, command, cli, call):
    """Only the fixture writer mutates this isolated DB. The client stays read-only."""
    note = "手写备注保留，稍后核对原音。"
    first = "讨论明天的工作计划，提到上午十点。"
    second = "会议地点待回听确认。电脑音轨提到北京天气和公园散步。"
    insert = ("INSERT INTO session_documents(id,session_id,kind,body_format,body,title,sort_order)"
              " VALUES(?,?,?,?,?,?,?)")
    with closing(sqlite3.connect(db)) as con, con:
        con.execute(insert, (MEETING, MEETING, "note", "markdown", note, "笔记", 0))
        con.execute(insert, ("one", MEETING, "summary", "markdown", first, "摘要初稿", 1))

    def check_summaries(expected):
        before = db.read_bytes()
        data = call("get_meeting")["structuredContent"]
        assert data["id"] == MEETING and data["note"]["markdown"] == note
        assert [(d["id"], d["markdown"]) for d in data["summaries"]] == expected
        saved = cli("meetings", "note", MEETING, "--kind", "summary")["data"]
        assert saved == data["summaries"]
        export = cli("meetings", "export", MEETING, "--format", "json")["data"]
        assert export["summaries"] == saved
        assert export["note"] == data["note"]
        assert db.read_bytes() == before

    check_summaries([("one", first)])
    # A second independent document in the desktop's editor format.
    body = {"type": "doc", "content": [{"type": "paragraph", "content": [
        {"type": "text", "text": second}]}]}
    with closing(sqlite3.connect(db)) as con, con:
        con.execute(insert, ("two", MEETING, "summary", "prosemirror_json",
                             json.dumps(body, ensure_ascii=False), "复核摘要", 2))
    check_summaries([("one", first), ("two", second)])
    path = db.parent / "会议 纪要.md"
    export_cmd = [*command, "meetings", "export", MEETING, "--output", path]
    subprocess.run(export_cmd, check=True, capture_output=True, timeout=12)
    saved = path.read_text(encoding="utf8")
    assert all(s in saved for s in (note, first, second, "摘要初稿", "复核摘要"))
    with closing(sqlite3.connect(db)) as con, con:
        con.execute("UPDATE session_documents SET deleted_at='2026-12-28' WHERE id='one'")
    check_summaries([("two", second)])
    duplicate = subprocess.run(export_cmd, capture_output=True, timeout=12)
    assert duplicate.returncode and path.read_text(encoding="utf8") == saved
    subprocess.run([*export_cmd, "--force"], check=True, capture_output=True, timeout=12)
    final = path.read_text(encoding="utf8")
    assert note in final and second in final and first not in final
    print("PASS two summary documents, original note, soft deletion and explicit Markdown overwrite")
    with closing(sqlite3.connect(db)) as con, con:
        con.execute("UPDATE sessions SET locked=1")
    denied = call("get_meeting")
    assert denied.get("isError") and not any(s in str(denied) for s in (note, first, second))
    locked_export = db.parent / "locked.md"
    for args in [("note", MEETING, "--kind", "summary"), ("export", MEETING, "-o", locked_export)]:
        blocked = subprocess.run([*command, "meetings", *args], capture_output=True, timeout=12)
        assert blocked.returncode and not locked_export.exists()
        assert not any(s.encode() in blocked.stdout + blocked.stderr for s in (note, first, second))
    assert path.read_text(encoding="utf8") == final
    print("PASS lock blocks subsequent CLI/MCP summary reads and exports, prior export remains")


def verify(db, require_revision, fixture):
    original = seed(db, fixture)
    command = [str(CLI), "--db-path", str(db)]

    def cli(*args):
        return json.loads(subprocess.check_output([*command, "--json", *args], timeout=12))

    doctor = cli("doctor")
    assert doctor["data"]["ready"] and doctor["data"]["database"]["opened_read_only"]
    assert Path(doctor["data"]["database"]["path"]).samefile(db)
    with connect(command) as call:
        def collect(interrupt=None):
            result = []
            offset = 0
            revision = None
            while True:
                response = call("get_meeting_transcript", limit=2, offset=offset)
                if response.get("isError"):
                    assert "locked" in str(response).lower() or "not found" in str(response).lower(), response
                    assert not any(w["text"] in str(response) for w in original)
                    return "denied"
                page = response["structuredContent"]
                other = cli("meetings", "transcript", MEETING, "--limit", "2", "--offset", str(offset))
                assert other["command"] == "meetings.transcript" and other["schema_version"] == "1"
                assert page == {**other["data"], "pagination": other["pagination"]}
                if not page["progress"]["transcript_final"]:
                    return "unfinished"
                token = page.get("transcript_revision")
                if require_revision or token is not None:
                    assert token and re.fullmatch(r"[0-9a-f]{64}", token)
                if offset == 0:
                    revision = token
                elif token != revision:
                    return "changed"
                assert page["meeting_id"] == MEETING and 0 < len(page["words"]) <= 2
                result.extend(page["words"])
                offset = page["pagination"]["next_offset"]
                if offset is None:
                    break
                assert offset == len(result) < len(original)
                if interrupt:
                    with closing(sqlite3.connect(db)) as con, con:
                        con.execute(*interrupt)
            check = call("get_meeting_transcript", limit=1, offset=0)["structuredContent"]
            assert check["progress"]["transcript_final"]
            if check.get("transcript_revision") != revision:
                return "changed"
            return result

        change = "UPDATE session_attachments SET metadata_json=?"
        assert collect((change, (json.dumps(dict(transcript_status="processing")),))) == "unfinished"
        with closing(sqlite3.connect(db)) as con, con:
            con.execute(change, (json.dumps(dict(transcript_status="complete")),))
        assert collect(("UPDATE sessions SET locked=1", ())) == "denied"
        with closing(sqlite3.connect(db)) as con, con:
            con.execute("UPDATE sessions SET locked=0")
        print("PASS discarded partial result on unfinished transcript and mid-read lock")

        # A final transcript is still editable. Change an already-read and
        # a not-yet-read segment without changing count, IDs or completion.
        edited = [w.copy() for w in original]
        edited[0]["text"] = "更正开头"
        edited[-1]["text"] = "更正结尾"
        update = "UPDATE transcripts SET words_json=? WHERE id='zh'"
        mixed = collect((update, (json.dumps(edited),)))
        reread = collect()
        assert reread == [dict(w, transcript_id="zh") for w in edited] and mixed != reread
        if mixed == "changed":
            print("PASS transcript_revision detected edits between pages")
        else:
            assert not require_revision
            assert mixed[0]["text"] == original[0]["text"] and mixed[-1]["text"] == edited[-1]["text"]
            print("OBSERVED legacy mixed pages after edit, transcript_final stayed true")
            print("PASS legacy client detected changed content by re-reading all pages")
        with closing(sqlite3.connect(db)) as con, con:
            con.execute(update, (json.dumps(original),))

        before = db.read_bytes()
        result = collect()
        assert result == collect()
        assert result == [dict(w, transcript_id="zh") for w in original]
        export = cli("meetings", "export", MEETING, "--format", "json")["data"]
        assert export["progress"]["transcript_final"]
        assert export["transcripts"][0]["words"] == original
        assert export["transcripts"][0]["speaker_hints"][0]["value"]["human_id"] == "far"
        markdown = subprocess.check_output([*command, "meetings", "export", MEETING], timeout=12).decode()
        assert "测试远端" in markdown and all(w["text"] in markdown for w in result), markdown
        assert db.read_bytes() == before
        print(f"PASS CLI/MCP {len(result)} segments, {(len(result)+1)//2} pages, JSON and Markdown, unchanged DB")
        for w in result:
            print(f'[{w["transcript_id"]}/{w["id"]} channel={w["channel"]}] {w["text"]}')
        print(markdown.strip())
        verify_summary_access(db, command, cli, call)


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("Run without -O so all assertions execute")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--fixture", action="store_true", help="Use synthetic text for the portable package test")
    parser.add_argument("--require-revision", action="store_true")
    parser.add_argument("--cli", type=Path, default=CLI)
    args = parser.parse_args()
    CLI = args.cli.resolve(strict=True)
    print(platform.platform(), platform.python_version(), hashlib.sha256(CLI.read_bytes()).hexdigest())
    with tempfile.TemporaryDirectory(prefix="中文 分页 ", dir=BUILD) as folder:
        verify(Path(folder) / "library.sqlite", args.require_revision, args.fixture)
    print("PASS stdio server exited and temporary fixture removed")

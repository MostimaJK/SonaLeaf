"""Windows-only, optional integration test for a drive-letter change.

Temporarily map one unused drive letter to an isolated D: folder with subst.
Use packaged tools only. No GUI, real profile, recording or network needed.
Requires imageio-ffmpeg and the existing local synthetic Mandarin fixtures.
"""

import ctypes
import hashlib
import json
import os
import runpy
import shutil
import sqlite3
import subprocess
import tempfile
from contextlib import closing, contextmanager
from pathlib import Path

from imageio_ffmpeg import get_ffmpeg_exe

ROOT = Path(__file__).resolve().parent
BUILD = ROOT / "LocalBuild"
TOOLS = BUILD / "SonaLeaf"
AGENT = runpy.run_path(str(ROOT / "Test-SonaLeaf-Agent.py"))
MEETING = AGENT["MEETING"]
SUBST = Path(os.environ["SystemRoot"]) / "System32" / "subst.exe"
KERNEL = ctypes.WinDLL("kernel32", use_last_error=True)
KERNEL.QueryDosDeviceW.argtypes = [ctypes.c_wchar_p, ctypes.c_wchar_p, ctypes.c_uint32]
KERNEL.QueryDosDeviceW.restype = ctypes.c_uint32


def mapping(drive):
    buf = ctypes.create_unicode_buffer(32768)
    if KERNEL.QueryDosDeviceW(drive, buf, len(buf)):
        return buf.value
    code = ctypes.get_last_error()
    if code != 2:  # ERROR_FILE_NOT_FOUND
        raise ctypes.WinError(code)
    return None


@contextmanager
def temporary_letter(folder):
    drive = next((c + ":" for c in "ZYXWVUTSRQPONMLKJIHGFE" if mapping(c + ":") is None), None)
    if drive is None:
        raise RuntimeError("No free drive letter")
    expected = "\\??\\" + str(folder)
    subprocess.run([SUBST, drive, folder], check=True)
    try:
        if mapping(drive) != expected:
            raise RuntimeError("Unexpected Windows drive target")
        yield Path(drive + "\\")
    finally:
        # Never detach an existing or reassigned device.
        if mapping(drive) == expected:
            subprocess.run([SUBST, drive, "/D"], check=True)
        if mapping(drive) is not None:
            raise RuntimeError(f"Verify the temporary mapping at {drive}")
        print("PASS temporary drive letter released", drive)


def checked(cli, *args):
    return json.loads(subprocess.check_output([cli, *args], cwd=ROOT, timeout=15))


def inspect(folder, original, revision=None):
    cli = folder / "SonaLeaf-CLI.exe"
    info = checked(cli, "--json", "doctor")["data"]
    assert info["ready"] and info["database"]["opened_read_only"]
    db = folder / "本地 库" / "library.sqlite"
    assert Path(info["database"]["path"]).samefile(db)
    for key, rel in [("temp", "Runtime/Temp"), ("cache", "Runtime/Cache"),
                     ("model_cache", "Models/HuggingFace/hub")]:
        assert Path(info["runtime"][key]).resolve() == (folder / rel).resolve(), key
    audit = checked(cli, "--json", "verify-recordings")["data"]
    assert audit["verified"] == audit["catalogued"] == 1 and not audit["issues"]
    assert Path(audit["recordings"]).samefile(db.parent / "独立 录音")
    client = checked(cli, "mcp-config", "--meeting", MEETING)["mcpServers"]["sonaleaf"]
    assert Path(client["command"]).samefile(cli)
    assert client["args"] == ["mcp", "--meeting=" + MEETING]
    with AGENT["connect"]([client["command"]]) as call:
        page = call("get_meeting_transcript", limit=200)["structuredContent"]
        assert page["meeting_id"] == MEETING and page["progress"]["transcript_final"]
        assert page["words"] == [dict(w, transcript_id="zh") for w in original]
        if revision is not None:
            assert revision == page["transcript_revision"]
    print("PASS", folder.drive, "read-only CLI, model cache, MP3 integrity, generated scoped MCP and transcript")
    return page["transcript_revision"], client["command"]


def main():
    if not __debug__ or BUILD.drive.upper() == os.environ["SystemDrive"].upper():
        raise RuntimeError("Use assertions and a non-system drive")
    with tempfile.TemporaryDirectory(dir=BUILD / "Temp", prefix="便携迁移 ") as scratch:
        root = Path(scratch)
        folder = root / "SonaLeaf 测试"
        folder.mkdir()
        for name in ["SonaLeaf-CLI.exe", "vcruntime140.dll", "vcruntime140_1.dll", "msvcp140.dll", "msvcp140_1.dll"]:
            shutil.copyfile(TOOLS / name, folder / name)
        db = folder / "本地 库" / "library.sqlite"
        rec = db.parent / "独立 录音" / "sessions" / MEETING / "audio.mp3"
        rec.parent.mkdir(parents=True)
        for rel in ("Models/HuggingFace/hub", "Runtime/Temp", "Runtime/Cache"):
            (folder / rel).mkdir(parents=True)
        config = folder / "portable.toml"
        config.write_text('version=1\ndata_dir="本地 库"\nrecordings_dir="独立 录音"\n', encoding="utf8")
        original = AGENT["seed"](db)
        voices = BUILD / "Temp" / "中文 双轨验收"
        subprocess.run([get_ffmpeg_exe(), "-nostdin", "-v", "error", "-i", voices / "near.wav",
                        "-i", voices / "far.wav", "-filter_complex", "amerge=inputs=2",
                        "-ac", "2", "-codec:a", "libmp3lame", rec], check=True, timeout=15)
        digest = hashlib.sha256(rec.read_bytes()).hexdigest()
        with closing(sqlite3.connect(db)) as con, con:
            con.execute("UPDATE session_attachments SET filename='audio.mp3',size_bytes=?,sha256=?",
                        (rec.stat().st_size, digest))
        before = db.read_bytes()
        with temporary_letter(root) as letter:
            shifted = letter / folder.name
            rev, old_cmd = inspect(shifted, original)
            assert Path(old_cmd).drive == letter.drive
            old_target = (shifted / db.parent.name).as_posix()
        assert not Path(old_cmd).exists()
        inspect(folder, original, rev)
        # An absolute pointer to the detached drive must not silently open
        # a different local library or create a new one.
        config.write_text(f'version=1\ndata_dir="{old_target}"\nrecordings_dir="独立 录音"\n', encoding="utf8")
        result = subprocess.run([folder / "SonaLeaf-CLI.exe", "--json", "doctor"],
                                capture_output=True, timeout=15, cwd=ROOT)
        assert result.returncode and not (folder / "Data").exists()
        assert db.read_bytes() == before and hashlib.sha256(rec.read_bytes()).hexdigest() == digest
        print("PASS stale executable path invalid, stale absolute library refused, database and MP3 unchanged")
    print("PASS temporary test folder removed")


if __name__ == "__main__":
    main()

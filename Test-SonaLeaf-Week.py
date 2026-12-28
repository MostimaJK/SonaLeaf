"""Exercise the native Studio queries against synthetic in-memory data only."""
from pathlib import Path
import re
import sqlite3

root = Path(__file__).resolve().parent / "apps/desktop/src"
chart = (root / "workspace/layout/studio.rs").read_text(encoding="utf8")
week = re.search(r'const WEEK\s*:\s*&str\s*=\s*"([^"]+)"', chart)[1]
upload = (root / "meeting/upload.rs").read_text(encoding="utf8")
catalog = re.search(r'"(UPDATE session_attachments SET metadata_json =[^"]+klein_duration_ms[^"]+)"', upload)[1]
db = sqlite3.connect(":memory:")
for migration in sorted((root.parents[2] / "crates/db-app/migrations").glob("*.sql")):
    db.executescript(migration.read_text(encoding="utf8"))
db.executemany("INSERT INTO sessions(id,locked,deleted_at) VALUES (?,?,?)",
               [('one',0,None),('two',0,None),('locked',1,None),('gone',0,'deleted')])
def latest():
    rows = db.execute(week).fetchall()
    assert len(rows) == 7
    return rows[-1][1:]
assert latest() == (0,0,0,0)
db.executemany("INSERT INTO session_attachments(id,session_id,content_type,filename,size_bytes) VALUES (?,?,'audio/mpeg','audio.mp3',10)",
               [('a','one'),('b','one'),('c','two'),('d','locked'),('e','gone'),('f','one')])
db.execute("""UPDATE session_attachments SET metadata_json='{"untranscribed_audio":true}'""")
db.execute("UPDATE session_attachments SET deleted_at='deleted' WHERE id='f'")
db.execute("UPDATE session_attachments SET metadata_json='bad' WHERE id='c'")
db.execute(catalog, (3600000, 'a'))
db.execute(catalog, (12000, 'b'))
assert latest() == (2,30,3612000,1)
db.execute(catalog, (None,'a'))
assert latest() == (2,30,12000,2)
assert db.execute("SELECT json_extract(metadata_json,'$.untranscribed_audio') FROM session_attachments WHERE id='a'").fetchone()[0] == 1
db.execute("UPDATE sessions SET locked=1 WHERE id='one'")
assert latest() == (1,10,0,1)
db.close()
print('PASS 7 local days, count, bytes, duration, absent or malformed metadata, preserved flags, lock, deletion')

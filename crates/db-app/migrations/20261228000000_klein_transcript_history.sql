-- Local snapshots belong to the note, never to the current transcript search index.
CREATE TABLE IF NOT EXISTS klein_transcript_history (
    sequence INTEGER PRIMARY KEY,
    session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    saved_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    sources_json TEXT NOT NULL CHECK (json_valid(sources_json))
) STRICT;
CREATE INDEX IF NOT EXISTS klein_history_session
    ON klein_transcript_history(session_id, sequence DESC);

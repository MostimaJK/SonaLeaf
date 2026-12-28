//! Read only the state flags, never the recovery payload or providers' error text.
use super::{Error, Result};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;
use std::collections::HashMap;

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, utoipa::ToSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum RecordingState {
    Capturing,
    Finalizing,
    RecoveryPending,
    Saved,
    NoArchive,
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, utoipa::ToSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum TranscriptionState {
    Pending,
    Incomplete,
    Failed,
    Complete,
    Discarded,
    Unknown,
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, utoipa::ToSchema,
)]
pub struct MeetingProgress {
    /// Last persisted capture phase. A crash may leave a capturing marker behind.
    pub recording: RecordingState,
    /// Pending can also mean audio saved for later, without a running job.
    pub transcription: TranscriptionState,
    /// Only true for a confirmed finished transcript with stored words and no outstanding capture.
    pub transcript_final: bool,
}

impl MeetingProgress {
    pub fn label(self) -> String {
        format!("{:?} / {:?}", self.recording, self.transcription)
    }
}

#[derive(sqlx::FromRow)]
struct Flags {
    id: String,
    lifecycle: bool,
    phase: Option<String>,
    repair_failed: bool,
    saved_marker: bool,
    incomplete: bool,
    archived: bool,
    transcript_status: Option<String>,
    untranscribed: bool,
    has_words: bool,
    job: Option<String>,
}

impl Flags {
    fn progress(&self) -> MeetingProgress {
        use RecordingState as R;
        use TranscriptionState as T;
        let recording = if self.saved_marker || self.phase.as_deref() == Some("finalizing") {
            R::Finalizing
        } else if self.phase.as_deref() == Some("capturing") && !self.repair_failed {
            R::Capturing
        } else if self.lifecycle || self.incomplete {
            R::RecoveryPending
        } else if self.archived {
            R::Saved
        } else {
            R::NoArchive
        };
        let status = self.transcript_status.as_deref();
        let job = self.job.as_deref();
        let transcription =
            if self.repair_failed || status == Some("failed") || job == Some("failed") {
                T::Failed
            } else if self.incomplete {
                T::Incomplete
            } else if self.lifecycle
                || self.saved_marker
                || self.untranscribed
                || status == Some("processing")
                || matches!(
                    job,
                    Some("queued" | "running" | "processing" | "transcribing")
                )
            {
                if self.has_words {
                    T::Incomplete
                } else {
                    T::Pending
                }
            } else if status == Some("discarded") {
                T::Discarded
            } else if self.has_words
                && (status == Some("complete") || (!self.archived && job == Some("done")))
            {
                T::Complete
            } else {
                T::Unknown
            };
        MeetingProgress {
            recording,
            transcription,
            transcript_final: transcription == T::Complete,
        }
    }
}

fn database(source: sqlx::Error) -> Error {
    Error::Database {
        action: "read recording and transcription state",
        source,
    }
}

// One batched query per page. The optional import queue is absent in older libraries.
pub(super) async fn load(
    pool: &SqlitePool,
    ids: &[&str],
) -> Result<HashMap<String, MeetingProgress>> {
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let jobs = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='local_recording_import_jobs')"
    ).fetch_one(pool).await.map_err(database)?;
    let job = if jobs {
        "(SELECT processing_status FROM local_recording_import_jobs WHERE meeting_id=s.id ORDER BY updated_at DESC, id DESC LIMIT 1)"
    } else {
        "NULL"
    };
    let sql = format!(
        r#"
SELECT s.id, m.id IS NOT NULL AS lifecycle,
       CASE WHEN json_valid(m.value_json) THEN CAST(json_extract(m.value_json,'$.phase') AS TEXT) END AS phase,
       CASE WHEN json_valid(m.value_json) THEN json_extract(m.value_json,'$.repairFailure') IS NOT NULL ELSE 0 END AS repair_failed,
       saved.id IS NOT NULL AS saved_marker,
       EXISTS(SELECT 1 FROM app_settings f WHERE
         f.id >= 'capture_incomplete:'||s.id||':' AND f.id < 'capture_incomplete:'||s.id||';') AS incomplete,
       a.id IS NOT NULL AS archived,
       CASE WHEN json_valid(a.metadata_json) THEN CAST(json_extract(a.metadata_json,'$.transcript_status') AS TEXT) END AS transcript_status,
       CASE WHEN json_valid(a.metadata_json) THEN COALESCE(json_extract(a.metadata_json,'$.untranscribed_audio'),0) IS NOT 0 ELSE 0 END AS untranscribed,
       EXISTS(SELECT 1 FROM transcripts t WHERE t.session_id=s.id AND t.deleted_at IS NULL
          AND CASE WHEN json_valid(t.words_json) THEN json_array_length(t.words_json)>0 ELSE 0 END) AS has_words,
       {job} AS job
FROM json_each(?) ids JOIN sessions s ON s.id=ids.value
LEFT JOIN app_settings m ON m.id='capture_lifecycle_pending:'||s.id
LEFT JOIN app_settings saved ON saved.id='capture_audio_saved:'||s.id
LEFT JOIN session_attachments a ON a.id='session-audio:'||s.id AND a.session_id=s.id
     AND a.source_type='session_audio' AND a.source_id='primary' AND a.deleted_at IS NULL
WHERE s.deleted_at IS NULL AND s.locked=0"#
    );
    let rows = sqlx::query_as::<_, Flags>(sqlx::AssertSqlSafe(sql))
        .bind(serde_json::to_string(ids).expect("serialize meeting ids"))
        .fetch_all(pool)
        .await
        .map_err(database)?;
    Ok(rows
        .into_iter()
        .map(|row| {
            let progress = row.progress();
            (row.id, progress)
        })
        .collect())
}

pub(super) async fn one(pool: &SqlitePool, id: &str) -> Result<MeetingProgress> {
    load(pool, &[id])
        .await?
        .remove(id)
        .ok_or_else(|| Error::NotFound(format!("meeting '{id}'")))
}

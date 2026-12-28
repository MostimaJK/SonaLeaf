//! Offline copy verification. Never follow attachment paths from database rows.
use crate::{Args, Error, Result, output, portable};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
};

#[derive(Debug, sqlx::FromRow, PartialEq)]
struct Archive {
    id: String,
    filename: String,
    size_bytes: i64,
    sha256: String,
    pending: bool,
}

#[derive(Serialize)]
struct Issue {
    meeting_id: String,
    reason: &'static str,
}

#[derive(Serialize)]
struct Report {
    database: PathBuf,
    recordings: PathBuf,
    sqlite_quick_check: bool,
    recording_directory_online: bool,
    catalogued: usize,
    verified: usize,
    issues: Vec<Issue>,
}

fn failure(message: impl ToString) -> Error {
    Error::operation("verify recordings", message.to_string())
}

async fn catalog(pool: &sqlx::SqlitePool) -> Result<Vec<Archive>> {
    sqlx::query_as::<_, Archive>(
        "SELECT s.id, a.filename, a.size_bytes, a.sha256,
            EXISTS(SELECT 1 FROM app_settings f WHERE f.id IN (
                'capture_lifecycle_pending:' || s.id, 'capture_audio_saved:' || s.id)
                OR (f.id >= 'capture_incomplete:' || s.id || ':' AND f.id < 'capture_incomplete:' || s.id || ';')
            ) AS pending
         FROM sessions s JOIN session_attachments a ON a.session_id = s.id
         WHERE s.locked = 0 AND s.deleted_at IS NULL AND a.deleted_at IS NULL
           AND a.source_type = 'session_audio' AND a.source_id = 'primary'
         ORDER BY s.id, a.id",
    ).fetch_all(pool).await.map_err(failure)
}

type Folders = HashMap<String, Option<PathBuf>>;

fn index(root: &Path, archives: &[Archive]) -> io::Result<Folders> {
    let mut folders = Folders::new();
    let sessions = root.join("sessions");
    portable::reject_link(&sessions)?;
    if !sessions.try_exists()? {
        return Ok(folders);
    }
    let wanted = archives
        .iter()
        .map(|a| a.id.as_str())
        .collect::<std::collections::HashSet<_>>();
    let mut todo = vec![sessions];
    while let Some(dir) = todo.pop() {
        portable::reject_link(&dir)?;
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let path = entry.path();
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            let safe = portable::reject_link(&path).is_ok() && entry.file_type()?.is_dir();
            if wanted.contains(name.as_str()) {
                folders
                    .entry(name)
                    .and_modify(|last| *last = None)
                    .or_insert_with(|| safe.then_some(path));
            } else if safe && uuid::Uuid::try_parse(&name).is_err() {
                todo.push(path);
            }
        }
    }
    Ok(folders)
}

fn verify(archive: &Archive, folders: &Folders) -> io::Result<Option<&'static str>> {
    if archive.pending {
        return Ok(Some("capture_pending"));
    }
    if !matches!(
        archive.filename.as_str(),
        "audio.mp3" | "audio.wav" | "audio.ogg"
    ) {
        return Ok(Some("invalid_filename"));
    }
    let dir = match folders.get(&archive.id) {
        None => return Ok(Some("missing")),
        Some(None) => return Ok(Some("unsafe_or_duplicate_directory")),
        Some(Some(dir)) => dir,
    };
    let path = dir.join(&archive.filename);
    for node in path.ancestors() {
        portable::reject_link(node)?;
    }
    let metadata = fs::symlink_metadata(&path)?;
    if !metadata.is_file() {
        return Ok(Some("not_a_file"));
    }
    if archive.size_bytes <= 0
        || archive.sha256.len() != 64
        || !archive.sha256.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Ok(Some("missing_metadata"));
    }
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // Open the reparse point itself and disallow concurrent writers/deleters.
        options.custom_flags(0x0020_0000).share_mode(1);
    }
    let mut file = options.open(path)?;
    let opened = file.metadata()?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if opened.file_attributes() & 0x400 != 0 {
            return Ok(Some("unsafe_file"));
        }
    }
    if opened.len() != archive.size_bytes as u64 {
        return Ok(Some("size_mismatch"));
    }
    let mut digest = Sha256::new();
    let mut buffer = vec![0_u8; 256 * 1024];
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        digest.update(&buffer[..n]);
    }
    let actual: String = digest
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    Ok((!actual.eq_ignore_ascii_case(&archive.sha256)).then_some("hash_mismatch"))
}

pub async fn run(args: &Args) -> Result<u8> {
    if args.db_path.is_some() || args.base.is_some() {
        return Err(failure(
            "Use the portable library without --db-path or --base.",
        ));
    }
    let root = portable::root().map_err(failure)?;
    let (database, recordings) = portable::audit_paths(&root).map_err(failure)?;
    if !database.is_file() {
        return Err(Error::DatabaseNotFound(database));
    }
    let connection = anlg_db_core::Db::connect_local_read_only(&database)
        .await
        .map_err(failure)?;
    let pool = connection.pool();
    let check: String = sqlx::query_scalar("PRAGMA quick_check(1)")
        .fetch_one(pool)
        .await
        .map_err(failure)?;
    if check != "ok" {
        return Err(failure(
            "SQLite quick_check failed. Keep the original library.",
        ));
    }
    let archives = catalog(pool).await?;
    let mut report = Report {
        database,
        recording_directory_online: recordings.is_dir(),
        recordings,
        sqlite_quick_check: true,
        catalogued: archives.len(),
        verified: 0,
        issues: Vec::new(),
    };
    let folders = if report.recording_directory_online && !archives.is_empty() {
        index(&report.recordings, &archives).map_err(failure)?
    } else {
        Folders::new()
    };
    for archive in &archives {
        let issue = verify(archive, &folders).unwrap_or_else(|error| {
            Some(if error.kind() == io::ErrorKind::NotFound {
                "missing"
            } else {
                "unsafe_or_unreadable"
            })
        });
        if let Some(reason) = issue {
            report.issues.push(Issue {
                meeting_id: archive.id.clone(),
                reason,
            });
        } else {
            report.verified += 1;
        }
    }
    // A lock, replacement or profile change during hashing invalidates the report.
    if report.recording_directory_online != report.recordings.is_dir()
        || catalog(pool).await? != archives
        || portable::audit_paths(&root).map_err(failure)?
            != (report.database.clone(), report.recordings.clone())
    {
        return Err(failure(
            "Library changed during verification. Retry after closing SonaLeaf.",
        ));
    }
    if args.json {
        output::emit(&output::json("verify-recordings", &report, None)?);
    } else {
        let mut lines = vec![
            format!(
                "Database: {} (SQLite quick_check OK)",
                report.database.display()
            ),
            format!("Recordings: {}", report.recordings.display()),
            format!(
                "Verified unlocked primary recordings: {}/{}",
                report.verified, report.catalogued
            ),
        ];
        if !report.recording_directory_online {
            lines.push("Recording directory offline".into());
        }
        if report.catalogued == 0 {
            lines.push("No unlocked primary recordings to verify.".into());
        }
        for issue in &report.issues {
            lines.push(format!(
                "{}: {}",
                issue.meeting_id.escape_debug(),
                issue.reason
            ));
        }
        output::emit(&lines.join("\n"));
    }
    Ok(u8::from(
        report.catalogued == 0 || !report.recording_directory_online || !report.issues.is_empty(),
    ))
}

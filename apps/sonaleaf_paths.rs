//! Shared by both Windows entry points. Never infer a profile from the working directory.
use std::{
    io,
    path::{Path, PathBuf},
};

pub fn root() -> io::Result<PathBuf> {
    let exe = std::env::current_exe()?;
    let dir = exe
        .parent()
        .ok_or_else(|| io::Error::other("Missing executable directory"))?;
    check_volume(dir)?;
    for node in dir.ancestors() {
        reject_link(node)?;
    }
    Ok(dir.to_owned())
}

pub fn check_volume(dir: &Path) -> io::Result<()> {
    if cfg!(windows) {
        let path = dir.canonicalize()?;
        let path = path.to_string_lossy();
        let drive = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
        if path
            .trim_start_matches(r"\\?\")
            .to_ascii_lowercase()
            .starts_with(&drive.to_ascii_lowercase())
        {
            return Err(io::Error::other(
                "请将 SonaLeaf 和资料放到非系统盘的可写目录。",
            ));
        }
    }
    Ok(())
}

use serde::{Deserialize, Serialize};
use std::{fs, sync::OnceLock};
pub const CONFIG: &str = "portable.toml";

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Layout {
    version: u32,
    data_dir: PathBuf,
    recordings_dir: PathBuf,
}

pub static AUDIO_ROOT: OnceLock<PathBuf> = OnceLock::new();

/// Use process-local overrides only. More specific cache variables inherited
/// from a Python environment take precedence over HF_HOME in some helpers.
/// Resolving these paths never creates a library or writes to the CLI profile.
pub fn runtime_environment(root: &Path) -> io::Result<Vec<(&'static str, PathBuf)>> {
    check_volume(root)?;
    let mut vars = Vec::new();
    for (relative, keys) in [
        (
            "Runtime/Temp",
            &["TEMP", "TMP", "TMPDIR", "SQLITE_TMPDIR"][..],
        ),
        ("Runtime/Cache", &["XDG_CACHE_HOME"][..]),
        ("Models/HuggingFace", &["HF_HOME"][..]),
        (
            "Models/HuggingFace/hub",
            &[
                "HF_HUB_CACHE",
                "HUGGINGFACE_HUB_CACHE",
                "TRANSFORMERS_CACHE",
            ][..],
        ),
        (
            "Models/HuggingFace/assets",
            &["HF_ASSETS_CACHE", "HUGGINGFACE_ASSETS_CACHE"][..],
        ),
        ("Models/HuggingFace/xet", &["HF_XET_CACHE"][..]),
        ("Models/Torch", &["TORCH_HOME"][..]),
    ] {
        let path = resolve(root, Path::new(relative))?;
        if path.try_exists()? && !path.is_dir() {
            return Err(io::Error::other(format!(
                "运行目录被文件占用：{}",
                path.display()
            )));
        }
        vars.extend(keys.iter().map(|&key| (key, path.clone())));
    }
    Ok(vars)
}

fn read_layout(root: &Path) -> io::Result<Layout> {
    let path = root.join(CONFIG);
    reject_link(&path)?;
    if path.try_exists()? {
        let cfg: Layout = toml::from_str(fs::read_to_string(path)?.trim_start_matches('\u{feff}'))
            .map_err(io::Error::other)?;
        if cfg.version != 1
            || cfg.data_dir.as_os_str().is_empty()
            || cfg.recordings_dir.as_os_str().is_empty()
        {
            return Err(io::Error::other("portable.toml 版本或目录无效。"));
        }
        return Ok(cfg);
    }
    let legacy = root.join("Data.storage.json");
    reject_link(&legacy)?;
    let data_dir: PathBuf = if legacy.try_exists()? {
        serde_json::from_slice(&fs::read(legacy)?)?
    } else {
        "Data".into()
    };
    let legacy_profile = resolve(root, &data_dir)?;
    let recordings_dir = if legacy_profile.join("vault/sessions").try_exists()? {
        "vault"
    } else {
        "Recordings"
    };
    Ok(Layout {
        version: 1,
        data_dir,
        recordings_dir: recordings_dir.into(),
    })
}

pub fn set_recording_folder(root: &Path, dest: &Path) -> io::Result<()> {
    let mut cfg = read_layout(root)?;
    let profile = data_path(root, &cfg)?;
    let checked = resolve(&profile, dest)?;
    recording_ready(&checked)?;
    cfg.recordings_dir = checked
        .strip_prefix(&profile)
        .unwrap_or(&checked)
        .to_path_buf();
    anlg_storage::fs::atomic_write(
        &root.join(CONFIG),
        &toml::to_string(&cfg).map_err(io::Error::other)?,
    )?;
    Ok(())
}

pub fn relocated(pointer: &Path, destination: &Path) -> io::Result<String> {
    let root = pointer
        .parent()
        .ok_or_else(|| io::Error::other("Missing path"))?;
    let mut cfg = read_layout(root)?;
    cfg.data_dir = destination
        .strip_prefix(root.canonicalize()?)
        .unwrap_or(destination)
        .to_path_buf();
    toml::to_string(&cfg).map_err(io::Error::other)
}

pub fn reject_link(path: &Path) -> io::Result<()> {
    let meta = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    #[cfg(windows)]
    let linked = {
        use std::os::windows::fs::MetadataExt;
        meta.file_attributes() & 0x400 != 0
    };
    #[cfg(not(windows))]
    let linked = meta.is_symlink();
    if linked {
        return Err(io::Error::other(format!(
            "路径含重定向，请使用普通目录或文件：{}",
            path.display()
        )));
    }
    Ok(())
}

fn resolve(base: &Path, path: &Path) -> io::Result<PathBuf> {
    if path
        .components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
        || (!path.is_absolute()
            && path.components().any(|c| {
                !matches!(
                    c,
                    std::path::Component::Normal(_) | std::path::Component::CurDir
                )
            }))
    {
        return Err(io::Error::other("请使用完整绝对路径或子目录名。"));
    }
    let dest = base.join(path);
    for node in dest.ancestors() {
        reject_link(node)?;
    }
    if dest.try_exists()? {
        check_volume(&dest)?;
    }
    Ok(dest)
}

/// The desktop export dialog and its settings page must use the same folder.
/// Never fall back to the user's system Downloads when resolving the portable root fails.
pub fn export_directory(stored: &str) -> io::Result<PathBuf> {
    if !stored.is_empty() {
        return Ok(PathBuf::from(stored));
    }
    #[cfg(windows)]
    {
        resolve(&root()?, Path::new("Exports"))
    }
    #[cfg(not(windows))]
    {
        std::env::home_dir()
            .map(|home| home.join("Downloads"))
            .ok_or_else(|| io::Error::other("Missing home directory"))
    }
}

pub fn data(root: &Path) -> io::Result<PathBuf> {
    data_path(root, &read_layout(root)?)
}

/// Read the library and audio roots from a single config snapshot. Never
/// prepare directories or rewrite a pointer while checking a copied library.
pub fn audit_paths(root: &Path) -> io::Result<(PathBuf, PathBuf)> {
    let cfg = read_layout(root)?;
    let profile = data_path(root, &cfg)?;
    let audio = resolve(&profile, &cfg.recordings_dir)?;
    Ok((profile.join("library.sqlite"), audio))
}

fn data_path(root: &Path, cfg: &Layout) -> io::Result<PathBuf> {
    let path = resolve(root, &cfg.data_dir)?;
    if cfg.data_dir != Path::new("Data") && !path.join("library.sqlite").is_file() {
        return Err(io::Error::other(
            "资料库离线。请重新连接磁盘，或在 portable.toml 中重新定位已有资料库。",
        ));
    }
    for file in [
        "library.sqlite",
        "library.sqlite-wal",
        "library.sqlite-shm",
        "vault",
    ] {
        reject_link(&path.join(file))?;
    }
    Ok(path)
}

pub fn require_space(dir: &Path, bytes: u64) -> io::Result<()> {
    let free = fs4::available_space(dir).map_err(|error| {
        io::Error::other(format!(
            "无法检查 {} 的可用空间，请确认磁盘已连接。{error}",
            dir.display()
        ))
    })?;
    check_capacity(dir, bytes, free)
}

fn check_capacity(dir: &Path, bytes: u64, free: u64) -> io::Result<()> {
    if free < bytes {
        return Err(io::Error::other(format!(
            "{} 剩余空间不足，需至少 {} MiB，可用 {} MiB。",
            dir.display(),
            bytes.div_ceil(1048576),
            free / 1048576
        )));
    }
    Ok(())
}

pub fn writable(dir: &Path) -> io::Result<()> {
    check_volume(dir)?;
    reject_link(dir)?;
    require_space(dir, 1)?;
    let probe = dir.join(format!(
        ".sonaleaf-write-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    use std::io::Write;
    let mut file = fs::File::create_new(&probe)
        .map_err(|e| io::Error::other(format!("无法写入 {}：{e}", dir.display())))?;
    let written = file.write_all(b"SonaLeaf").and_then(|_| file.sync_data());
    drop(file);
    let cleanup = fs::remove_file(probe);
    written.map_err(|e| io::Error::other(format!("无法写入 {}：{e}", dir.display())))?;
    cleanup
}

pub fn model_destination(root: &Path, dest: &Path, bytes: u64) -> io::Result<()> {
    let rel = dest.strip_prefix(root).map_err(io::Error::other)?;
    let dest = resolve(root, rel)?;
    let parent = dest
        .parent()
        .ok_or_else(|| io::Error::other("缺少模型目录"))?;
    fs::create_dir_all(parent)?;
    writable(parent)?;
    require_space(parent, bytes)
}

pub fn recording_ready(dir: &Path) -> io::Result<()> {
    resolve(dir, Path::new("sessions"))?;
    writable(dir)?;
    let sessions = dir.join("sessions");
    if sessions.try_exists()? {
        writable(&sessions)?;
    }
    Ok(())
}

// Only gate new recordings. A low-space volume must remain accessible for
// playback, recovery, deletion and moving the library to another disk.
const START_RESERVE: u64 = 16 * 1024 * 1024;

fn check_existing_sink(path: &Path) -> io::Result<()> {
    reject_link(path)?;
    if !path.try_exists()? {
        return Ok(());
    }
    let metadata = fs::metadata(path)?;
    if !metadata.is_file() || metadata.permissions().readonly() {
        return Err(io::Error::other(format!(
            "无法续录，文件只读或不是普通文件：{}",
            path.display()
        )));
    }
    // Same write access as the MP3 sink, without create, truncate or write.
    fs::OpenOptions::new().write(true).open(path).map_err(|e| {
        io::Error::other(format!(
            "无法续录，请检查文件权限或占用：{}（{e}）",
            path.display()
        ))
    })?;
    Ok(())
}

pub fn recording_session_ready(dir: &Path, folder: &Path, retain: bool) -> io::Result<()> {
    let sessions = dir.join("sessions");
    let relative = folder.strip_prefix(&sessions).map_err(io::Error::other)?;
    if relative.as_os_str().is_empty() {
        return Err(io::Error::other("缺少会议录音目录"));
    }
    let folder = resolve(&sessions, relative)?;
    require_space(dir, START_RESERVE)?;
    recording_ready(dir)?;
    if folder.try_exists()? {
        writable(&folder)?;
        if retain {
            check_existing_sink(&folder.join("audio.mp3"))?;
        }
    }
    let recovery = resolve(&folder, Path::new("audio-recovery"))?;
    if recovery.try_exists()? {
        return writable(&recovery);
    }
    probe_subdirectory(&folder)
}

pub fn new_recording_ready(dir: &Path) -> io::Result<()> {
    require_space(dir, START_RESERVE)?;
    recording_ready(dir)?;
    probe_subdirectory(&dir.join("sessions"))
}

fn probe_subdirectory(folder: &Path) -> io::Result<()> {
    // Creating a file and creating a subdirectory are distinct Windows rights.
    // Probe beside the first missing path without leaving empty meeting folders.
    let mut parent = folder;
    while !parent.try_exists()? {
        parent = parent
            .parent()
            .ok_or_else(|| io::Error::other("录音目录离线"))?;
    }
    let probe = parent.join(format!(
        ".sonaleaf-dir-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    fs::create_dir(&probe)
        .map_err(|e| io::Error::other(format!("无法在 {} 创建录音目录：{e}", parent.display())))?;
    let result = writable(&probe);
    let removed = fs::remove_dir(&probe);
    result.and(removed)
}

pub fn prepare(root: &Path) -> io::Result<PathBuf> {
    prepare_with_picker(root, |_, _| None)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MissingFolder {
    Library,
    Audio,
}

fn validate_library(dir: &Path) -> io::Result<()> {
    use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
    let db = dir.join("library.sqlite");
    let options = SqliteConnectOptions::new()
        .filename(&db)
        .pragma("temp_store", "MEMORY")
        .read_only(true)
        .create_if_missing(false);
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(async {
            let mut conn = SqliteConnection::connect_with(&options).await?;
            for query in [
                "SELECT id, title, started_at FROM sessions LIMIT 0",
                "SELECT session_id, words_json FROM transcripts LIMIT 0",
                "SELECT id, value_json FROM app_settings LIMIT 0",
            ] {
                sqlx::query(query).execute(&mut conn).await?;
            }
            conn.close().await
        })
        .map_err(|e| io::Error::other(format!("无法确认这是 SonaLeaf 资料库 {}：{e}", db.display())))
}

pub fn prepare_with_picker(
    root: &Path,
    mut pick: impl FnMut(MissingFolder, &Path) -> Option<PathBuf>,
) -> io::Result<PathBuf> {
    let pointer = root.join(CONFIG);
    let mut cfg = read_layout(root)?;
    let original = toml::to_string(&cfg).map_err(io::Error::other)?;
    let previous = root.join(&cfg.data_dir);
    let default_profile = cfg.data_dir == Path::new("Data");
    if cfg.data_dir != Path::new("Data") && !previous.join("library.sqlite").is_file() {
        let selected = pick(MissingFolder::Library, &previous)
            .ok_or_else(|| io::Error::other("资料库离线，未更改路径。请连接磁盘后重新启动。"))?;
        if !selected.is_absolute() || !selected.join("library.sqlite").is_file() {
            return Err(io::Error::other(
                "请选择含有 library.sqlite 的已有资料库目录。",
            ));
        }
        cfg.data_dir = selected
            .strip_prefix(root)
            .ok()
            .filter(|relative| !relative.as_os_str().is_empty())
            .unwrap_or(&selected)
            .to_owned();
        let profile = data_path(root, &cfg)?;
        validate_library(&profile)?;
    }
    let profile = data_path(root, &cfg)?;
    if cfg.recordings_dir.is_absolute() && !cfg.recordings_dir.is_dir() {
        let selected = pick(MissingFolder::Audio, &cfg.recordings_dir).ok_or_else(|| {
            io::Error::other("独立录音目录离线，未更改路径。请连接磁盘后重新启动。")
        })?;
        if !selected.is_absolute() || !selected.join("sessions").is_dir() {
            return Err(io::Error::other(
                "请选择含有 sessions 子目录的已有录音目录。",
            ));
        }
        cfg.recordings_dir = selected;
    }
    let recordings = resolve(&profile, &cfg.recordings_dir)?;
    if cfg.recordings_dir.is_absolute() && !recordings.is_dir() {
        return Err(io::Error::other(
            "录音目录离线，请连接磁盘或在 portable.toml 中重新定位。",
        ));
    }
    for name in [
        "Models",
        "Models/stt",
        "Models/llm",
        "Models/HuggingFace",
        "Downloads",
        "Exports",
        "Runtime/Temp",
        "Runtime/Logs",
        "Runtime/Cache",
    ] {
        let dir = resolve(root, Path::new(name))?;
        fs::create_dir_all(&dir)?;
        writable(&dir)?;
    }
    if default_profile {
        fs::create_dir_all(&profile)?;
    } else if !profile.join("library.sqlite").is_file() {
        return Err(io::Error::other("资料库已离线，未切换路径。"));
    }
    writable(&profile)?;
    if !cfg.recordings_dir.is_absolute() {
        fs::create_dir_all(&recordings)?;
    }
    recording_ready(&recordings)?;
    let contents = toml::to_string(&cfg).map_err(io::Error::other)?;
    if contents != original || !pointer.try_exists()? {
        if toml::to_string(&read_layout(root)?).map_err(io::Error::other)? != original {
            return Err(io::Error::other("目录配置已更改，请重新启动。"));
        }
        anlg_storage::fs::atomic_write(&pointer, &contents)?;
    }
    Ok(recordings)
}

#[cfg(test)]
mod klein_portable {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn klein_export_defaults_follow_the_executable_but_keep_custom_paths() {
        let folder = export_directory("").unwrap();
        assert_eq!(folder, root().unwrap().join("Exports"));
        assert_eq!(
            export_directory("E:/会议 导出").unwrap(),
            PathBuf::from("E:/会议 导出")
        );
    }

    #[test]
    fn runtime_env_is_portable_and_rejects_file_collisions_without_creating_data() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let vars: std::collections::BTreeMap<_, _> =
            runtime_environment(root).unwrap().into_iter().collect();
        for key in ["TEMP", "TMP", "TMPDIR", "SQLITE_TMPDIR"] {
            assert_eq!(vars[key], root.join("Runtime/Temp"));
        }
        for key in [
            "HF_HUB_CACHE",
            "HUGGINGFACE_HUB_CACHE",
            "TRANSFORMERS_CACHE",
        ] {
            assert_eq!(vars[key], root.join("Models/HuggingFace/hub"));
        }
        assert!(vars.values().all(|path| path.starts_with(root)));
        assert_eq!(fs::read_dir(root).unwrap().count(), 0);
        fs::create_dir(root.join("Runtime")).unwrap();
        fs::write(root.join("Runtime/Temp"), b"keep").unwrap();
        assert!(runtime_environment(root).is_err());
        assert_eq!(fs::read(root.join("Runtime/Temp")).unwrap(), b"keep");
    }

    #[test]
    fn capture_preflight_checks_space_and_does_not_create_empty_meetings() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let folder = dir.join("sessions/项目 计划/abc");
        new_recording_ready(dir).unwrap();
        recording_session_ready(dir, &folder, true).unwrap();
        assert_eq!(fs::read_dir(dir).unwrap().count(), 0);
        let error = check_capacity(dir, START_RESERVE, START_RESERVE - 1).unwrap_err();
        assert!(error.to_string().contains("16 MiB"));
        assert!(check_capacity(dir, START_RESERVE, START_RESERVE).is_ok());
        assert!(recording_session_ready(dir, &dir.join("sessions/../other"), true).is_err());
        assert!(recording_session_ready(dir, &dir.join("other"), true).is_err());
        fs::create_dir_all(&folder).unwrap();
        let recovery = folder.join("audio-recovery");
        fs::write(&recovery, b"existing").unwrap();
        assert!(recording_session_ready(dir, &folder, true).is_err());
        assert_eq!(fs::read(recovery).unwrap(), b"existing");
    }

    #[cfg(windows)]
    #[test]
    fn windows_locked_and_readonly_archives_block_resume_without_losing_bytes() {
        use std::os::windows::fs::OpenOptionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let folder = dir.join("sessions/中文 会议/abc");
        fs::create_dir_all(folder.join("audio-recovery")).unwrap();
        let archive = folder.join("audio.mp3");
        fs::write(&archive, b"prior recording").unwrap();
        let original = fs::metadata(&archive).unwrap().permissions();
        let mut readonly = original.clone();
        readonly.set_readonly(true);
        fs::set_permissions(&archive, readonly).unwrap();
        let blocked = recording_session_ready(dir, &folder, true);
        fs::set_permissions(&archive, original).unwrap();
        assert!(blocked.unwrap_err().to_string().contains("只读"));
        let locked = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&archive)
            .unwrap();
        let blocked = recording_session_ready(dir, &folder, true);
        drop(locked);
        assert!(blocked.unwrap_err().to_string().contains("占用"));
        recording_session_ready(dir, &folder, true).unwrap();
        assert_eq!(fs::read(archive).unwrap(), b"prior recording");
        assert_eq!(fs::read_dir(folder).unwrap().count(), 2);
    }

    #[cfg(windows)]
    #[test]
    fn windows_readonly_and_no_subdirectory_permissions_stop_new_recordings() {
        // Only deny rights on fresh disposable test folders. No inheritance
        // or changes to the containing volume, and delete access stays intact.
        for right in ["WD", "AD"] {
            let tmp = tempfile::tempdir().unwrap();
            let dir = tmp.path().join("独立权限测试");
            fs::create_dir(&dir).unwrap();
            let status = std::process::Command::new("icacls.exe")
                .arg(&dir)
                .arg("/deny")
                .arg(format!("*S-1-1-0:({right})"))
                .output()
                .unwrap();
            assert!(status.status.success(), "{status:?}");
            let result = recording_session_ready(&dir, &dir.join("sessions/abc"), true);
            assert!(new_recording_ready(&dir).is_err());
            assert!(result.is_err(), "write right {right} was denied");
            assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
            tmp.close().unwrap();
        }
    }

    #[test]
    fn disconnected_folders_commit_together_only_after_validation() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let pointer = root.join(CONFIG);
        let cfg = Layout {
            version: 1,
            data_dir: root.join("原资料"),
            recordings_dir: root.join("原录音"),
        };
        let initial = toml::to_string(&cfg).unwrap();
        fs::write(&pointer, &initial).unwrap();
        let library = root.join("新位置 资料");
        let audio = root.join("新位置 录音");
        fs::create_dir(&library).unwrap();
        fs::create_dir(&audio).unwrap();
        let db = library.join("library.sqlite");
        let select = |kind: MissingFolder, _: &Path| {
            Some(match kind {
                MissingFolder::Library => library.clone(),
                MissingFolder::Audio => audio.clone(),
            })
        };
        assert!(prepare_with_picker(root, select).is_err());
        assert!(!db.exists());
        fs::write(&db, b"invalid database").unwrap();
        assert!(prepare_with_picker(root, select).is_err());
        assert_eq!(fs::read_to_string(&pointer).unwrap(), initial);
        fs::remove_file(&db).unwrap();
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
                let mut conn = SqliteConnection::connect_with(
                    &SqliteConnectOptions::new()
                        .filename(&db)
                        .create_if_missing(true),
                )
                .await
                .unwrap();
                sqlx::raw_sql(
                    "CREATE TABLE sessions(id, title, started_at);
                CREATE TABLE transcripts(session_id, words_json);
                CREATE TABLE app_settings(id, value_json);",
                )
                .execute(&mut conn)
                .await
                .unwrap();
                conn.close().await.unwrap();
            });
        let saved = fs::read(&db).unwrap();
        assert!(
            prepare_with_picker(root, |kind, _| {
                (kind == MissingFolder::Library).then(|| library.clone())
            })
            .is_err()
        );
        assert!(prepare_with_picker(root, select).is_err());
        assert_eq!(fs::read_to_string(&pointer).unwrap(), initial);
        fs::create_dir(audio.join("sessions")).unwrap();
        assert_eq!(prepare_with_picker(root, select).unwrap(), audio);
        assert_eq!(data(root).unwrap(), library);
        assert_eq!(prepare(root).unwrap(), audio);
        assert_eq!(fs::read(&db).unwrap(), saved);
        assert!(!cfg.data_dir.exists() && !cfg.recordings_dir.exists());
        assert!(!root.join("Data").exists());
    }

    #[test]
    fn recording_probe_is_removed_and_an_invalid_session_root_stops_capture() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        recording_ready(dir).unwrap();
        assert_eq!(fs::read_dir(dir).unwrap().count(), 0);
        fs::write(dir.join("sessions"), b"existing").unwrap();
        assert!(recording_ready(dir).is_err());
        assert_eq!(fs::read(dir.join("sessions")).unwrap(), b"existing");
        assert!(recording_ready(&dir.join("missing")).is_err());
        assert!(!dir.join("missing").exists());
    }

    #[test]
    fn fresh_profile_and_relocation_keep_models_local() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("本地 SonaLeaf");
        fs::create_dir(&root).unwrap();
        let audio = prepare(&root).unwrap();
        assert_eq!(audio, root.join("Data/Recordings"));
        let cfg = root.join(CONFIG);
        let external = tmp.path().join("外接 资料");
        fs::create_dir(&external).unwrap();
        fs::write(&cfg, relocated(&cfg, &external).unwrap()).unwrap();
        assert!(data(&root).is_err());
        fs::write(external.join("library.sqlite"), b"fixture").unwrap();
        assert_eq!(prepare(&root).unwrap(), external.join("Recordings"));
        assert!(root.join("Models/stt").is_dir());
        assert!(!external.join("Models").exists());
        assert!(require_space(&root, u64::MAX).is_err());
    }

    #[test]
    fn legacy_and_custom_audio_are_preserved() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        fs::create_dir_all(root.join("Data/vault/sessions")).unwrap();
        assert_eq!(prepare(root).unwrap(), root.join("Data/vault"));
        let pointer = root.join(CONFIG);
        let mut cfg = read_layout(root).unwrap();
        cfg.recordings_dir = root.join("独立录音");
        fs::write(&pointer, toml::to_string(&cfg).unwrap()).unwrap();
        assert!(prepare(root).is_err());
        fs::create_dir(&cfg.recordings_dir).unwrap();
        assert_eq!(prepare(root).unwrap(), cfg.recordings_dir);
        cfg.version = 2;
        fs::write(&pointer, toml::to_string(&cfg).unwrap()).unwrap();
        assert!(prepare(root).is_err());
    }

    #[test]
    fn model_cannot_escape_root() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("Models");
        fs::create_dir(&dir).unwrap();
        assert!(model_destination(&dir, &dir.join("../escape.bin"), 1).is_err());
        assert!(model_destination(&dir, &tmp.path().join("escape.bin"), 1).is_err());
        assert!(model_destination(&dir, &dir.join("stt/model.bin"), u64::MAX).is_err());
        #[cfg(windows)]
        assert!(check_volume(Path::new(&std::env::var_os("SystemRoot").unwrap())).is_err());
    }
}

//! Offline, explicitly requested personal copies only. Never linked into MCP tools.
use clap::{Parser, Subcommand};
use sha2::{Digest, Sha256};
use sonaleaf_cli::portable;
use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

const MANIFEST: &str = "SonaLeaf-SHA256.json";
const DB: &str = "Data/library.sqlite";
const CONFIG: &[u8] = b"version=1\ndata_dir=\"Data\"\nrecordings_dir=\"Recordings\"\n";
type Files = BTreeMap<PathBuf, PathBuf>;
type Hashes = BTreeMap<PathBuf, String>;

#[derive(Parser)]
#[command(about = "SonaLeaf 离线迁移。请先关闭桌面端、CLI 和 MCP。")]
struct Args {
    #[command(subcommand)]
    command: Action,
}

#[derive(Subcommand)]
enum Action {
    /// 创建含锁定会议的私人副本。目标必须为非系统盘上的新目录
    Create {
        destination: PathBuf,
        /// 确认副本含所有会议、附件、录音和本地模型，请妥善保管
        #[arg(long, required = true)]
        include_private: bool,
    },
    /// 首次启动前，检查复制后的文件及数据库
    Check { directory: PathBuf },
}

fn guard(path: &Path) -> io::Result<()> {
    for node in path.ancestors() {
        portable::reject_link(node)?;
    }
    Ok(())
}

fn tree(dir: &Path, dst: &Path, files: &mut Files) -> io::Result<()> {
    portable::reject_link(dir)?;
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        portable::reject_link(&path)?;
        let key = dst.join(entry.file_name());
        let kind = entry.file_type()?;
        if kind.is_dir() {
            tree(&path, &key, files)?;
        } else if kind.is_file() {
            files.insert(key, path);
        } else {
            return Err(io::Error::other("遇到非普通文件，已停止。"));
        }
    }
    Ok(())
}

fn sources(root: &Path, db: &Path, audio: &Path) -> io::Result<Files> {
    if !audio.is_dir() {
        return Err(io::Error::other("录音目录离线，请先重新定位。"));
    }
    let mut files = Files::from([(PathBuf::from(DB), db.to_owned())]);
    for name in ["tray.json", "zoom.json"] {
        let path = db.with_file_name(name);
        portable::reject_link(&path)?;
        if path.try_exists()? {
            files.insert(Path::new("Data").join(name), path);
        }
    }
    for (dir, key) in [
        (audio.join("sessions"), "Data/Recordings/sessions"),
        (root.join("Models/stt"), "Models/stt"),
        (root.join("Models/llm"), "Models/llm"),
    ] {
        guard(&dir)?;
        if dir.try_exists()? {
            tree(&dir, Path::new(key), &mut files)?;
        }
    }
    Ok(files)
}

fn read_file(path: &Path, _exclusive: bool) -> io::Result<File> {
    guard(path)?;
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        opts.share_mode(if _exclusive { 0 } else { 1 })
            .custom_flags(0x0020_0000);
    }
    let file = opts.open(path)?;
    let meta = file.metadata()?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return Err(io::Error::other("不支持重定向文件。"));
        }
    }
    if !meta.is_file() {
        return Err(io::Error::other("只允许普通文件。"));
    }
    Ok(file)
}

fn digest(mut src: impl Read, mut out: impl Write) -> io::Result<String> {
    let mut hash = Sha256::new();
    let mut buf = vec![0u8; 512 * 1024];
    loop {
        let n = src.read(&mut buf)?;
        if n == 0 {
            break;
        }
        out.write_all(&buf[..n])?;
        hash.update(&buf[..n]);
    }
    Ok(hash.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

fn write_new(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = File::create_new(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

fn closed(db: &Path) -> io::Result<()> {
    for name in ["library.sqlite-wal", "library.sqlite-journal"] {
        let path = db.with_file_name(name);
        portable::reject_link(&path)?;
        if path.try_exists()? && path.metadata()?.len() != 0 {
            return Err(io::Error::other(
                "存在未结清的数据库日志，请正常打开再退出 SonaLeaf。不要删除日志。",
            ));
        }
    }
    Ok(())
}

async fn check(dir: &Path, expected: Option<&Hashes>) -> io::Result<()> {
    guard(dir)?;
    portable::check_volume(dir)?;
    let path = dir.join(MANIFEST);
    let path = if path.try_exists()? {
        path
    } else {
        dir.join("Klein-SHA256.json")
    };
    let manifest = read_file(&path, false)?;
    let hashes: Hashes = serde_json::from_reader(manifest)?;
    if expected.is_some_and(|old| old != &hashes) || !hashes.contains_key(Path::new(DB)) {
        return Err(io::Error::other("清单不完整或已变化。"));
    }
    // Derive every path from the filesystem, never from an incoming manifest.
    let mut files = Files::from([(PathBuf::from("portable.toml"), dir.join("portable.toml"))]);
    for name in ["Data", "Models"] {
        tree(&dir.join(name), Path::new(name), &mut files)?;
    }
    if !hashes.keys().eq(files.keys()) {
        return Err(io::Error::other(
            "文件列表不匹配，请在第一次启动前校验完整副本。",
        ));
    }
    for (name, path) in &files {
        if digest(read_file(path, false)?, io::sink())? != hashes[name] {
            return Err(io::Error::other(format!(
                "文件校验失败：{}",
                name.display()
            )));
        }
    }
    if fs::read(dir.join("portable.toml"))? != CONFIG
        || !dir.join("Data/Recordings/sessions").is_dir()
    {
        return Err(io::Error::other("缺少便携布局。"));
    }
    let opts = SqliteConnectOptions::new()
        .filename(dir.join(DB))
        .read_only(true)
        .immutable(true);
    let mut conn = SqliteConnection::connect_with(&opts)
        .await
        .map_err(io::Error::other)?;
    sqlx::query("PRAGMA temp_store=MEMORY")
        .execute(&mut conn)
        .await
        .map_err(io::Error::other)?;
    let status: String = sqlx::query_scalar("PRAGMA quick_check(1)")
        .fetch_one(&mut conn)
        .await
        .map_err(io::Error::other)?;
    if status != "ok" {
        return Err(io::Error::other("数据库快速检查未通过。"));
    }
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM sessions WHERE deleted_at IS NULL")
        .fetch_one(&mut conn)
        .await
        .map_err(io::Error::other)?;
    let primary: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT s.id, a.filename, a.sha256 FROM sessions s
         JOIN session_attachments a ON a.session_id=s.id
         WHERE s.deleted_at IS NULL AND a.deleted_at IS NULL
         AND a.source_type='session_audio' AND a.source_id='primary'",
    )
    .fetch_all(&mut conn)
    .await
    .map_err(io::Error::other)?;
    conn.close().await.map_err(io::Error::other)?;
    let mut audio = BTreeMap::new();
    for (name, hash) in &hashes {
        if name.starts_with("Data/Recordings/sessions")
            && let Some(file @ ("audio.mp3" | "audio.ogg" | "audio.wav")) =
                name.file_name().and_then(|v| v.to_str())
            && let Some(id) = name
                .parent()
                .and_then(Path::file_name)
                .and_then(|v| v.to_str())
        {
            audio
                .entry((id, file))
                .and_modify(|v| *v = None)
                .or_insert(Some(hash));
        }
    }
    let unresolved = primary.iter().filter(|(id, file, hash)| {
        !matches!(audio.get(&(id.as_str(),file.as_str())), Some(Some(actual)) if actual.eq_ignore_ascii_case(hash))
    }).count();
    if unresolved > 0 {
        // A byte-for-byte rescue copy remains useful even if the source was
        // already incomplete. Never identify locked meetings in the output.
        eprintln!(
            "警告：源库有 {unresolved} 条主录音无法与登记信息核对。请保留原件，检查录音路径、恢复任务和文件。"
        );
    }
    println!(
        "快照文件与清单一致，共 {} 个文件，{} 条未删除笔记（含锁定项）。",
        hashes.len(),
        count
    );
    Ok(())
}

async fn create(root: &Path, destination: &Path) -> io::Result<()> {
    let parent = destination.parent().ok_or(io::ErrorKind::InvalidInput)?;
    guard(destination)?;
    portable::check_volume(parent)?;
    if destination.try_exists()? || !parent.is_dir() {
        return Err(io::Error::other("目标须为已有目录下的新文件夹。"));
    }
    let (db, audio) = portable::audit_paths(root)?;
    let mut database = read_file(&db, true).map_err(|err| {
        io::Error::other(format!("无法独占读取资料库，请关闭 SonaLeaf 和 MCP。{err}"))
    })?;
    closed(&db)?;
    let canonical = parent.canonicalize()?;
    for base in [db.parent().unwrap(), &audio, &root.join("Models")] {
        guard(base)?;
        if base.try_exists()?
            && Path::new(&canonical.to_string_lossy().to_lowercase())
                .starts_with(base.canonicalize()?.to_string_lossy().to_lowercase())
        {
            return Err(io::Error::other("请选在源资料库、录音和模型目录之外。"));
        }
    }
    let files = sources(root, &db, &audio)?;
    let mut required = 256_u64 * 1024 * 1024;
    for path in files.values() {
        required = required.saturating_add(if path == &db {
            database.metadata()?.len()
        } else {
            fs::metadata(path)?.len()
        });
    }
    portable::require_space(parent, required)?;
    let stage = parent.join(format!(".sonaleaf-{}.partial", uuid::Uuid::new_v4()));
    fs::create_dir(&stage)?;
    eprintln!(
        "正在创建私人副本，失败时请保护未完成目录：{}",
        stage.display()
    );
    fs::create_dir_all(stage.join("Data/Recordings/sessions"))?;
    fs::create_dir_all(stage.join("Models/stt"))?;
    let mut hashes = Hashes::new();
    for (name, path) in &files {
        let dest = stage.join(name);
        fs::create_dir_all(dest.parent().unwrap())?;
        guard(&dest)?;
        let mut out = File::create_new(&dest)?;
        let hash = if path == &db {
            digest(&mut database, &mut out)?
        } else {
            digest(read_file(path, false)?, &mut out)?
        };
        out.sync_all()?;
        hashes.insert(name.clone(), hash);
    }
    write_new(&stage.join("portable.toml"), CONFIG)?;
    hashes.insert("portable.toml".into(), digest(CONFIG, io::sink())?);
    write_new(&stage.join(MANIFEST), &serde_json::to_vec_pretty(&hashes)?)?;
    check(&stage, Some(&hashes)).await?;
    if portable::audit_paths(root)? != (db.clone(), audio.clone())
        || sources(root, &db, &audio)? != files
    {
        return Err(io::Error::other("源目录发生变化，请重新复制。"));
    }
    for (name, path) in &files {
        if path != &db && digest(read_file(path, false)?, io::sink())? != hashes[name] {
            return Err(io::Error::other("源文件在复制时发生变化，请重新复制。"));
        }
    }
    closed(&db)?;
    fs::rename(stage, destination)?;
    println!("已生成私人资料副本：{}", destination.display());
    Ok(())
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> io::Result<()> {
    if !cfg!(windows) {
        return Err(io::Error::other("仅支持 Windows。"));
    }
    let root = portable::root()?;
    match Args::parse().command {
        Action::Create {
            destination,
            include_private: true,
        } => create(&root, &std::path::absolute(destination)?).await,
        Action::Create { .. } => Err(io::Error::other("请先确认包含私人内容。")),
        Action::Check { directory } => check(&std::path::absolute(directory)?, None).await,
    }
}

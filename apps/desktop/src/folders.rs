//! Desktop-only preferences. Keep the portable.toml schema readable by older CLI builds.
use crate::portable;
use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::OnceLock,
};

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Audio,
    Models,
    Downloads,
}
#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Folders {
    models: Option<PathBuf>,
    downloads: Option<PathBuf>,
    audio_next: Option<PathBuf>,
}
static ACTIVE: OnceLock<(PathBuf, PathBuf)> = OnceLock::new();
static NEXT: std::sync::Mutex<[Option<PathBuf>; 3]> = std::sync::Mutex::new([None, None, None]);
static WRITE: std::sync::Mutex<()> = std::sync::Mutex::new(());
pub fn pending(kind: Kind) -> Option<PathBuf> {
    NEXT.lock().ok()?.get(kind as usize)?.clone()
}
const FILE: &str = "storage-folders.toml";
fn load(root: &Path) -> io::Result<Folders> {
    let file = root.join(FILE);
    portable::reject_link(&file)?;
    if !file.try_exists()? {
        return Ok(Folders::default());
    }
    toml::from_str(&fs::read_to_string(file)?).map_err(io::Error::other)
}
fn save(root: &Path, cfg: &Folders) -> io::Result<()> {
    let file = root.join(FILE);
    portable::reject_link(&file)?;
    anlg_storage::fs::atomic_write(&file, &toml::to_string(cfg).map_err(io::Error::other)?)?;
    Ok(())
}
impl Folders {
    fn paths(&self, root: &Path) -> (PathBuf, PathBuf) {
        let models = self.models.clone().unwrap_or_else(|| root.join("Models"));
        let downloads = self.downloads.clone().unwrap_or_else(|| {
            if self.models.is_some() {
                models.join("Downloads")
            } else {
                root.join("Downloads")
            }
        });
        (models, downloads)
    }
}
fn check(dir: &Path) -> io::Result<()> {
    if !dir.is_absolute()
        || dir.parent().is_none()
        || dir
            .components()
            .any(|c| c == std::path::Component::ParentDir)
    {
        return Err(io::Error::other("请选择非系统盘上的专用子文件夹。"));
    }
    for p in dir.ancestors() {
        portable::reject_link(p)?;
    }
    if !dir.is_dir() {
        return Err(io::Error::other(format!(
            "目录离线：{}。请接回磁盘或检查 storage-folders.toml。",
            dir.display()
        )));
    }
    portable::writable(dir)
}
fn same_disk(a: &Path, b: &Path) -> bool {
    a.components()
        .next()
        .zip(b.components().next())
        .is_some_and(|(a, b)| a.as_os_str().eq_ignore_ascii_case(b.as_os_str()))
}
pub fn current(kind: Kind) -> io::Result<PathBuf> {
    if kind == Kind::Audio {
        return portable::AUDIO_ROOT
            .get()
            .cloned()
            .ok_or_else(|| io::Error::other("录音目录未就绪"));
    }
    if let Some((m, d)) = ACTIVE.get() {
        return Ok(if kind == Kind::Models { m } else { d }.clone());
    }
    Ok(
        std::env::current_exe()?.with_file_name(if kind == Kind::Models {
            "Models"
        } else {
            "Downloads"
        }),
    )
}
pub fn choose(kind: Kind, dest: &Path) -> io::Result<()> {
    let _guard = WRITE.lock().map_err(|_| io::Error::other("目录配置繁忙"))?;
    let root = portable::root()?;
    let mut cfg = load(&root)?;
    check(dest)?;
    let profile = portable::data(&root)?;
    let audio = current(Kind::Audio)?;
    let same =
        |a: &Path, b: &Path| -> io::Result<bool> { Ok(a.canonicalize()? == b.canonicalize()?) };
    if same(dest, &root)? || same(dest, &profile)? || dest.starts_with(root.join("Runtime")) {
        return Err(io::Error::other(
            "请选择独立的子目录，不能使用程序根目录、资料库根目录或运行目录。",
        ));
    }
    match kind {
        Kind::Audio => {
            let (m, d) = cfg.paths(&root);
            if dest.starts_with(&m)
                || dest.starts_with(&d)
                || m.starts_with(dest)
                || d.starts_with(dest)
            {
                return Err(io::Error::other("录音与模型目录不能互相包含。"));
            }
            cfg.audio_next = if same(dest, &audio)? {
                None
            } else {
                if dest.starts_with(&audio) || audio.starts_with(dest) {
                    return Err(io::Error::other("请勿选择当前录音目录的上级或子目录。"));
                }
                verify_copy(&audio, dest)?;
                Some(dest.to_path_buf())
            };
        }
        Kind::Models | Kind::Downloads => {
            if dest.starts_with(&audio)
                || audio.starts_with(dest)
                || cfg
                    .audio_next
                    .as_ref()
                    .is_some_and(|a| dest.starts_with(a) || a.starts_with(dest))
            {
                return Err(io::Error::other("录音与模型目录不能互相包含。"));
            }
            if kind == Kind::Models {
                cfg.models = (dest != root.join("Models")).then(|| dest.to_owned());
                if cfg.downloads.as_ref().is_some_and(|d| !same_disk(d, dest)) {
                    cfg.downloads = None;
                }
            } else {
                cfg.downloads = Some(dest.to_owned());
            }
            let (m, d) = cfg.paths(&root);
            if !same_disk(&m, &d) || m == d || m.starts_with(&d) {
                return Err(io::Error::other(
                    "请选择与模型同盘的独立下载子目录，用于校验后原子移动。",
                ));
            }
        }
    }
    save(&root, &cfg)?;
    let (m, d) = cfg.paths(&root);
    if let Ok(mut next) = NEXT.lock() {
        *next = [
            cfg.audio_next,
            (m != current(Kind::Models)?).then_some(m),
            (d != current(Kind::Downloads)?).then_some(d),
        ];
    }
    Ok(())
}
// Never silently orphan older sessions, including recovery fragments.
fn verify_copy(source: &Path, dest: &Path) -> io::Result<()> {
    fn compare(from: &Path, to: &Path) -> io::Result<()> {
        portable::reject_link(from)?;
        portable::reject_link(to)?;
        if !from.try_exists()? {
            return Ok(());
        }
        for entry in fs::read_dir(from)? {
            let entry = entry?;
            let a = entry.path();
            let b = to.join(entry.file_name());
            portable::reject_link(&a)?;
            portable::reject_link(&b)?;
            if a.is_dir() {
                compare(&a, &b)?
            } else if !b.is_file() || fs::metadata(&a)?.len() != fs::metadata(&b)?.len() {
                return Err(io::Error::other(
                    "目标目录缺少历史录音或文件大小不同。请先复制完整的 sessions 文件夹，再重新选择。",
                ));
            }
        }
        Ok(())
    }
    portable::recording_ready(dest)?;
    compare(&source.join("sessions"), &dest.join("sessions"))
}
pub fn configure(root: &Path, vars: &mut [(&'static str, PathBuf)]) -> io::Result<()> {
    let cfg = load(root)?;
    let (models, downloads) = cfg.paths(root);
    if cfg.models.is_some() {
        check(&models)?
    }
    if cfg.downloads.is_some() {
        check(&downloads)?
    }
    if !same_disk(&models, &downloads) || models == downloads {
        return Err(io::Error::other("模型和下载缓存必须为同盘的不同目录。"));
    }
    for p in [&models, &downloads] {
        for node in p.ancestors() {
            portable::reject_link(node)?
        }
        fs::create_dir_all(p)?;
        check(p)?;
    }
    for child in ["stt", "llm", "HuggingFace"] {
        let path = models.join(child);
        portable::reject_link(&path)?;
        fs::create_dir_all(&path)?;
        check(&path)?;
    }
    for (_, path) in vars {
        if let Ok(suffix) = path.strip_prefix(root.join("Models")) {
            *path = models.join(suffix);
            for p in path.ancestors() {
                portable::reject_link(p)?
            }
        }
    }
    ACTIVE
        .set((models, downloads))
        .map_err(|_| io::Error::other("目录重复初始化"))
}

pub fn apply_audio(root: &Path) -> io::Result<()> {
    let mut cfg = load(root)?;
    let Some(dest) = cfg.audio_next.take() else {
        return Ok(());
    };
    let (_, source) = portable::audit_paths(root)?;
    check(&dest)?;
    check(&source)?;
    if source != dest {
        verify_copy(&source, &dest)?;
        portable::set_recording_folder(root, &dest)?;
    }
    save(root, &cfg)
}

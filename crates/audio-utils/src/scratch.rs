//! Runtime quota for disposable transcription files. A reservation counts
//! buffered writes even before the OS updates directory entries. No eviction.
use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
};

const WINDOW: u64 = 8 * 1024 * 1024;
const DISK_FLOOR: u64 = 256 * 1024 * 1024;
pub const LIMIT: u64 = 4 * 1024 * 1024 * 1024;

struct Budget {
    root: PathBuf,
    limit: u64,
    available: fn(&Path) -> io::Result<u64>,
    active: Mutex<BTreeMap<PathBuf, u64>>,
}

static BUDGET: OnceLock<Budget> = OnceLock::new();

/// Opt in at desktop startup. Other consumers retain their own temp policy.
pub fn configure(
    root: PathBuf,
    limit: u64,
    available: fn(&Path) -> io::Result<u64>,
) -> io::Result<()> {
    validate(&root.join("Temp"))?;
    BUDGET
        .set(Budget {
            root,
            limit,
            available,
            active: Mutex::default(),
        })
        .map_err(|_| io::Error::other("临时空间已初始化"))
}

fn redirected(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    meta.is_symlink()
}

fn validate(dir: &Path) -> io::Result<()> {
    for path in dir.ancestors() {
        let meta = fs::symlink_metadata(path)?;
        if redirected(&meta) || !meta.is_dir() {
            return Err(io::Error::other(format!(
                "临时目录不可用或被重定向：{}",
                path.display()
            )));
        }
    }
    Ok(())
}

pub fn directory() -> io::Result<Option<PathBuf>> {
    let Some(budget) = BUDGET.get() else {
        return Ok(None);
    };
    let dir = budget.root.join("Temp");
    validate(&dir)?;
    Ok(Some(dir))
}

pub fn temp_dir() -> io::Result<PathBuf> {
    Ok(directory()?.unwrap_or_else(std::env::temp_dir))
}

fn usage(root: &Path, active: &BTreeMap<PathBuf, u64>) -> io::Result<u64> {
    let mut pending = vec![root.to_owned()];
    let mut total = 0u64;
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(dir)? {
            let path = entry?.path();
            let meta = match fs::symlink_metadata(&path) {
                Ok(meta) => meta,
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e),
            };
            if redirected(&meta) {
                return Err(io::Error::other(format!(
                    "Runtime 包含重定向路径：{}",
                    path.display()
                )));
            }
            if meta.is_dir() {
                pending.push(path);
            } else if !active.contains_key(&path) {
                total = total.saturating_add(meta.len());
            }
        }
    }
    Ok(total)
}

/// Keep this guard until all writers have flushed. Files still present after
/// release count as ordinary disk usage on the next admission.
pub struct Scratch {
    files: Vec<PathBuf>,
    used: u64,
    reserved: u64,
}

impl Scratch {
    pub fn new<'a>(paths: impl IntoIterator<Item = &'a Path>) -> io::Result<Self> {
        let mut ticket = Self {
            files: Vec::new(),
            used: 0,
            reserved: 0,
        };
        if let Some(budget) = BUDGET.get() {
            let paths: Vec<_> = paths.into_iter().map(Path::to_owned).collect();
            if paths.is_empty() {
                return Ok(ticket);
            }
            let mut active = budget
                .active
                .lock()
                .map_err(|_| io::Error::other("临时文件登记失败"))?;
            for path in &paths {
                if !path.starts_with(budget.root.join("Temp"))
                    || active.contains_key(path)
                    || path
                        .components()
                        .any(|p| matches!(p, std::path::Component::ParentDir))
                {
                    return Err(io::Error::other("临时文件路径不属于当前转写任务"));
                }
                let meta = fs::symlink_metadata(path)?;
                if !meta.is_file() || redirected(&meta) || meta.len() != 0 {
                    return Err(io::Error::other("转写需要新的空临时文件"));
                }
            }
            for path in &paths {
                active.insert(path.clone(), 0);
            }
            ticket.files = paths;
        }
        Ok(ticket)
    }

    pub fn charge(&mut self, bytes: u64) -> io::Result<()> {
        if self.files.is_empty() {
            return Ok(());
        }
        let needed = self
            .used
            .checked_add(bytes)
            .ok_or_else(|| io::Error::other("临时文件过大"))?;
        if needed > self.reserved {
            let budget = BUDGET.get().expect("registered scratch");
            let mut active = budget
                .active
                .lock()
                .map_err(|_| io::Error::other("临时文件登记失败"))?;
            validate(&budget.root.join("Temp"))?;
            let held = active.values().fold(0u64, |n, v| n.saturating_add(*v));
            let occupied = usage(&budget.root, &active)?.saturating_add(held);
            let room = budget.limit.saturating_sub(occupied);
            // Free disk space already excludes materialized bytes. Deduct the
            // remaining reservations so two buffered writes cannot both spend
            // the same last few MiB.
            let materialized = active.keys().fold(0u64, |sum, path| {
                sum.saturating_add(fs::symlink_metadata(path).map(|m| m.len()).unwrap_or(0))
            });
            let available = (budget.available)(&budget.root)?
                .saturating_sub(DISK_FLOOR)
                .saturating_sub(held.saturating_sub(materialized));
            let extra = needed - self.reserved;
            if extra > room || extra > available {
                return Err(io::Error::new(
                    io::ErrorKind::StorageFull,
                    format!(
                        "转写临时空间不足。Runtime 上限 {} MiB，磁盘需保留 256 MiB。请释放空间后重试。目录：{}",
                        budget.limit.div_ceil(1024 * 1024),
                        budget.root.display()
                    ),
                ));
            }
            self.reserved += extra.max(WINDOW).min(room).min(available);
            active.insert(self.files[0].clone(), self.reserved);
        }
        self.used = needed;
        Ok(())
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        if !self.files.is_empty()
            && let Some(budget) = BUDGET.get()
            && let Ok(mut active) = budget.active.lock()
        {
            for path in &self.files {
                active.remove(path);
            }
        }
    }
}

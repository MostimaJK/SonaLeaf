use std::path::PathBuf;

use crate::model::DownloadableModel;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DownloadStatus {
    Downloading(u8),
    Completed,
    Failed(String),
}

pub trait ModelDownloaderRuntime<M: DownloadableModel>: Send + Sync + 'static {
    fn models_base(&self) -> Result<PathBuf, crate::Error>;
    fn resume_target(&self, _model: &M) -> Result<Option<(PathBuf, u64)>, crate::Error> {
        Ok(None)
    }
    fn emit_progress(&self, model: &M, status: DownloadStatus);
}

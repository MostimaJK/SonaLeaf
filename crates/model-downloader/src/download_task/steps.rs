use tokio::fs;

use crate::Error;
use crate::download_task::params::DownloadTaskParams;
use crate::model::DownloadableModel;

pub(super) enum ChecksumError {
    Mismatch { actual: u32, expected: u32 },
    Calculate(anlg_file::Error),
    Join(tokio::task::JoinError),
}

pub(super) enum FinalizeError {
    Finalize(Error),
    Join(tokio::task::JoinError),
}

pub(super) async fn download<M: DownloadableModel>(
    params: &DownloadTaskParams<M>,
    progress_callback: impl Fn(anlg_download_interface::DownloadProgress) + Send + Sync,
) -> Result<(), anlg_file::Error> {
    if params.model.download_checksum().is_some()
        && let Some((partial, size)) = params
            .runtime
            .resume_target(&params.model)
            .map_err(|e| anlg_file::Error::OtherError(e.to_string()))?
    {
        let lock = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(partial.with_extension("lock"))?;
        lock.try_lock()
            .map_err(|_| anlg_file::Error::OtherError("模型正在下载，请稍后重试。".into()))?;
        let transfer = anlg_file::download_with_expected_size(
            &params.url,
            &partial,
            progress_callback,
            Some(params.cancellation_token.clone()),
            Some(size),
        );
        let result = tokio::select! {
            biased;
            _ = params.cancellation_token.cancelled() => Err(anlg_file::Error::Cancelled),
            result = transfer => result,
        };
        if matches!(result, Err(anlg_file::Error::Cancelled)) {
            let _ = fs::remove_file(&partial).await;
        }
        result?;
        // Only a complete file enters the existing checksum / finalize pipeline.
        fs::rename(&partial, &params.destination).await?;
        return Ok(());
    }
    anlg_file::download_file_parallel_cancellable(
        &params.url,
        &params.destination,
        progress_callback,
        Some(params.cancellation_token.clone()),
    )
    .await
}

pub(super) async fn verify_checksum<M: DownloadableModel>(
    params: &DownloadTaskParams<M>,
    expected_checksum: u32,
) -> Result<(), ChecksumError> {
    let destination_for_checksum = params.destination.clone();
    let checksum_result = tokio::task::spawn_blocking(move || {
        anlg_file::calculate_file_checksum(destination_for_checksum)
    })
    .await;

    match checksum_result {
        Ok(Ok(actual_checksum)) => {
            if actual_checksum == expected_checksum {
                Ok(())
            } else {
                Err(ChecksumError::Mismatch {
                    actual: actual_checksum,
                    expected: expected_checksum,
                })
            }
        }
        Ok(Err(e)) => Err(ChecksumError::Calculate(e)),
        Err(e) => Err(ChecksumError::Join(e)),
    }
}

pub(super) async fn finalize<M: DownloadableModel>(
    params: &DownloadTaskParams<M>,
) -> Result<(), FinalizeError> {
    let destination_for_finalize = params.destination.clone();
    let model_for_finalize = params.model.clone();
    let models_base_for_finalize = params.models_base.clone();
    let finalize_result = tokio::task::spawn_blocking(move || {
        model_for_finalize.finalize_download(&destination_for_finalize, &models_base_for_finalize)
    })
    .await;

    match finalize_result {
        Ok(Ok(())) => Ok(()),
        Ok(Err(e)) => Err(FinalizeError::Finalize(e)),
        Err(e) => Err(FinalizeError::Join(e)),
    }
}

pub(super) async fn promote<M: DownloadableModel>(
    params: &DownloadTaskParams<M>,
) -> Result<(), std::io::Error> {
    match fs::rename(&params.destination, &params.final_destination).await {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            let _ = fs::remove_file(&params.final_destination).await;
            fs::rename(&params.destination, &params.final_destination).await
        }
        Err(e) => Err(e),
    }
}

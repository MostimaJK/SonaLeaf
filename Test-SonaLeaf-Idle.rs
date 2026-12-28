mod stream {
    pub type ChunkStream = std::pin::Pin<
        Box<dyn futures_util::Stream<Item = Result<Vec<f32>, std::io::Error>> + Send>,
    >;
}
#[path = r"crates/audio-actual/src/capture/recovery.rs"]
mod recovery;
use anlg_audio::CaptureChannel;
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
fn main() {
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap()
        .block_on(async {
            let idle = Arc::new(AtomicBool::new(false));
            let (_keep, rx) = mpsc::unbounded_channel();
            let (tx, mut data) = mpsc::channel(32);
            let stop = CancellationToken::new();
            let (ready, mut started) = mpsc::unbounded_channel();
            let (pcm, source) = mpsc::unbounded_channel::<Vec<f32>>();
            let source = std::sync::Mutex::new(Some(source));
            let opener: recovery::OpenChannel = Arc::new(move |_, _| {
                let r = source.lock().unwrap().take().unwrap();
                ready.send(()).unwrap();
                Ok(recovery::OpenedChannel {
                    device: None,
                    stream: Box::pin(futures_util::stream::unfold(r, |mut rx| async move {
                        rx.recv().await.map(|v| (Ok(v), rx))
                    })),
                })
            });
            let task = tokio::spawn(recovery::run_watched(
                idle.clone(),
                CaptureChannel::Speaker,
                opener,
                None,
                rx,
                tx,
                stop.clone(),
            ));
            started.recv().await.unwrap();
            idle.store(true, Ordering::Release);
            tokio::time::sleep(Duration::from_millis(5300)).await;
            assert!(matches!(
                data.try_recv(),
                Err(mpsc::error::TryRecvError::Empty)
            ));
            assert!(!idle.load(Ordering::Acquire));
            pcm.send(vec![0.2; 320]).unwrap();
            assert!(matches!(
                data.recv().await,
                Some(recovery::ChannelItem::Ready(CaptureChannel::Speaker, _))
            ));
            assert!(
                matches!(data.recv().await,Some(recovery::ChannelItem::Chunk(_,v)) if v.len()==320)
            );
            println!("PASS idle 5.3s then nonempty audio without reopen");
            let failed = tokio::time::timeout(Duration::from_secs(6), data.recv())
                .await
                .unwrap();
            assert!(matches!(
                failed,
                Some(recovery::ChannelItem::Failed(CaptureChannel::Speaker, _))
            ));
            println!("PASS no packets and no healthy poll still triggers timeout");
            stop.cancel();
            task.await.unwrap();
        });
}

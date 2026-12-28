use anlg_audio_utils::{pcm_i16_to_f32, pcm_i32_to_f32};
use anyhow::{Context, Result};
use futures_util::Stream;
use futures_util::task::AtomicWaker;
use pin_project::pin_project;
use ringbuf::{
    HeapCons, HeapProd, HeapRb,
    traits::{Observer, Producer, Split},
};
use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};
use tracing::error;
use wasapi::{
    AudioCaptureClient, AudioClient, Device, DeviceEnumerator, Direction, Handle, SampleType,
    SessionState, StreamMode, WaveFormat, initialize_mta,
};

use crate::async_ring::RingbufAsyncReader;
use crate::rt_ring::{PushStats, push_f32le_bytes_first_channel_to_ringbuf};

use super::{BUFFER_SIZE, CHUNK_SIZE};

const DEFAULT_SAMPLE_RATE: u32 = 44_100;
const ENDPOINT_POLL_INTERVAL: Duration = Duration::from_secs(2);
const ENDPOINT_SWITCH_CONFIRMATIONS: u8 = 2;
static STARTING: AtomicUsize = AtomicUsize::new(0);

#[derive(Debug)]
struct Starting(&'static AtomicUsize);

impl Starting {
    fn reserve(count: &'static AtomicUsize) -> Result<Self> {
        count
            .compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| anyhow::anyhow!("WASAPI initialization still pending; retry later"))?;
        Ok(Self(count))
    }
}

impl Drop for Starting {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

#[derive(Clone)]
pub enum RecordingSource {
    Microphone,
    Application(u32, Arc<dyn Fn() -> bool + Send + Sync>),
    System,
    Endpoint(String),
}
static SOURCE: std::sync::Mutex<(RecordingSource, bool, Option<String>)> =
    std::sync::Mutex::new((RecordingSource::Microphone, true, None));
pub fn select_recording_source(source: RecordingSource) {
    configure_recording(source, true);
}
pub fn configure_recording(source: RecordingSource, microphone: bool) {
    configure_inputs(source, microphone, None);
}
pub fn configure_inputs(source: RecordingSource, microphone: bool, input: Option<String>) {
    let microphone = microphone || matches!(source, RecordingSource::Microphone);
    *SOURCE.lock().unwrap() = (source, microphone, input);
}
pub(crate) fn recording_source() -> (RecordingSource, bool, Option<String>) {
    SOURCE.lock().unwrap().clone()
}

pub fn playback_devices() -> Result<Vec<(String, String)>> {
    initialize_mta().ok().context("WASAPI apartment")?;
    let enumerator = DeviceEnumerator::new()?;
    let items = enumerator.get_device_collection(&Direction::Render)?;
    Ok(items
        .into_iter()
        .filter_map(|device| {
            let device = device.ok()?;
            Some((device.get_id().ok()?, device.get_friendlyname().ok()?))
        })
        .collect())
}
pub struct SpeakerInput(pub(crate) RecordingSource, pub(crate) Arc<AtomicBool>);

impl SpeakerInput {
    pub fn new() -> Result<Self> {
        Ok(Self(recording_source().0, Arc::default()))
    }

    pub fn sample_rate(&self) -> u32 {
        DEFAULT_SAMPLE_RATE
    }

    pub fn stream(self) -> Result<SpeakerStream> {
        let starting = if matches!(self.0, RecordingSource::Microphone) {
            None
        } else {
            Some(Starting::reserve(&STARTING)?)
        };
        let rb = HeapRb::<f32>::new(BUFFER_SIZE);
        let (producer, consumer) = rb.split();

        let waker = Arc::new(AtomicWaker::new());
        let wake_pending = Arc::new(AtomicBool::new(false));
        let alive = Arc::new(AtomicBool::new(true));
        let running = Arc::new(AtomicBool::new(true));
        let current_sample_rate = Arc::new(AtomicU32::new(DEFAULT_SAMPLE_RATE));
        let dropped_samples = Arc::new(AtomicUsize::new(0));
        let (init_tx, init_rx) = std::sync::mpsc::channel();

        let capture_thread = {
            let waker = waker.clone();
            let wake_pending = wake_pending.clone();
            let alive = alive.clone();
            let running = running.clone();
            let current_sample_rate = current_sample_rate.clone();
            let dropped_samples = dropped_samples.clone();

            thread::spawn(move || {
                let result = capture_audio_loop(
                    self.0,
                    self.1,
                    starting,
                    producer,
                    waker.clone(),
                    wake_pending.clone(),
                    alive.clone(),
                    running,
                    current_sample_rate,
                    dropped_samples,
                    init_tx,
                );

                if let Err(err) = result {
                    error!("Audio capture loop failed: {}", err);
                }

                alive.store(false, Ordering::Release);
                waker.wake();
            })
        };

        // Joining a worker stuck in a driver call would negate this deadline.
        // The worker owns its resources and its admission slot until setup returns.
        wait_for_start(init_rx, &running, Duration::from_secs(5))?;

        Ok(SpeakerStream {
            reader: RingbufAsyncReader::new(consumer, waker, wake_pending, vec![0.0; CHUNK_SIZE])
                .with_alive(alive)
                .with_dropped_samples(dropped_samples, "samples_dropped"),
            current_sample_rate,
            running,
            capture_thread: Some(capture_thread),
        })
    }
}

#[pin_project(PinnedDrop)]
pub struct SpeakerStream {
    reader: RingbufAsyncReader<HeapCons<f32>>,
    current_sample_rate: Arc<AtomicU32>,
    running: Arc<AtomicBool>,
    capture_thread: Option<thread::JoinHandle<()>>,
}

impl SpeakerStream {
    pub fn sample_rate(&self) -> u32 {
        self.current_sample_rate.load(Ordering::Acquire)
    }
}

#[derive(Clone, Copy)]
struct WasapiCaptureFormat {
    sample_rate: u32,
    channels: usize,
    sample_type: SampleType,
    bits_per_sample: u16,
}

struct LoopbackCapture {
    audio_client: AudioClient,
    event: Handle,
    capture_client: AudioCaptureClient,
    format: WasapiCaptureFormat,
    device_id: String,
    device_name: Option<String>,
}

struct EndpointFollower {
    current: String,
    pending: Option<(String, u8)>,
}

impl EndpointFollower {
    fn new(current: String) -> Self {
        Self {
            current,
            pending: None,
        }
    }

    fn observe(&mut self, observed: String) -> Option<String> {
        if observed == self.current {
            self.pending = None;
            return None;
        }

        let count = match &self.pending {
            Some((id, count)) if *id == observed => count.saturating_add(1),
            _ => 1,
        };

        if count >= ENDPOINT_SWITCH_CONFIRMATIONS {
            self.pending = None;
            Some(observed)
        } else {
            self.pending = Some((observed, count));
            None
        }
    }

    fn reset(&mut self) {
        self.pending = None;
    }
}

fn wait_for_start(
    init: std::sync::mpsc::Receiver<Result<()>>,
    running: &AtomicBool,
    timeout: Duration,
) -> Result<()> {
    use std::sync::mpsc::RecvTimeoutError;
    let error = match init.recv_timeout(timeout) {
        Ok(Ok(())) => return Ok(()),
        Ok(Err(error)) => error,
        Err(RecvTimeoutError::Timeout) => {
            anyhow::anyhow!("Timed out initializing WASAPI loopback stream")
        }
        Err(RecvTimeoutError::Disconnected) => {
            anyhow::anyhow!("WASAPI worker exited during initialization")
        }
    };
    running.store(false, Ordering::Release);
    Err(error)
}

fn capture_audio_loop(
    source: RecordingSource,
    idle: Arc<AtomicBool>,
    starting: Option<Starting>,
    mut producer: HeapProd<f32>,
    waker: Arc<AtomicWaker>,
    wake_pending: Arc<AtomicBool>,
    alive: Arc<AtomicBool>,
    running: Arc<AtomicBool>,
    current_sample_rate: Arc<AtomicU32>,
    dropped_samples: Arc<AtomicUsize>,
    init_tx: std::sync::mpsc::Sender<Result<()>>,
) -> Result<()> {
    if matches!(source, RecordingSource::Microphone) {
        // Keep the two-track clock moving without opening any render endpoint.
        let _ = init_tx.send(Ok(()));
        let mut deadline = Instant::now();
        while running.load(Ordering::Acquire) {
            producer.push_slice(&[0.; 441]);
            if wake_pending.swap(false, Ordering::AcqRel) {
                waker.wake();
            }
            deadline += Duration::from_millis(10);
            thread::sleep(deadline.saturating_duration_since(Instant::now()));
            if deadline.elapsed() > Duration::from_millis(100) {
                deadline = Instant::now();
            }
        }
        alive.store(false, Ordering::Release);
        waker.wake();
        return Ok(());
    }
    let setup_result = (|| -> Result<_> {
        initialize_mta()
            .ok()
            .context("Failed to initialize WASAPI COM apartment")?;

        let enumerator =
            DeviceEnumerator::new().context("Failed to create WASAPI device enumerator")?;

        let capture = match &source {
            RecordingSource::Endpoint(id) => open_loopback_capture(
                enumerator
                    .get_device(id)
                    .context("Selected output is unavailable")?,
                &running,
            )?,
            RecordingSource::System => {
                open_loopback_capture(open_render_device(&enumerator)?, &running)?
            }
            RecordingSource::Application(pid, live) => {
                anyhow::ensure!(live(), "Selected application has exited");
                let client = AudioClient::new_application_loopback_client(*pid, true)
                    .context("Application audio unavailable. System capture is disabled.")?;
                anyhow::ensure!(running.load(Ordering::Acquire), "Loopback cancelled");
                anyhow::ensure!(live(), "Selected application has exited");
                start_loopback(
                    &running,
                    format!("app:{pid}"),
                    None,
                    client,
                    WaveFormat::new(
                        32,
                        32,
                        &SampleType::Float,
                        DEFAULT_SAMPLE_RATE as usize,
                        2,
                        None,
                    ),
                    0,
                )?
            }
            RecordingSource::Microphone => unreachable!(),
        };

        Ok((enumerator, capture))
    })();

    let (enumerator, mut capture) = match setup_result {
        Ok(values) => values,
        Err(err) => {
            let _ = init_tx.send(Err(anyhow::anyhow!(err.to_string())));
            return Err(err);
        }
    };

    current_sample_rate.store(capture.format.sample_rate, Ordering::Release);
    tracing::info!(
        anarlog.audio.sample_rate_hz = capture.format.sample_rate,
        device = ?capture.device_name,
        "wasapi_loopback_initialized"
    );
    drop(starting);
    if init_tx.send(Ok(())).is_err() || !running.load(Ordering::Acquire) {
        let _ = capture.audio_client.stop_stream();
        return Ok(());
    }

    let mut follower = EndpointFollower::new(capture.device_id.clone());
    let mut next_endpoint_poll = Instant::now() + ENDPOINT_POLL_INTERVAL;
    let mut temp_queue = VecDeque::new();
    let mut scratch = vec![0.0f32; crate::rt_ring::DEFAULT_SCRATCH_LEN];

    while running.load(Ordering::Acquire) {
        if let RecordingSource::Application(_, live) = &source {
            anyhow::ensure!(live(), "Selected application has exited");
        }
        if matches!(source, RecordingSource::System) && Instant::now() >= next_endpoint_poll {
            next_endpoint_poll = Instant::now() + ENDPOINT_POLL_INTERVAL;
            if let Some(device) = poll_render_endpoint_switch(&enumerator, &mut follower) {
                match open_loopback_capture(device, &running) {
                    Ok(next) => {
                        let _ = capture.audio_client.stop_stream();
                        capture = next;
                        follower = EndpointFollower::new(capture.device_id.clone());
                        tracing::info!(
                            anarlog.audio.sample_rate_hz = capture.format.sample_rate,
                            device = ?capture.device_name,
                            "wasapi_loopback_endpoint_switched"
                        );
                    }
                    Err(err) => {
                        tracing::warn!(
                            error = %err,
                            "wasapi_loopback_endpoint_switch_failed_keeping_current"
                        );
                    }
                }
            }
        }

        // A silent endpoint may time out normally. Probe the packet queue even
        // then, so an invalidated WASAPI client reaches channel recovery.
        let _ = capture.event.wait_for_event(250);
        temp_queue.clear();
        drain_packets(&capture.capture_client, &mut temp_queue)?;

        if temp_queue.is_empty() {
            // A successful packet query proves the driver is responsive, even
            // when Windows delivers no packets until the next playback.
            idle.store(true, Ordering::Release);
            continue;
        }

        let stats = push_wasapi_bytes(
            temp_queue.make_contiguous(),
            capture.format,
            &mut scratch,
            &mut producer,
        )?;
        if stats.dropped > 0 {
            dropped_samples.fetch_add(stats.dropped, Ordering::Relaxed);
        }

        if stats.pushed > 0 && wake_pending.load(Ordering::Acquire) {
            wake_pending.store(false, Ordering::Release);
            waker.wake();
        }
    }

    alive.store(false, Ordering::Release);
    waker.wake();
    let _ = capture.audio_client.stop_stream();

    Ok(())
}

fn poll_render_endpoint_switch(
    enumerator: &DeviceEnumerator,
    follower: &mut EndpointFollower,
) -> Option<Device> {
    let device = match open_render_device(enumerator) {
        Ok(device) => device,
        Err(_) => {
            follower.reset();
            return None;
        }
    };
    let device_id = match device.get_id() {
        Ok(device_id) => device_id,
        Err(_) => {
            follower.reset();
            return None;
        }
    };
    follower.observe(device_id).map(|_| device)
}

fn open_loopback_capture(device: Device, running: &AtomicBool) -> Result<LoopbackCapture> {
    let device_id = device
        .get_id()
        .context("Failed to get WASAPI render device id")?;
    let device_name = device.get_friendlyname().ok();
    let (audio_client, accepted_format, buffer_duration_hns) =
        open_endpoint_loopback_client(&device)?;
    start_loopback(
        running,
        device_id,
        device_name,
        audio_client,
        accepted_format,
        buffer_duration_hns,
    )
}

fn start_loopback(
    running: &AtomicBool,
    device_id: String,
    device_name: Option<String>,
    mut audio_client: AudioClient,
    accepted_format: WaveFormat,
    buffer_duration_hns: i64,
) -> Result<LoopbackCapture> {
    let format = WasapiCaptureFormat {
        sample_rate: accepted_format.get_samplespersec(),
        channels: accepted_format.get_nchannels() as usize,
        sample_type: accepted_format
            .get_subformat()
            .context("Unsupported WASAPI sample type")?,
        bits_per_sample: accepted_format.get_bitspersample(),
    };
    let mode = StreamMode::EventsShared {
        autoconvert: true,
        buffer_duration_hns,
    };

    anyhow::ensure!(running.load(Ordering::Acquire), "Loopback cancelled");
    audio_client
        .initialize_client(&accepted_format, &Direction::Capture, &mode)
        .context("Failed to initialize WASAPI loopback client")?;
    if format.sample_rate != DEFAULT_SAMPLE_RATE {
        return Err(anyhow::anyhow!(
            "WASAPI loopback did not accept {DEFAULT_SAMPLE_RATE} Hz (got {})",
            format.sample_rate
        ));
    }

    let event = audio_client
        .set_get_eventhandle()
        .context("Failed to create WASAPI event handle")?;
    let capture_client = audio_client
        .get_audiocaptureclient()
        .context("Failed to get WASAPI capture client")?;

    anyhow::ensure!(running.load(Ordering::Acquire), "Loopback cancelled");
    audio_client
        .start_stream()
        .context("Failed to start WASAPI loopback stream")?;

    Ok(LoopbackCapture {
        audio_client,
        event,
        capture_client,
        format,
        device_id,
        device_name,
    })
}

fn open_endpoint_loopback_client(device: &Device) -> Result<(AudioClient, WaveFormat, i64)> {
    let audio_client = device
        .get_iaudioclient()
        .context("Failed to get IAudioClient")?;

    let mix_format = audio_client
        .get_mixformat()
        .context("Failed to get WASAPI mix format")?;
    let desired_format = WaveFormat::new(
        32,
        32,
        &SampleType::Float,
        DEFAULT_SAMPLE_RATE as usize,
        mix_format.get_nchannels() as usize,
        Some(mix_format.get_dwchannelmask()),
    );

    let (_default_period, min_period) = audio_client
        .get_device_period()
        .context("Failed to get WASAPI device period")?;

    Ok((audio_client, desired_format, min_period))
}

fn drain_packets(
    capture_client: &wasapi::AudioCaptureClient,
    queue: &mut VecDeque<u8>,
) -> Result<()> {
    loop {
        match capture_client.get_next_packet_size() {
            Ok(Some(frames)) if frames > 0 => {
                capture_client
                    .read_from_device_to_deque(queue)
                    .context("Failed to read WASAPI audio data")?;
            }
            Ok(_) => return Ok(()),
            Err(err) => return Err(err).context("Failed to query WASAPI packet size"),
        }
    }
}

fn open_render_device(enumerator: &DeviceEnumerator) -> Result<Device> {
    let default = enumerator
        .get_default_device(&Direction::Render)
        .context("Failed to get default render device")?;

    Ok(render_device_in_use(enumerator, &default).unwrap_or(default))
}

fn render_device_in_use(enumerator: &DeviceEnumerator, default: &Device) -> Option<Device> {
    if has_foreign_active_session(default) {
        return None;
    }

    let collection = enumerator.get_device_collection(&Direction::Render).ok()?;
    collection
        .into_iter()
        .filter_map(|device| device.ok())
        .find(has_foreign_active_session)
}

fn has_foreign_active_session(device: &Device) -> bool {
    let self_pid = std::process::id();
    let Ok(manager) = device.get_iaudiosessionmanager() else {
        return false;
    };
    let Ok(sessions) = manager.get_audiosessionenumerator() else {
        return false;
    };
    let Ok(count) = sessions.get_count() else {
        return false;
    };

    (0..count).any(|index| {
        sessions.get_session(index).ok().is_some_and(|session| {
            session.get_state().ok() == Some(SessionState::Active)
                && session
                    .get_process_id()
                    .ok()
                    .is_some_and(|pid| pid != 0 && pid != self_pid)
        })
    })
}

fn push_wasapi_bytes(
    data: &[u8],
    format: WasapiCaptureFormat,
    scratch: &mut [f32],
    producer: &mut HeapProd<f32>,
) -> Result<PushStats> {
    match (format.sample_type, format.bits_per_sample) {
        (SampleType::Float, 32) => Ok(push_f32le_bytes_first_channel_to_ringbuf(
            data,
            format.channels,
            scratch,
            producer,
        )),
        (SampleType::Int, 16) => Ok(push_pcm_bytes_first_channel_to_ringbuf(
            data,
            format.channels,
            2,
            scratch,
            producer,
            |bytes| pcm_i16_to_f32(i16::from_le_bytes([bytes[0], bytes[1]])),
        )),
        (SampleType::Int, 32) => Ok(push_pcm_bytes_first_channel_to_ringbuf(
            data,
            format.channels,
            4,
            scratch,
            producer,
            |bytes| pcm_i32_to_f32(i32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])),
        )),
        (sample_type, bits_per_sample) => anyhow::bail!(
            "Unsupported WASAPI capture format: {:?} {}-bit",
            sample_type,
            bits_per_sample
        ),
    }
}

fn push_pcm_bytes_first_channel_to_ringbuf(
    data: &[u8],
    channels: usize,
    sample_bytes: usize,
    scratch: &mut [f32],
    producer: &mut HeapProd<f32>,
    mut convert: impl FnMut(&[u8]) -> f32,
) -> PushStats {
    if scratch.is_empty() || channels == 0 || sample_bytes == 0 {
        return PushStats::default();
    }

    let frame_size = channels.saturating_mul(sample_bytes);
    if frame_size == 0 {
        return PushStats::default();
    }

    let frame_count = data.len() / frame_size;
    if frame_count == 0 {
        return PushStats::default();
    }

    let mut offset = 0usize;
    let mut pushed_total = 0usize;
    let mut dropped_total = 0usize;

    while offset < frame_count {
        let count = (frame_count - offset).min(scratch.len());

        let vacant = producer.vacant_len();
        if vacant == 0 {
            dropped_total += frame_count - offset;
            break;
        }

        let convert_count = count.min(vacant);

        for i in 0..convert_count {
            let byte_offset = (offset + i) * frame_size;
            scratch[i] = convert(&data[byte_offset..byte_offset + sample_bytes]);
        }

        let pushed = producer.push_slice(&scratch[..convert_count]);
        pushed_total += pushed;
        dropped_total += count - pushed;

        offset += count;
    }

    PushStats {
        pushed: pushed_total,
        dropped: dropped_total,
    }
}

impl Stream for SpeakerStream {
    type Item = Vec<f32>;

    fn poll_next(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Self::Item>> {
        self.reader.poll_next_chunk(cx).poll
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn klein_loopback_limits_pending_drivers_and_releases_slots() {
        static PENDING: AtomicUsize = AtomicUsize::new(0);
        let one = Starting::reserve(&PENDING).unwrap();
        assert!(Starting::reserve(&PENDING).is_err());
        drop(one);
        drop(Starting::reserve(&PENDING).unwrap());
        assert_eq!(PENDING.load(Ordering::Acquire), 0);
    }

    #[test]
    fn klein_loopback_stalled_driver_cancels_late_delivery() {
        let (tx, rx) = std::sync::mpsc::channel();
        let running = AtomicBool::new(true);
        let error = wait_for_start(rx, &running, Duration::from_millis(20)).unwrap_err();
        assert!(error.to_string().contains("Timed out"));
        assert!(!running.load(Ordering::Acquire));
        assert!(tx.send(Ok(())).is_err());
    }

    #[test]
    fn klein_loopback_distinguishes_driver_failure_from_disconnect() {
        for disconnected in [true, false] {
            let (tx, rx) = std::sync::mpsc::channel();
            let running = AtomicBool::new(true);
            if !disconnected {
                tx.send(Err(anyhow::anyhow!("device unavailable"))).unwrap();
            }
            drop(tx);
            let error = wait_for_start(rx, &running, Duration::from_secs(1)).unwrap_err();
            let expected = if disconnected {
                "worker exited"
            } else {
                "device unavailable"
            };
            assert!(error.to_string().contains(expected));
            assert!(!running.load(Ordering::Acquire));
        }
    }

    #[test]
    fn endpoint_follower_switches_after_consecutive_confirmations() {
        let mut follower = EndpointFollower::new("speakers".into());
        assert_eq!(follower.observe("headset".into()), None);
        assert_eq!(
            follower.observe("headset".into()),
            Some("headset".to_string())
        );
    }

    #[test]
    fn endpoint_follower_resets_on_one_off_change() {
        let mut follower = EndpointFollower::new("speakers".into());
        assert_eq!(follower.observe("headset".into()), None);
        assert_eq!(follower.observe("speakers".into()), None);
        assert_eq!(follower.observe("headset".into()), None);
        assert_eq!(
            follower.observe("headset".into()),
            Some("headset".to_string())
        );
    }

    #[test]
    fn endpoint_follower_restarts_count_when_candidate_changes() {
        let mut follower = EndpointFollower::new("speakers".into());
        assert_eq!(follower.observe("headset".into()), None);
        assert_eq!(follower.observe("monitor".into()), None);
        assert_eq!(
            follower.observe("monitor".into()),
            Some("monitor".to_string())
        );
    }

    #[test]
    fn endpoint_follower_reset_clears_partial_confirmation() {
        let mut follower = EndpointFollower::new("speakers".into());
        assert_eq!(follower.observe("headset".into()), None);
        follower.reset();
        assert_eq!(follower.observe("headset".into()), None);
        assert_eq!(
            follower.observe("headset".into()),
            Some("headset".to_string())
        );
    }
}

#[pin_project::pinned_drop]
impl PinnedDrop for SpeakerStream {
    fn drop(self: std::pin::Pin<&mut Self>) {
        let this = self.project();
        this.running.store(false, Ordering::Release);

        if let Some(thread) = this.capture_thread.take()
            && let Err(err) = thread.join()
        {
            error!("Failed to join capture thread: {:?}", err);
        }
    }
}

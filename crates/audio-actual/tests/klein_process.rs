//! Windows integration: self-spawned renderers only, no microphone or endpoint capture.
#![cfg(windows)]
use audio_actual::{
    ActualAudio, AudioProvider, CaptureConfig, RecordingSource, configure_recording, preview_stream,
};
use futures_util::StreamExt;
use std::{
    os::windows::process::CommandExt,
    process::{Child, Command},
    sync::{Arc, Mutex},
    time::Duration,
};

#[test]
#[ignore = "Only invoked by the parent test"]
fn render_child() {
    use rodio::Source;
    let Ok(value) = std::env::var("KLEIN_TEST_FREQUENCY") else {
        return;
    };
    let hz = match value.as_str() {
        "440" => 440.,
        "880" => 880.,
        _ => panic!("test frequency"),
    };
    let sink = anlg_audio_utils::open_default_playback_sink().unwrap();
    sink.mixer()
        .add(rodio::source::SineWave::new(hz).amplify(0.004));
    std::thread::sleep(Duration::from_millis(4000));
}

fn child(hz: u32) -> Arc<Mutex<Child>> {
    let p = Command::new(std::env::current_exe().unwrap())
        .args(["--ignored", "--exact", "render_child"])
        .env("KLEIN_TEST_FREQUENCY", hz.to_string())
        .creation_flags(0x08000000)
        .spawn()
        .unwrap();
    Arc::new(Mutex::new(p))
}

fn select(p: &Arc<Mutex<Child>>) -> RecordingSource {
    let id = p.lock().unwrap().id();
    let active = p.clone();
    RecordingSource::Application(
        id,
        Arc::new(move || matches!(active.lock().unwrap().try_wait(), Ok(None))),
    )
}

fn config() -> CaptureConfig {
    CaptureConfig {
        sample_rate: 16000,
        chunk_size: 320,
        mic_device: None,
        enable_aec: false,
    }
}

fn analyze(name: &str, samples: &[f32], target: usize) -> bool {
    let mut power = [0.0_f64; 2];
    let mut active = 0;
    // Sum per-block magnitudes to avoid phase cancellation across dropped packets.
    for block in samples[8000..].chunks_exact(1600) {
        for (index, hz) in [440., 880.].into_iter().enumerate() {
            let (mut x, mut y) = (0., 0.);
            for (i, &v) in block.iter().enumerate() {
                let (a, b) = (std::f64::consts::TAU * hz * i as f64 / 16000.).sin_cos();
                x += a * v as f64;
                y += b * v as f64;
            }
            let level = x.hypot(y);
            power[index] += level;
            if index == target && level > 0.01 {
                active += 1;
            }
        }
    }
    println!(
        "{name}: samples={} active={active}/7 wanted={} other={}",
        samples.len(),
        power[target],
        power[1 - target]
    );
    samples.len() == 19200
        && active >= 6
        && power[target] > 0.1
        && power[target] > 30. * power[1 - target]
}

async fn read(stream: audio_actual::CaptureStream) -> Vec<f32> {
    tokio::time::timeout(
        Duration::from_secs(4),
        stream
            .take(60)
            .map(|v| {
                let f = v.unwrap();
                assert!(f.raw_mic.iter().all(|&v| v == 0.));
                f.raw_speaker.to_vec()
            })
            .collect::<Vec<_>>(),
    )
    .await
    .unwrap()
    .concat()
}

#[tokio::test]
#[ignore = "Two quiet synthetic tones. Capture only the two spawned test children."]
async fn selected_process_and_preview() {
    println!(
        "default output muted before={:?}",
        audio_actual::default_output_muted()
    );
    let a = child(440);
    let b = child(880);
    configure_recording(select(&a), false);
    let preview = preview_stream(config(), select(&b), false);
    // Preview closes before the real session starts. Windows serializes
    // loopback driver initialization, exactly as in the source picker.
    let bv = read(preview).await;
    let recording = ActualAudio.open_capture(config()).unwrap();
    let av = read(recording).await;
    for process in [a, b] {
        assert!(process.lock().unwrap().wait().unwrap().success());
    }
    println!(
        "default output muted after={:?}",
        audio_actual::default_output_muted()
    );
    let recorded = analyze("recording-440", &av, 0);
    let previewed = analyze("preview-880", &bv, 1);
    assert!(recorded && previewed);
}

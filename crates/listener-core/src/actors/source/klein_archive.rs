// Opt-in hardware test. All renderers are descendants of this test, never real apps.
use super::*;
use crate::actors::{RecArgs, RecorderActor, list_recovery_chunks};
use audio_actual::{
    ActualAudio, AudioProvider, CaptureConfig, RecordingSource, configure_recording,
    default_output_muted, preview_stream,
};
use futures_util::StreamExt;
use rodio::Source;
use std::os::windows::process::CommandExt;
use std::process::{Child, Command};
use std::sync::Mutex;

const ROLE: &str = "KLEIN_ARCHIVE_TEST_ROLE";
const RECORD_FRAMES: usize = 35;
const PREVIEW_CHUNK: usize = 320;

fn spawn(role: &str) -> Child {
    Command::new(std::env::current_exe().unwrap())
        .args([
            "--ignored",
            "--exact",
            concat!(module_path!(), "::renderer")
                .split_once("::")
                .unwrap()
                .1,
        ])
        .env(ROLE, role)
        .creation_flags(0x08000000)
        .spawn()
        .unwrap()
}

#[test]
#[ignore = "Child of the archive test"]
fn renderer() {
    let Ok(role) = std::env::var(ROLE) else {
        return;
    };
    assert_eq!(default_output_muted(), Some(true));
    if role == "meeting" {
        // Selected parent never renders. Only its child has an audio session.
        let mut child = spawn("speaker");
        assert!(child.wait().unwrap().success());
        return;
    }
    let sink = anlg_audio_utils::open_default_playback_sink().unwrap();
    let mut alert = None;
    match role.as_str() {
        "speaker" => sink
            .mixer()
            .add(rodio::source::SineWave::new(440.).amplify(0.004)),
        "unrelated" => {
            alert = Some(spawn("alert"));
            sink.mixer()
                .add(rodio::source::SineWave::new(880.).amplify(0.004));
        }
        "alert" => (),
        _ => panic!("invalid role"),
    }
    for tick in 0..75 {
        if default_output_muted() != Some(true) {
            drop(sink);
            panic!("output is no longer muted");
        }
        if role == "alert" && tick % 10 == 2 {
            sink.mixer().add(
                rodio::source::SineWave::new(1190.)
                    .amplify(0.004)
                    .take_duration(Duration::from_millis(400)),
            );
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    if let Some(mut child) = alert {
        assert!(child.wait().unwrap().success());
    }
}

fn source(child: &Arc<Mutex<Child>>) -> RecordingSource {
    let pid = child.lock().unwrap().id();
    let handle = child.clone();
    RecordingSource::Application(
        pid,
        Arc::new(move || matches!(handle.lock().unwrap().try_wait(), Ok(None))),
    )
}

fn config(chunk_size: usize) -> CaptureConfig {
    CaptureConfig {
        sample_rate: SAMPLE_RATE,
        chunk_size,
        mic_device: None,
        enable_aec: false,
    }
}

fn power(block: &[f32], hz: f64) -> f64 {
    let (mut x, mut y) = (0., 0.);
    for (i, &sample) in block.iter().enumerate() {
        let (a, b) = (std::f64::consts::TAU * hz * i as f64 / SAMPLE_RATE as f64).sin_cos();
        x += a * sample as f64;
        y += b * sample as f64;
    }
    2. * x.hypot(y) / block.len() as f64
}

fn verify(label: &str, path: &std::path::Path) {
    let wav = path.with_extension("wav");
    anlg_mp3::decode_to_wav(path, &wav).unwrap();
    let mut reader = hound::WavReader::open(wav).unwrap();
    assert_eq!(reader.spec().channels, 2);
    assert_eq!(reader.spec().sample_rate, SAMPLE_RATE);
    let expected = RECORD_FRAMES * anlg_audio_utils::chunk_size_for_stt(SAMPLE_RATE);
    assert!((reader.duration() as usize).abs_diff(expected) < SAMPLE_RATE as usize / 4);
    let stereo: Vec<f32> = reader.samples::<f32>().map(Result::unwrap).collect();
    let mut active = 0;
    let mut other = 0.0_f64;
    let mut mic = 0.0_f64;
    for block in stereo.chunks_exact(3200) {
        let right: Vec<_> = block.iter().skip(1).step_by(2).copied().collect();
        let rms = (block
            .iter()
            .step_by(2)
            .map(|&s| (s as f64).powi(2))
            .sum::<f64>()
            / 1600.)
            .sqrt();
        mic = mic.max(rms);
        active += usize::from(power(&right, 440.) > 0.0002);
        other = other.max(power(&right, 880.)).max(power(&right, 1190.));
    }
    println!(
        "{label}: frames={} active_100ms={active} other_peak={other:.8} mic_rms_peak={mic:.8}",
        reader.duration()
    );
    assert!(active >= 34 && other < 0.0001 && mic < 0.0001);
}

#[tokio::test]
#[ignore = "Requires muted Windows output. Selects synthetic processes only, mic disabled."]
async fn klein_process_tree_to_archive() {
    assert_eq!(
        default_output_muted(),
        Some(true),
        "Leave the output muted for this test"
    );
    let tmp = tempfile::Builder::new()
        .prefix("Klein 录音验证 ")
        .tempdir()
        .unwrap();
    let session = tmp.path().join("session");
    let args = RecArgs {
        runtime: Arc::new(TestRuntime),
        app_dir: tmp.path().to_owned(),
        retain_audio: true,
        preserve_existing_archive: false,
        capture_started_at: 123,
        offset_ms: 0,
        session_id: "session".to_owned(),
    };
    let (recorder, handle) = Actor::spawn(None, RecorderActor::new(), args)
        .await
        .unwrap();
    let meeting = Arc::new(Mutex::new(spawn("meeting")));
    let unrelated = Arc::new(Mutex::new(spawn("unrelated")));
    configure_recording(source(&meeting), false);
    let mut probe = preview_stream(config(PREVIEW_CHUNK), source(&unrelated), false);
    let mut pipeline = test_pipeline();
    tokio::time::timeout(Duration::from_secs(12), async {
        // Start the reference capture first. Verify both interfering sounds really played.
        probe.next().await.unwrap().unwrap();
        let chunk = anlg_audio_utils::chunk_size_for_stt(SAMPLE_RATE);
        assert_eq!(chunk % PREVIEW_CHUNK, 0);
        let mut selected = ActualAudio.open_capture(config(chunk)).unwrap();
        let mut reference = Vec::new();
        for _ in 0..RECORD_FRAMES {
            let (a, ()) = tokio::join!(selected.next(), async {
                for _ in 0..chunk / PREVIEW_CHUNK {
                    let control = probe.next().await.unwrap().unwrap();
                    assert!(control.raw_mic.iter().all(|&v| v == 0.));
                    reference.extend_from_slice(&control.raw_speaker);
                }
            });
            let capture = a.unwrap().unwrap();
            assert!(capture.raw_mic.iter().all(|&v| v == 0.));
            let frame = SourceFrame {
                captured: true,
                capture,
                // Don't mask the input in the pipeline. The device itself must be off.
                mic_muted: false,
            };
            pipeline
                .dispatch_frame(
                    frame,
                    ChannelMode::MicAndSpeaker,
                    &ListenerRouting::Dropped,
                    Some(&recorder),
                )
                .await
                .unwrap();
        }
        drop(selected);
        drop(probe);
        pipeline.flush_recorder().await;
        recorder.stop(None);
        handle.await.unwrap();
        let count = |hz| {
            reference
                .chunks_exact(1600)
                .filter(|b| power(b, hz) > 0.0002)
                .count()
        };
        println!(
            "Simultaneous control: 880Hz={} 1190Hz={} 440Hz={}",
            count(880.),
            count(1190.),
            count(440.)
        );
        assert!(count(880.) >= 30 && count(1190.) >= 8 && count(440.) == 0);
    })
    .await
    .unwrap();
    for child in [meeting, unrelated] {
        assert!(child.lock().unwrap().wait().unwrap().success());
    }
    assert_eq!(default_output_muted(), Some(true));
    let takes: Vec<_> = std::fs::read_dir(&session)
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("audio_take_"))
        .collect();
    assert_eq!(takes.len(), 1);
    let chunks = list_recovery_chunks(&session).unwrap();
    assert_eq!(chunks.len(), 1);
    verify("archive", &session.join("audio.mp3"));
    verify("take", &takes[0].path());
    verify("recovery", std::path::Path::new(&chunks[0].path));
}

#[tokio::test]
#[ignore = "Two quiet synthetic test tones, only capture the test child"]
async fn klein_two_tones() {
    use rodio::Source;
    use std::os::windows::process::CommandExt;
    let sink = anlg_audio_utils::open_default_playback_sink().unwrap();
    if std::env::var_os("KLEIN_TONE_CHILD").is_some() {
        sink.mixer()
            .add(rodio::source::SineWave::new(440.).amplify(0.004));
        std::thread::sleep(Duration::from_millis(1800));
        return;
    }
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--ignored", "klein_two_tones"])
        .env("KLEIN_TONE_CHILD", "1")
        .creation_flags(0x08000000)
        .spawn()
        .unwrap();
    use anlg_audio_actual::{ActualAudio, AudioProvider, CaptureConfig, configure_recording};
    configure_recording(
        RecordingSource::Application(child.id(), Arc::new(|| true)),
        false,
    );
    let stream = ActualAudio
        .open_capture(CaptureConfig {
            sample_rate: 16000,
            chunk_size: 320,
            mic_device: None,
            enable_aec: false,
        })
        .unwrap();
    sink.mixer()
        .add(rodio::source::SineWave::new(880.).amplify(0.004));
    let samples = tokio::time::timeout(
        Duration::from_secs(4),
        stream
            .take(60)
            .map(|frame| {
                let frame = frame.unwrap();
                assert!(frame.raw_mic.iter().all(|v| *v == 0.));
                frame.raw_speaker.to_vec()
            })
            .collect::<Vec<_>>(),
    )
    .await
    .unwrap();
    drop(sink);
    assert!(child.wait().unwrap().success());
    let samples = samples.concat();
    assert_eq!(samples.len(), 19200);
    let power = |hz: f64| {
        let (mut x, mut y) = (0., 0.);
        for (i, v) in samples[8000..].iter().enumerate() {
            let (a, b) = (std::f64::consts::TAU * hz * i as f64 / 16000.).sin_cos();
            x += a * (*v as f64);
            y += b * (*v as f64);
        }
        x.hypot(y)
    };
    let (wanted, other) = (power(440.), power(880.));
    println!(
        "Windows default output muted: {:?}",
        anlg_audio_actual::default_output_muted()
    );
    println!("target={wanted}, unrelated={other}");
    assert!(wanted > 0.1 && wanted > other * 30.);
    select_recording_source(RecordingSource::Microphone);
}

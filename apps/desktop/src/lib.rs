pub mod application;
mod application_services;
pub mod chat;
pub mod contracts;
pub mod dictation;
pub mod editor;
pub mod i18n;
#[path = "../../sonaleaf_mcp.rs"]
mod sonaleaf_mcp;
pub mod launch;
mod log_err;
pub mod meeting;
pub mod native_events;
mod note_window;
pub mod platform;
pub mod product;
pub mod recording_shortcut;
pub mod runtime_bridge;
pub mod shipping_store;
mod shipping_webview;
mod shortcut_failures;
pub mod startup_timing;
pub mod telemetry;
#[cfg(test)]
mod test_support;
pub mod ui;
pub mod workspace;
pub mod zoom;

pub mod folders;
#[path = "../../sonaleaf_paths.rs"]
pub mod portable;

#[cfg(all(test, windows))]
mod klein_audio_test {
    use anlg_audio_actual::{RecordingSource, SpeakerInput, select_recording_source};
    use futures_util::StreamExt;
    use std::{sync::Arc, time::Duration};

    #[tokio::test]
    #[ignore = "Windows process loopback integration, no microphone"]
    async fn klein_process_loopback() {
        select_recording_source(RecordingSource::Microphone);
        let mut silent = SpeakerInput::new().unwrap().stream().unwrap();
        let samples = tokio::time::timeout(
            Duration::from_secs(2),
            silent.by_ref().take(4410).collect::<Vec<_>>(),
        )
        .await
        .unwrap();
        assert_eq!(samples, vec![0.; 4410]);
        drop(silent);
        select_recording_source(RecordingSource::Application(
            std::process::id(),
            Arc::new(|| false),
        ));
        assert!(SpeakerInput::new().unwrap().stream().is_err());
        select_recording_source(RecordingSource::Application(
            std::process::id(),
            Arc::new(|| true),
        ));
        let stream = SpeakerInput::new()
            .unwrap()
            .stream()
            .expect("process loopback");

        drop(stream);
        select_recording_source(RecordingSource::Microphone);
    }

    include!("../../../crates/audio-actual/tests/shared/klein_two_tones.rs");

    #[test]
    #[ignore = "requires a downloaded multilingual Tiny model"]
    fn klein_whisper_file() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let model = root.join("LocalBuild/SonaLeaf/Models/stt/ggml-tiny-q8_0.bin");
        use anlg_local_model::{LocalModel, WhisperModel};
        let tiny = WhisperModel::QuantizedTiny;
        LocalModel::verify_whisper_file(&tiny, &model).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let damaged = dir.path().join(tiny.file_name());
        let file = std::fs::File::create(&damaged).unwrap();
        assert!(LocalModel::verify_whisper_file(&tiny, &damaged).is_err());
        file.set_len(tiny.model_size_bytes()).unwrap();
        assert!(LocalModel::verify_whisper_file(&tiny, &damaged).is_err());
        let file =
            std::fs::File::open(root.join("crates/data/src/english_1/audio_part2_16000hz.wav"))
                .unwrap();
        let audio: Vec<f32> = rodio::Decoder::try_from(file)
            .unwrap()
            .take(16000 * 10)
            .collect();
        let loaded = anlg_whisper_local::LoadedWhisper::builder()
            .model_path(model.to_string_lossy().into_owned())
            .build()
            .unwrap();
        let mut engine = loaded.session(vec!["en".parse().unwrap()]).unwrap();
        let result = engine.transcribe(&audio).unwrap();
        let text = result
            .iter()
            .map(|segment| segment.text())
            .collect::<String>();
        println!(
            "local Whisper returned {} segments, {} words",
            result.len(),
            text.split_whitespace().count()
        );
        assert!(text.split_whitespace().count() > 4);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[ignore = "uses the portable model and a repository speech fixture"]
    async fn klein_local_batch_diarization() {
        check_local_batch().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[ignore = "Dedicated process for portable runtime capacity checks with local Tiny"]
    async fn klein_runtime_quota() {
        use anlg_audio_utils::scratch::{self, Scratch};
        use std::fs;
        use std::sync::atomic::{AtomicU64, Ordering};
        const MIB: u64 = 1024 * 1024;
        static FREE: AtomicU64 = AtomicU64::new(256 * MIB);
        let dir = tempfile::tempdir().unwrap();
        let runtime = dir.path().join("中文 空间/Runtime");
        let temp = runtime.join("Temp");
        let cache = runtime.join("Cache");
        fs::create_dir_all(&temp).unwrap();
        fs::create_dir_all(&cache).unwrap();
        let saved = temp.join("uncommitted.mp3");
        fs::write(&saved, b"keep").unwrap();
        let filler = cache.join("test.cache");
        fs::File::create(&filler)
            .unwrap()
            .set_len(16 * MIB - 4)
            .unwrap();
        scratch::configure(runtime, 32 * MIB, |_| Ok(FREE.load(Ordering::SeqCst))).unwrap();
        {
            let a = tempfile::NamedTempFile::new_in(&temp).unwrap();
            let b = tempfile::NamedTempFile::new_in(&temp).unwrap();
            let mut first = Scratch::new([a.path()]).unwrap();
            let mut second = Scratch::new([b.path()]).unwrap();
            assert_eq!(
                first.charge(1).unwrap_err().kind(),
                std::io::ErrorKind::StorageFull
            );
            FREE.store(264 * MIB, Ordering::SeqCst);
            first.charge(8 * MIB).unwrap();
            assert!(second.charge(1).is_err());
            FREE.store(1024 * MIB, Ordering::SeqCst);
            second.charge(8 * MIB).unwrap();
            assert!(second.charge(1).is_err());
            drop(first);
            second.charge(1).unwrap();
        }
        fs::File::options()
            .write(true)
            .open(&filler)
            .unwrap()
            .set_len(32 * MIB)
            .unwrap();
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let engine = crate::product::local::whisper::Engine::default();
        let base = engine
            .start(&root.join("LocalBuild/SonaLeaf/Models/stt/ggml-tiny-q8_0.bin"))
            .await
            .unwrap();
        assert!(base.starts_with("http://127.0.0.1:"));
        let response = reqwest::Client::builder()
            .no_proxy()
            .build()
            .unwrap()
            .post(format!("{base}/listen?channels=1&sample_rate=16000"))
            .header("Content-Type", "audio/wav")
            .body(vec![0u8; 1024])
            .send()
            .await
            .unwrap();
        let code = response.status().as_u16();
        let body = response.text().await.unwrap();
        assert_eq!(code, 507, "{body}");
        assert!(body.contains("scratch_space_exhausted"), "{body}");
        assert_eq!(fs::read_dir(&temp).unwrap().count(), 1);
        assert_eq!(fs::metadata(&filler).unwrap().len(), 32 * MIB);
        println!("PASS bounded concurrent writes, reserve, HTTP 507, original files intact");
        fs::remove_file(&filler).unwrap();
        check_local_batch().await;
        assert_eq!(fs::read(&saved).unwrap(), b"keep");
        assert_eq!(fs::read_dir(temp).unwrap().count(), 1);
        println!("PASS successful local retry, temporary files released");
    }

    async fn check_local_batch() {
        use anlg_listener2_core::{
            BatchEvent, BatchParams, BatchProvider, BatchRuntime, run_batch,
        };
        struct Local;
        impl BatchRuntime for Local {
            fn emit(&self, _: BatchEvent) {}
        }
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let engine = crate::product::local::whisper::Engine::default();
        let model = root.join("LocalBuild/SonaLeaf/Models/stt/ggml-tiny-q8_0.bin");
        let base_url = engine.start(&model).await.unwrap();
        assert!(base_url.starts_with("http://127.0.0.1:"));
        let dir = tempfile::tempdir().unwrap();
        let audio = dir.path().join("会议 试音.wav");
        std::fs::copy(
            root.join("crates/data/src/english_1/audio_part2_16000hz.wav"),
            &audio,
        )
        .unwrap();
        let params = BatchParams {
            session_id: "klein-local-test".into(),
            provider: BatchProvider::WhisperLocal,
            file_path: audio.to_str().unwrap().into(),
            model: Some("whisper-tiny".into()),
            base_url,
            api_key: String::new(),
            languages: vec!["en".parse().unwrap()],
            keywords: vec![],
            num_speakers: None,
            min_speakers: None,
            max_speakers: None,
            known_speakers: vec![],
        };
        let output =
            tokio::time::timeout(Duration::from_secs(150), run_batch(Arc::new(Local), params))
                .await
                .unwrap()
                .unwrap();
        let words = &output.response.results.channels[0].alternatives[0].words;
        let labeled = words.iter().filter(|w| w.speaker.is_some()).count();
        println!("local batch: {} words, {} labeled", words.len(), labeled);
        assert!(words.len() > 4 && words.iter().any(|w| w.end > w.start));
        assert!(labeled > 0);
    }
}

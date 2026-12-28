use std::{fs, io, time::Duration};

#[test]
fn split_audio_tolerates_full_runtime_and_retries_without_touching_original() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("Runtime");
    let temp = root.join("Temp");
    fs::create_dir_all(&temp).unwrap();
    let source = dir.path().join("original.wav");
    let mut wav = hound::WavWriter::create(
        &source,
        hound::WavSpec {
            sample_rate: 16000,
            channels: 2,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        },
    )
    .unwrap();
    for frame in 0..32000 {
        wav.write_sample((10000.0 * (frame as f32 * 0.24).sin()) as i16)
            .unwrap();
        wav.write_sample((8000.0 * (frame as f32 * 0.11).sin()) as i16)
            .unwrap();
    }
    wav.finalize().unwrap();
    let original = fs::read(&source).unwrap();
    let saved = root.join("recovery.mp3");
    fs::write(&saved, b"keep").unwrap();
    let filler = root.join("test.cache");
    let capacity = 128 * 1024;
    fs::File::create(&filler)
        .unwrap()
        .set_len(capacity - 1028)
        .unwrap();
    anlg_audio_utils::scratch::configure(root, capacity, |_| Ok(u64::MAX)).unwrap();
    {
        let work = tempfile::tempdir_in(&temp).unwrap();
        let error =
            mp3::encode_segments(&source, work.path(), Duration::from_secs(1), 2).unwrap_err();
        assert!(matches!(error, mp3::Error::Io(e) if e.kind() == io::ErrorKind::StorageFull));
        let size: u64 = fs::read_dir(work.path())
            .unwrap()
            .map(|f| f.unwrap().metadata().unwrap().len())
            .sum();
        assert!(size <= 1024);
    }
    assert_eq!(fs::read_dir(&temp).unwrap().count(), 0);
    fs::remove_file(filler).unwrap();
    let work = tempfile::tempdir_in(temp).unwrap();
    let paths = mp3::encode_segments(&source, work.path(), Duration::from_secs(1), 2).unwrap();
    assert_eq!(paths.len(), 2);
    assert!(paths.iter().all(|p| p.metadata().unwrap().len() > 1024));
    assert_eq!(fs::read(saved).unwrap(), b"keep");
    assert_eq!(fs::read(source).unwrap(), original);
}

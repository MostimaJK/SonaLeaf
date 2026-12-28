//! Run Test-SonaLeaf-Mandarin.ps1. Uses two synthetic speech tracks and the actual
//! local Whisper service. Never opens a Windows input or output device.
use axum::http::StatusCode;
use futures_util::{SinkExt, StreamExt};
use std::{io::Cursor, path::PathBuf, time::Duration};
use tokio_tungstenite::{connect_async, tungstenite::Message};
use transcribe_whisper_local::TranscribeService;

const RATE: usize = 16000;
const QUERY: &str = "/v1/listen?language=zh&sample_rate=16000&channels=2";

fn voice(name: &str) -> Vec<i16> {
    let directory = PathBuf::from(std::env::var_os("KLEIN_TEST_VOICES").unwrap());
    let mut r = hound::WavReader::open(directory.join(name)).unwrap();
    assert_eq!(r.spec().channels, 1);
    assert_eq!(r.spec().sample_rate, RATE as u32);
    let samples: Vec<_> = r.samples::<i16>().map(Result::unwrap).collect();
    assert!(samples.len() > RATE && samples.iter().any(|&s| s.unsigned_abs() > 512));
    samples
}

fn stereo(left: &[i16], right: &[i16]) -> Vec<i16> {
    let mut samples = Vec::new();
    for i in 0..left.len().max(right.len()) + RATE {
        samples.extend([
            left.get(i).copied().unwrap_or(0),
            right.get(i).copied().unwrap_or(0),
        ]);
    }
    samples
}

fn wav(samples: &[i16]) -> Vec<u8> {
    let mut bytes = Cursor::new(Vec::new());
    let mut w = hound::WavWriter::new(
        &mut bytes,
        hound::WavSpec {
            channels: 2,
            sample_rate: RATE as u32,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        },
    )
    .unwrap();
    for &s in samples {
        w.write_sample(s).unwrap();
    }
    w.finalize().unwrap();
    bytes.into_inner()
}

#[derive(Clone, Copy)]
enum Script {
    Office,
    Travel,
    Silence,
}

fn check(text: &str, script: Script) {
    let clean = text.replace(char::is_whitespace, "");
    let office = [
        "开会", "開會", "工作", "明天", "討論", "讨论", "会议", "會議",
    ];
    let travel = ["北京", "公园", "公園", "天气", "天氣", "散步"];
    let hits = |words: &[&str]| words.iter().filter(|&&s| clean.contains(s)).count();
    match script {
        Script::Office => assert!(
            hits(&office) >= 2 && hits(&travel) == 0,
            "wrong near track: {text}"
        ),
        Script::Travel => assert!(
            hits(&travel) >= 2 && hits(&office) == 0,
            "wrong far track: {text}"
        ),
        Script::Silence => assert!(clean.is_empty(), "silent track generated text: {text}"),
    }
}

async fn start() -> (std::net::SocketAddr, tokio::task::JoinHandle<()>) {
    let model = std::env::var_os("ANARLOG_WHISPER_MODEL").unwrap();
    let service = TranscribeService::builder()
        .model_path(PathBuf::from(model))
        .build()
        .into_router(|reason: String| async move { (StatusCode::INTERNAL_SERVER_ERROR, reason) });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let task = tokio::spawn(async move { axum::serve(listener, service).await.unwrap() });
    (addr, task)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires synthetic Mandarin voices and local Tiny Q8 model"]
async fn klein_mandarin_batch_tracks() {
    use Script::*;
    let near = voice("near.wav");
    let far = voice("far.wav");
    let (addr, task) = start().await;
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(120))
        .build()
        .unwrap();
    let mut baseline = [String::new(), String::new()];
    for (case, samples, expected) in [
        ("concurrent", stereo(&near, &far), [Office, Travel]),
        ("computer-only", stereo(&[], &far), [Silence, Travel]),
        ("mic-only", stereo(&near, &[]), [Office, Silence]),
        ("swapped", stereo(&far, &near), [Travel, Office]),
    ] {
        let response = client
            .post(format!("http://{addr}{QUERY}"))
            .header("Content-Type", "audio/wav")
            .body(wav(&samples))
            .send()
            .await
            .unwrap();
        let status = response.status();
        let body = response.bytes().await.unwrap();
        assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
        let parsed: owhisper_interface::batch::Response = serde_json::from_slice(&body).unwrap();
        assert_eq!(parsed.results.channels.len(), 2);
        for (index, channel) in parsed.results.channels.iter().enumerate() {
            let alt = &channel.alternatives[0];
            println!(
                "batch {case} {index}: {} ({} timed units)",
                alt.transcript,
                alt.words.len()
            );
            check(&alt.transcript, expected[index]);
            if case == "concurrent" {
                baseline[index] = alt.transcript.clone();
            } else if !matches!(expected[index], Silence) {
                let source = usize::from(matches!(expected[index], Travel));
                assert_eq!(
                    alt.transcript, baseline[source],
                    "transcript changed across tracks"
                );
            }
            assert_eq!(alt.words.is_empty(), matches!(expected[index], Silence));
            let mut previous = 0.0;
            for w in &alt.words {
                assert_eq!(w.channel, index as i32);
                assert!(
                    w.start >= previous
                        && w.end > w.start
                        && w.end <= samples.len() as f64 / (2 * RATE) as f64 + 0.1,
                    "bad timing {w:?}"
                );
                previous = w.start;
            }
        }
    }
    task.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires synthetic Mandarin voices and local Tiny Q8 model"]
async fn klein_mandarin_websocket_tracks() {
    let (addr, task) = start().await;
    let samples = stereo(&voice("near.wav"), &voice("far.wav"));
    tokio::time::timeout(Duration::from_secs(120), async {
        let (mut ws, _) = connect_async(format!("ws://{addr}{QUERY}")).await.unwrap();
        for block in samples.chunks(2 * RATE * 120 / 1000) {
            let bytes: Vec<u8> = block.iter().flat_map(|s| s.to_le_bytes()).collect();
            ws.send(Message::Binary(bytes.into())).await.unwrap();
            tokio::time::sleep(Duration::from_millis(120)).await;
        }
        ws.send(Message::Text(r#"{"type":"Finalize"}"#.into()))
            .await
            .unwrap();
        let mut texts = [String::new(), String::new()];
        let mut closed = false;
        while let Some(msg) = ws.next().await {
            match msg.unwrap() {
                Message::Text(body) => {
                    let json: serde_json::Value = serde_json::from_str(&body).unwrap();
                    assert!(json.get("error_message").is_none(), "{json}");
                    if let Some(s) = json["channel"]["alternatives"][0]["transcript"].as_str() {
                        let index = json["channel_index"][0].as_u64().unwrap() as usize;
                        assert_eq!(json["channel_index"][1], 2);
                        println!("websocket {index}: {s}");
                        texts[index].push_str(s);
                    }
                }
                Message::Close(_) => {
                    closed = true;
                    break;
                }
                _ => {}
            }
        }
        assert!(closed);
        check(&texts[0], Script::Office);
        check(&texts[1], Script::Travel);
    })
    .await
    .unwrap();
    task.abort();
}

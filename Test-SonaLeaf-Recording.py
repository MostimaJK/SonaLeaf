"""Measure only a deliberately created synthetic SonaLeaf stereo archive. No playback."""
from pathlib import Path
import argparse
import subprocess
import sys

import imageio_ffmpeg
import numpy as np

RATE = 16000
FFMPEG = imageio_ffmpeg.get_ffmpeg_exe()
CMD = [FFMPEG, "-nostdin", "-hide_banner", "-loglevel", "error"]


def examine(mp3):
    # Preserve channel count. Never upmix a mono file into an apparent stereo pass.
    decoded = subprocess.run(
        CMD + ["-f", "mp3", "-i", "pipe:0", "-t", "120", "-ar", str(RATE),
               "-f", "wav", "-acodec", "pcm_s16le", "pipe:1"],
        input=mp3, capture_output=True, check=True, timeout=30
    ).stdout
    import io
    import wave
    with wave.open(io.BytesIO(decoded), "rb") as wav:
        if wav.getnchannels() != 2:
            return "invalid channel count"
        samples = np.frombuffer(wav.readframes(120 * RATE), "<i2").reshape(-1, 2) / 32768.
    n = len(samples) // RATE
    if n < 3:
        return "too short"
    # Evaluate each second independently so cuts or timing jumps cannot
    # cancel opposite phases of the interfering tone across the whole clip.
    chunks = samples[:n * RATE].reshape(n, RATE, 2)
    spectrum = np.abs(np.fft.rfft(chunks[:, :, 1] * np.hanning(RATE), axis=1)) * (4 / RATE)
    wanted = spectrum[:, 437:444].max(axis=1)
    other = spectrum[:, 877:884].max(axis=1)
    mic = np.sqrt(np.mean(chunks[:, :, 0] ** 2, axis=1))
    active = wanted > 0.0002
    print(f"seconds={n} active={active.sum()} target_median={np.median(wanted):.7f} "
          f"other_max={other.max():.7f} mic_rms_max={mic.max():.7f}")
    if np.any(mic > 0.0001):
        return "unexpected microphone channel energy"
    if active.sum() < max(3, int(np.ceil(0.8 * n))):
        return "target missing or intermittent"
    if np.any(other > np.maximum(wanted, 0.0002) / 30):
        return "interfering tone"
    return "pass"


def controls():
    t = np.arange(5 * RATE) / RATE
    a, b = [0.004 * np.sin(2 * np.pi * hz * t) for hz in (440, 880)]
    z = np.zeros_like(a)
    for channels, expected in [
        ((z, a), "pass"),
        ((z, z), "target missing or intermittent"),
        ((z, a + b), "interfering tone"),
        ((z, a + np.where(t < 1, b, 0)), "interfering tone"),
        ((a, z), "unexpected microphone channel energy"),
        ((b, a), "unexpected microphone channel energy"),
        ((a,), "invalid channel count"),
    ]:
        stereo = np.column_stack(channels).astype("<f4").tobytes()
        data = subprocess.run(
            CMD + ["-f", "f32le", "-ar", str(RATE), "-ac", str(len(channels)), "-i", "pipe:0",
                   "-c:a", "libmp3lame", "-b:a", "128k", "-f", "mp3", "pipe:1"],
            input=stereo, capture_output=True, check=True, timeout=15
        ).stdout
        result = examine(data)
        if result != expected:
            raise RuntimeError((result, expected))
        print("control OK:", result)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    group = parser.add_mutually_exclusive_group(required=True)
    group.add_argument("--self-test", action="store_true")
    group.add_argument("--synthetic-mp3", type=Path)
    args = parser.parse_args()
    if args.self_test:
        controls()
    else:
        path = args.synthetic_mp3
        if path.suffix.lower() != ".mp3" or path.stat().st_size > 5 * 1024 * 1024:
            parser.error("Select a short synthetic MP3 under 5 MiB")
        result = examine(path.read_bytes())
        print(result)
        sys.exit(0 if result == "pass" else 1)

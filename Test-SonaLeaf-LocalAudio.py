"""Offline smoke test. Run with Python and optional --long. Uses Edge and synthetic audio only."""

import array
import math
import subprocess
import sys
import tempfile
import wave
from pathlib import Path

from imageio_ffmpeg import get_ffmpeg_exe
from playwright.sync_api import sync_playwright

with (
    tempfile.TemporaryDirectory(
        dir=Path("LocalBuild/Temp").resolve(), prefix="音轨检查 "
    ) as d,
    sync_playwright() as pw,
):
    d = Path(d)
    near = array.array(
        "h",
        [round(8192 * math.sin(2 * math.pi * i * 440 / 16000)) for i in range(16000)],
    )
    far = array.array(
        "h",
        [round(16384 * math.sin(2 * math.pi * i * 660 / 16000)) for i in range(16000)],
    )
    zero = array.array("h", [0] * 16000)
    wav = d / "双声道测试.wav"
    mp3 = d / "周会音轨测试.mp3"
    mono = d / "单声道测试.wav"
    bad = d / "异常.mp3"
    bad.write_bytes(b"bad input" + bytes(500))
    with wave.open(str(wav), "wb") as out:
        out.setparams((2, 2, 16000, 0, "NONE", "not compressed"))
        for i in range(60):
            block = array.array("h", [0] * 32000)
            block[::2] = (
                zero
                if 36 <= i < 49
                else array.array(
                    "h", (int(v * (0.52 + 0.4 * math.cos(i * 0.57))) for v in near)
                )
            )
            block[1::2] = (
                zero
                if 10 <= i < 20
                else array.array(
                    "h", (int(v * (0.52 + 0.4 * math.sin(i * 0.8))) for v in far)
                )
            )
            out.writeframes(block.tobytes())
    with wave.open(str(mono), "wb") as out:
        out.setparams((1, 2, 16000, 0, "NONE", "not compressed"))
        out.writeframes((near * 3).tobytes())
    subprocess.run(
        [
            get_ffmpeg_exe(),
            "-nostdin",
            "-v",
            "error",
            "-i",
            str(wav),
            "-c:a",
            "libmp3lame",
            "-b:a",
            "128k",
            "-write_xing",
            "0",
            str(mp3),
        ],
        check=True,
    )
    browser = pw.chromium.launch(
        channel="msedge",
        headless=True,
        args=["--disable-background-networking", "--no-first-run", "--mute-audio"],
    )
    page = browser.new_page(
        viewport={"width": 912, "height": 726}, reduced_motion="reduce", offline=True
    )
    errors = []
    urls = []
    page.on("pageerror", lambda e: errors.append(str(e)[:160]))
    page.on("request", lambda r: urls.append(r.url.split(":")[0]))
    page.set_default_timeout(6000)
    page.goto(Path("SonaLeaf-首页设计对比.html").resolve().as_uri())
    page.locator(".chartBtn").click()
    page.click(".localOpen")
    picker = page.locator("input[type=file]")
    for f in [wav, mp3, mono, bad, wav]:
        picker.set_input_files(f)
        page.wait_for_selector(".analysisFile .localTitle, .analysisFile [role=alert]")
        if f == bad:
            assert page.locator("[role=alert]").count()
            print("invalid input rejected")
            continue
        print(f.suffix, "analyzed", len(errors), "page errors")
        assert not page.locator("[role=alert]").count()
        page.wait_for_selector(".realGraph svg")
        page.wait_for_function("document.querySelector('audio').readyState>=1")
        assert page.evaluate("document.querySelector('audio').paused")
        if f == mono:
            assert page.locator(
                ".quietList button"
            ).count() == 0 and "单声道" in page.inner_text(".readouts")
            print("mono passed")
            continue
        assert page.locator(".quietList button").count() == 2
        page.locator(".quietList button").first.click()
        page.wait_for_function('document.querySelector("audio").currentTime>=9')
        sec = page.evaluate('document.querySelector("audio").currentTime')
        assert 10 <= sec <= 11
        print("seek", sec)
        assert "右声道" in page.locator(".quietList button").first.inner_text()
        page.locator(".lineHit input").focus()
        page.keyboard.press("ArrowRight")
        assert page.evaluate('document.querySelector("audio").currentTime') > sec
        page.keyboard.press("Tab")
        if f == mp3:
            page.evaluate("document.activeElement.blur()")
            page.locator("#app").screenshot(path="LocalBuild/screens/real-track.png")
            page.set_viewport_size({"width": 390, "height": 747})
            page.wait_for_timeout(120)
            assert page.evaluate("document.documentElement.scrollWidth") <= 390
            page.set_viewport_size({"width": 912, "height": 726})
        if f == wav:
            assert "无信号" in page.inner_text(".readouts")
            assert (
                "00:00:10 – 00:00:20"
                in page.locator(".quietList button").first.inner_text()
            )
            assert (
                "00:00:36 – 00:00:49"
                in page.locator(".quietList button").last.inner_text()
            )
        page.evaluate(
            "async()=>{const a=document.querySelector('audio');a.muted=true;await a.play()}"
        )
        page.wait_for_function(
            'document.querySelector("audio").currentTime>' + str(sec + 1.12)
        )
        page.evaluate("document.querySelector('audio').pause()")
    page.click(".backHome")
    page.wait_for_selector(".barRegion svg")
    assert not page.locator("audio").count()
    if "--long" in sys.argv:
        # Use sliced Blob references for the long recording. No 2-hour file on disk.
        page.wait_for_selector(".localOpen")
        page.click(".localOpen")
        picker.set_input_files(mp3)
        page.wait_for_selector(".analysisFile .localTitle")
        page.evaluate("""async () => {
   const f=await (await fetch(document.querySelector('audio').src)).blob()
   const head=new Uint8Array(await f.slice(0,10).arrayBuffer())
   const off=head[0]===73 && head[1]===68 && head[2]===51 ? 10+head.slice(6,10).reduce((a,v)=>a*128+v,0) : 0
   const data=f.slice(off), file=new File(Array(120).fill(data),'两小时压力样本.mp3',{type:'audio/mpeg'})
   const set=new DataTransfer(); set.items.add(file)
   const input=document.querySelector('input[type=file]')
   input.files=set.files
   input.dispatchEvent(new Event('change',{bubbles:true}))
  }""")
        page.wait_for_selector(
            ".localTitle, .analysisFile [role=alert]", timeout=120000
        )
        assert "02:00:" in page.inner_text(".localTitle"), ascii(
            page.inner_text(".analysisFile")[:220]
        )
        assert page.locator(".quietList button").count() == 160
        page.wait_for_selector(".realGraph svg")
        print("2h Blob, time and 160 selectable quiet intervals confirmed")
        page.click(".backHome")
        page.wait_for_selector(".barRegion svg")
    print("requests", set(urls), "errors", errors)
    assert not errors and not (set(urls) - {"file", "blob", "data"})
    browser.close()
    print("PASS")

# Windows-only offline fixture. Never opens an input or output device.
param([string]$Package = 'SonaLeaf', [switch]$FixtureOnly)
$ErrorActionPreference = 'Stop'
if ($Package -notmatch '^[a-zA-Z0-9_-]+$') { throw 'Expected a package directory name' }
& "$PSScriptRoot\Build-SonaLeaf.ps1" -CheckSpace
$base = Join-Path $PSScriptRoot 'LocalBuild'
$model = Get-Item -LiteralPath "$base\$Package\Models\stt\ggml-tiny-q8_0.bin"
if ($model.Length -ne 43537433) { throw "Expected the multilingual Whisper Tiny Q8 model" }
$root = (New-Item -ItemType Directory -Force -Path "$base\Temp\中文 双轨验收").FullName
$env:TEMP = $root
$env:TMP = $root
$env:KLEIN_TEST_VOICES = $root
$env:ANARLOG_WHISPER_MODEL = $model.FullName
$env:ANLG_WHISPER_DEBUG = '0'
$env:CARGO_TARGET_DIR = Join-Path $base 'cn-check'
$env:Path = "$HOME\.cargo\bin;$PSScriptRoot\.sonaleaf-tools\cmake\data\bin;$env:Path"
$env:LIBCLANG_PATH = "$PSScriptRoot\.sonaleaf-tools\clang\native"
$env:CMAKE_POLICY_VERSION_MINIMUM = '3.5'
$env:CARGO_INCREMENTAL = '0'
$env:CARGO_PROFILE_DEV_DEBUG = '0'
$env:RUSTUP_TOOLCHAIN = 'stable'
Add-Type -AssemblyName System.Speech
function Write-SonaLeafTestVoice([string]$FileName, [string]$Text, [string]$Preferred) {
    $voice = [System.Speech.Synthesis.SpeechSynthesizer]::new()
    try {
        $available = @($voice.GetInstalledVoices() | Where-Object {
            $_.Enabled -and $_.VoiceInfo.Culture.Name -eq 'zh-CN'
        } | ForEach-Object { $_.VoiceInfo.Name })
        if (!$available.Count) { throw 'An installed Chinese SAPI voice is required.' }
        $name = if ($available -contains $Preferred) { $Preferred } else { $available[0] }
        $voice.SelectVoice($name)
        $format = [System.Speech.AudioFormat.SpeechAudioFormatInfo]::new(16000, 16, 1)
        $voice.SetOutputToWaveFile((Join-Path $root $FileName), $format)
        $voice.Speak($Text)
        Write-Output "$FileName  $name  $Text"
    } finally {
        $voice.Dispose()
    }
}
Write-SonaLeafTestVoice 'near.wav' '大家好，今天我们开会讨论一下明天的工作计划。明天上午十点，在会议室开会。' 'Microsoft Huihui Desktop'
Write-SonaLeafTestVoice 'far.wav' '欢迎来到北京。北京的天气非常好，今天阳光明媚，我们一起去公园散步。' 'Microsoft Kangkang'
if ($FixtureOnly) { return }
Push-Location $PSScriptRoot
try {
    cargo test --locked -j 4 -p transcribe-whisper-local --test klein_mandarin -- --ignored --nocapture --test-threads=1
    if ($LASTEXITCODE -ne 0) { throw 'Mandarin track test failed' }
} finally { Pop-Location }

param([switch]$Test, [switch]$AudioTest, [switch]$InputTest, [switch]$StorageTest, [switch]$QuotaTest, [switch]$SilentTest,
      [switch]$CheckSpace, [switch]$DesktopOnly, [switch]$ArchiveTest, [ValidateRange(1, 1024)][int]$MinimumFreeGiB = 25)
$ErrorActionPreference = 'Stop'

# Recheck before each Cargo invocation, including transitions between workspaces.
# This is a preflight estimate, not a quota on a running compiler.
function Assert-SonaLeafBuildSpace {
    $drive = [IO.DriveInfo]::new([IO.Path]::GetPathRoot($PSScriptRoot))
    $available = $drive.AvailableFreeSpace
    $status = '{0} free: {1:N2} GiB. Build threshold: {2} GiB.' -f $drive.Name, ($available / 1GB), $MinimumFreeGiB
    if ($available -lt ($MinimumFreeGiB * 1GB)) {
        throw "$status Skipping build. No automatic cleanup."
    }
    if ($CheckSpace) { Write-Output $status }
}
Assert-SonaLeafBuildSpace
if ($CheckSpace) { return }

$env:Path = "$HOME\.cargo\bin;$PSScriptRoot\.sonaleaf-tools\cmake\data\bin;$env:Path"
if (Test-Path "$PSScriptRoot\.sonaleaf-tools\clang\native\libclang.dll") {
    $env:LIBCLANG_PATH = "$PSScriptRoot\.sonaleaf-tools\clang\native"
}
$env:CMAKE_POLICY_VERSION_MINIMUM = "3.5"
$env:CARGO_NET_GIT_FETCH_WITH_CLI = "true"
$env:CARGO_PROFILE_DEV_DEBUG = "0"
# Both Cargo workspaces share the project drive. Avoid retaining several
# generations of desktop and test object files between portable builds.
$env:CARGO_INCREMENTAL = "0"
$env:RUSTUP_TOOLCHAIN = "stable"
$scratch=New-Item -ItemType Directory -Force "$PSScriptRoot\LocalBuild\Temp"
$env:TEMP=$scratch.FullName
$env:TMP=$scratch.FullName
if ($ArchiveTest) {
    Push-Location $PSScriptRoot
    try {
        Assert-SonaLeafBuildSpace
        cargo test --locked -j 4 --lib -p listener-core -- --ignored --test-threads=1 --nocapture klein_process_tree_to_archive
        if ($LASTEXITCODE -ne 0) { throw "Process tree archive test failed" }
    } finally { Pop-Location }
    if (!$StorageTest -and !$InputTest -and !$Test -and !$AudioTest -and !$QuotaTest -and !$SilentTest) { return }
}
if ($StorageTest) {
    Push-Location $PSScriptRoot
    try {
        Assert-SonaLeafBuildSpace
        cargo test --lib --locked -p sonaleaf-cli -j 4 -- portable::klein_portable
        if ($LASTEXITCODE -ne 0) { throw "Recording storage tests failed" }
    } finally { Pop-Location }
    if (!$InputTest -and !$Test -and !$AudioTest -and !$QuotaTest -and !$SilentTest) { return }
}
if ($InputTest) {
    Push-Location $PSScriptRoot
    try {
        Assert-SonaLeafBuildSpace
        cargo test --lib --locked -p audio-actual -j 4 -- klein_loopback_ klein_pinned_mic capture::recovery:: capture::stream::tests::channel_failure speaker::windows::tests::endpoint_follower
        if ($LASTEXITCODE -ne 0) { throw "Input recovery tests failed" }
    } finally { Pop-Location }
    if (!$Test -and !$AudioTest -and !$QuotaTest -and !$SilentTest) { return }
}
if ($QuotaTest) {
    Push-Location $PSScriptRoot
    try {
        Assert-SonaLeafBuildSpace
        cargo test --locked -p mp3 --lib --test klein_quota --test mono_segments -j 2
        if ($LASTEXITCODE -ne 0) { throw "MP3 quota tests failed" }
    } finally { Pop-Location }
}
Push-Location "$PSScriptRoot\apps\desktop"
try {
    if ($SilentTest) {
        Push-Location $PSScriptRoot
        try {
            Assert-SonaLeafBuildSpace
            cargo test --locked -j 4 --lib -p detect --features mic,list -- mic::windows::tests:: windows_meeting_process_names
            if ($LASTEXITCODE -ne 0) { throw "Meeting detector tests failed" }
        } finally { Pop-Location }
        Assert-SonaLeafBuildSpace
        cargo test --locked -j 4 --lib -- --ignored --test-threads=1 --nocapture klein_silent_process_exit klein_process_loopback
        if ($LASTEXITCODE -ne 0) { throw "Silent process loopback tests failed" }
        if (!$Test -and !$AudioTest -and !$QuotaTest) { return }
    }
    if ($QuotaTest) {
        Assert-SonaLeafBuildSpace
        cargo test --locked -j 4 --lib -- --ignored --test-threads=1 --nocapture klein_runtime_quota
        if ($LASTEXITCODE -ne 0) { throw "Runtime quota tests failed" }
        if (!$Test -and !$AudioTest) { return }
    }
    if ($AudioTest) {
        Assert-SonaLeafBuildSpace
        cargo test --locked -j 4 --lib -- --ignored --test-threads=1 --nocapture --skip klein_runtime_quota klein_audio_test
    } elseif ($Test) {
        Assert-SonaLeafBuildSpace
        cargo test --locked -j 4 --lib -- klein_stt_endpoint_ transcribe_now_without_a_provider_choice transcription_falling_back_from_zoom canonical_provider_settings_cloud_admission meeting::provider::tests::custom_gateway_ meeting::provider::tests::overloaded_and_rate_limited_requests meeting::provider::tests::litellm_failures klein_summary_scope_ small_context_models_summarize_hour_long_meetings klein_reminder_ klein_history_ workspace::open_note::versions::tests:: context_preview_preserves_rows summaries_reject_notes_active_capture uploaded_audio_is_imported_catalogued tab_menu_offers_clear_transcript_when_idle klein_source_ klein_mixer_ klein_home_ capture_updates_follow_shipping_session_modes_and_warnings lost_channels_are_health_warnings_that_still_mark_recovery klein_portable klein_local_defaults local_startup_is_idempotent registry_orders_notices a_fresh_install_keeps_telemetry_off storage_move_checks meeting::automation::notify:: meeting::automation::detect:: recording_without_transcription recovering_an_audio_only_capture model_file_rejects default_model_picker_takes custom_llm_discovers speaker_only_import resuming_listening_on_canonical meeting::speaker::tests:: product::local::whisper::tests:: whisper_saves_a_downloaded workspace::open_note::summary::tests:: a_new_recording_opens home_shows_its_shortcuts earlier_chunk_repair unrecovered_audio_source inherited_repair batch_fallback_during meeting::litellm::tests:: native_streaming_capture_saves canonical_context_http_stream reversing_a_tab_switch klein_tabs_ the_recording_shortcut_stops locking_the_app_cancels_a_pending_start a_recording_deleted_before_it_starts_never_records quad_corner_radii_clamp klein_setup_ product::navigation::tests:: searching_for_webhooks_opens_integrations_advanced_group klein_tracks_ playback_centers_both stereo_waveform_is playback_applies_all playback_rate_labels --test-threads=3
    } else {
        Assert-SonaLeafBuildSpace
        cargo build --locked --bin desktop-gpui -j 5
    }
    if ($LASTEXITCODE -ne 0) { throw "Cargo failed ($LASTEXITCODE)" }
} finally { Pop-Location }

if (!$Test -and !$AudioTest -and !$DesktopOnly) {
    Push-Location $PSScriptRoot
    try {
        Assert-SonaLeafBuildSpace
        cargo build --locked -p sonaleaf-cli -j 4
        if ($LASTEXITCODE -ne 0) { throw "CLI build failed" }
    } finally { Pop-Location }
}

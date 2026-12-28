use super::*;
mod mixer;
mod preflight;
mod signal;
use crate::platform::context_menu;
use anlg_audio_actual::RecordingSource;
#[cfg(test)]
use anlg_audio_actual::configure_recording;
pub(crate) use mixer::Mixer;
pub(super) use mixer::MixerPopup;
pub(super) use preflight::Preflight;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use windows::{
    Win32::{
        Foundation::{HANDLE, HWND, LPARAM, WAIT_TIMEOUT},
        System::Threading::{
            OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
            PROCESS_SYNCHRONIZE, QueryFullProcessImageNameW, WaitForSingleObject,
        },
        UI::WindowsAndMessaging::{
            EnumWindows, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible,
        },
    },
    core::{BOOL, PWSTR},
};

// A saved name only affects menu ordering. Always require a fresh, live process handle.
#[derive(Clone)]
struct Choice {
    input: Option<String>,
    name: String,
    label: String,
    source: RecordingSource,
}
type Candidates = std::collections::BTreeMap<u32, Choice>;

// A display hint only. Never use a friendly name to select a process or widen capture.
fn meeting_name(name: &str) -> Option<&'static str> {
    match name.to_ascii_lowercase().as_str() {
        "wemeetapp.exe" | "wemeet.exe" => Some("腾讯会议"),
        "voovmeeting.exe" => Some("VooV Meeting"),
        "zoom.exe" | "zoomworkplace.exe" => Some("Zoom"),
        _ => None,
    }
}

fn media(name: &str) -> Option<(&'static str, &'static str)> {
    Some(match name.to_ascii_lowercase().as_str() {
        "chrome.exe" => ("Google Chrome", "浏览器"),
        "msedge.exe" => ("Microsoft Edge", "浏览器"),
        "firefox.exe" => ("Firefox", "浏览器"),
        "brave.exe" => ("Brave", "浏览器"),
        "opera.exe" => ("Opera", "浏览器"),
        "vivaldi.exe" => ("Vivaldi", "浏览器"),
        "qqbrowser.exe" => ("QQ 浏览器", "浏览器"),
        "cloudmusic.exe" | "cloudmusicx.exe" => ("网易云音乐", "音乐"),
        "qqmusic.exe" => ("QQ 音乐", "音乐"),
        "spotify.exe" => ("Spotify", "音乐"),
        "kugou.exe" => ("酷狗音乐", "音乐"),
        "kuwomusic.exe" => ("酷我音乐", "音乐"),
        "vlc.exe" => ("VLC", "播放器"),
        "potplayermini64.exe" | "potplayermini.exe" => ("PotPlayer", "播放器"),
        "bilibili.exe" => ("哔哩哔哩", "视频"),
        "douyin.exe" => ("抖音", "视频"),
        _ => return None,
    })
}

#[cfg(test)]
fn ordered(rows: Candidates, playing: &[u32], last: &str) -> Vec<Choice> {
    ranked(rows, playing, playing, last)
}
fn ranked(rows: Candidates, playing: &[u32], active_sessions: &[u32], last: &str) -> Vec<Choice> {
    let mut options: Vec<_> = rows
        .into_iter()
        .map(|(pid, mut choice)| {
            let active = playing.contains(&pid);
            let recent = !last.is_empty() && choice.name.eq_ignore_ascii_case(last);
            let meeting = meeting_name(&choice.name);
            if let Some(app) = meeting {
                choice.label = format!("{app} · {}", choice.label);
            }
            if recent {
                choice.label = format!("上次使用 · {}", choice.label);
            }
            if !active && active_sessions.contains(&pid) {
                choice.label = format!("音频会话 · {}", choice.label);
            }
            if active {
                choice.label = format!("正在播放 · {}", choice.label);
            }
            (
                (
                    !active,
                    !active_sessions.contains(&pid),
                    meeting.is_none(),
                    media(&choice.name).is_none(),
                    !recent,
                    choice.name.to_lowercase(),
                    pid,
                ),
                choice,
            )
        })
        .collect();
    options.sort_by(|a, b| a.0.cmp(&b.0));
    options.into_iter().map(|(_, choice)| choice).collect()
}
fn preselect(
    sources: &[Choice],
    triggers: &[String],
    playing: &[u32],
    capturing: &[u32],
) -> Option<usize> {
    let [app] = triggers else {
        return None;
    };
    if app.trim().is_empty() {
        return None;
    }
    let mut matches = sources.iter().enumerate().filter(|(_, choice)| {
        choice
            .name
            .to_ascii_lowercase()
            .trim_end_matches(".exe")
            .eq_ignore_ascii_case(app)
            && matches!(&choice.source, RecordingSource::Application(_, live) if live())
    });
    let (index, choice) = matches.next()?;
    if matches.next().is_some() {
        return None;
    }
    match &choice.source {
        RecordingSource::Application(pid, _)
            if playing.contains(pid) && capturing.contains(pid) =>
        {
            Some(index)
        }
        _ => None,
    }
}

fn remembered_path() -> Option<std::path::PathBuf> {
    let path = crate::portable::root().ok()?.join("last-application.txt");
    crate::portable::reject_link(&path).ok()?;
    Some(path)
}

unsafe extern "system" fn collect(hwnd: HWND, param: LPARAM) -> BOOL {
    // EnumWindows calls us synchronously, on the caller's thread.
    let rows = unsafe { &mut *(param.0 as *mut Candidates) };
    let mut pid = 0;
    let mut title = [0u16; 96];
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0
            || pid == std::process::id()
            || rows.contains_key(&pid)
            || !IsWindowVisible(hwnd).as_bool()
            || GetWindowTextW(hwnd, &mut title) == 0
        {
            return BOOL(1);
        }
        add_pid(rows, pid, &title);
    }
    BOOL(1)
}

fn add_pid(rows: &mut Candidates, pid: u32, title: &[u16]) {
    if pid == 0 || pid == std::process::id() || rows.contains_key(&pid) {
        return;
    }
    unsafe {
        let Ok(raw) = OpenProcess(
            PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION,
            false,
            pid,
        ) else {
            return;
        };
        let handle = OwnedHandle::from_raw_handle(raw.0);
        let mut path = [0u16; 1024];
        let mut len = path.len() as u32;
        if QueryFullProcessImageNameW(raw, PROCESS_NAME_WIN32, PWSTR(path.as_mut_ptr()), &mut len)
            .is_err()
        {
            return;
        }
        let path = String::from_utf16_lossy(&path[..len as usize]);
        let name = path.rsplit('\\').next().unwrap_or(&path);
        let label = format!(
            "{name}  ·  {pid}    {}",
            String::from_utf16_lossy(title)
                .trim_end_matches('\0')
                .chars()
                .take(34)
                .collect::<String>()
        );
        let live = std::sync::Arc::new(move || {
            WaitForSingleObject(HANDLE(handle.as_raw_handle()), 0) == WAIT_TIMEOUT
        });
        rows.insert(
            pid,
            Choice {
                input: None,
                name: name.to_owned(),
                label,
                source: RecordingSource::Application(pid, live),
            },
        );
    }
}

fn scan_sources() -> (Vec<Choice>, Vec<u32>, bool) {
    let mut rows = Candidates::new();
    let windows = unsafe {
        EnumWindows(
            Some(collect),
            LPARAM((&mut rows as *mut Candidates) as isize),
        )
    };
    let audio = anlg_detect::list_playing_pids();
    let complete = windows.is_ok() && audio.is_ok();
    let playing = audio.unwrap_or_default();
    for &pid in &playing {
        add_pid(&mut rows, pid, &[]);
    }
    let last = remembered_path()
        .and_then(|path| std::fs::read_to_string(path).ok())
        .unwrap_or_default();
    let peaks = signal::audible();
    let roots = signal::roots(&rows, &playing);
    let root = |pid: &u32| roots.get(pid).copied().unwrap_or(*pid);
    let active = playing.iter().map(root).collect::<Vec<_>>();
    let heard = playing
        .iter()
        .filter(|id| peaks.contains(*id))
        .map(root)
        .collect::<Vec<_>>();
    for id in roots.keys() {
        rows.remove(id);
    }
    let sources = ranked(rows, &heard, &active, &last);
    (sources, playing, complete)
}

impl ApplicationView {
    pub(super) fn recording_busy(&self, cx: &gpui::App) -> bool {
        let workspace = self.workspace.read(cx);
        if self
            .pending_starts
            .iter()
            .any(|(id, _)| !workspace.undo_offered(id))
        {
            return true;
        }
        let Some(services) = &self.services else {
            return false;
        };
        let update = services.capture.take_update(u64::MAX);
        match update.phase {
            Phase::Loading => !update
                .session
                .as_ref()
                .is_some_and(|id| workspace.undo_offered(id)),
            Phase::Listening | Phase::Finalizing => true,
            _ => false,
        }
    }

    pub(super) fn prepare_memo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.mixer_popup.is_some()
            || self.preflight.is_some()
            || self.recording_busy(cx)
            || self.shutdown_begun()
            || self.writers_paused
            || lock::is_gated(cx)
        {
            return;
        }
        self.show_preflight(
            None,
            Choice {
                input: None,
                name: String::new(),
                label: String::new(),
                source: RecordingSource::Microphone,
            },
            true,
            window,
            cx,
        );
    }

    pub(super) fn prepare_detected_note(
        &mut self,
        triggers: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.mixer_popup.is_some()
            || self.preflight.is_some()
            || self.recording_busy(cx)
            || self.shutdown_begun()
            || self.writers_paused
            || lock::is_gated(cx)
            || self.workspace.read(cx).is_creating()
            || context_menu::NativeMenu::active(cx)
        {
            return;
        }
        if triggers.is_empty() {
            return self.open_shortcut_mixer(window, cx);
        }
        self.choose_for_apps(None, true, triggers, window, cx);
    }

    fn abandon_source(&mut self, session: Option<&SessionId>, cx: &mut Context<Self>) {
        if let Some(id) = session {
            self.start_answered(id, cx);
        }
    }

    fn start_new_selection(&mut self, choice: Choice, mic: bool, cx: &mut Context<Self>) {
        if self.writers_paused
            || self.shutdown_begun()
            || lock::is_gated(cx)
            || self.product.is_some()
            || self.recording_busy(cx)
            || self.workspace.read(cx).is_creating()
        {
            return;
        }
        let gate = lock::times_gated(cx);
        let (created, answer) = futures::channel::oneshot::channel();
        self.workspace.update(cx, |view, cx| {
            view.create_note(false, Some(created), "".into(), cx)
        });
        cx.spawn(async move |this, cx| {
            let Ok(id) = answer.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                if gate != lock::times_gated(cx)
                    || this.product.is_some()
                    || this.preflight.is_some()
                    || this.writers_paused
                    || !this
                        .workspace
                        .update(cx, |workspace, cx| workspace.begin_confirmed_start(&id, cx))
                {
                    return;
                }
                this.start_selected(id, choice, mic, cx);
            });
        })
        .detach();
    }

    pub(super) fn choose_recording_source(
        &mut self,
        session: SessionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.choose_with_mic(Some(session), true, window, cx);
    }

    fn choose_with_mic(
        &mut self,
        session: Option<SessionId>,
        mic: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.choose_for_apps(session, mic, Vec::new(), window, cx);
    }

    fn choose_for_apps(
        &mut self,
        session: Option<SessionId>,
        mic: bool,
        triggers: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.mixer_popup.is_some()
            || self.preflight.is_some()
            || self.recording_busy(cx)
            || context_menu::NativeMenu::active(cx)
        {
            self.abandon_source(session.as_ref(), cx);
            return;
        }
        let guard = context_menu::NativeMenu::begin(cx);
        let gate = lock::times_gated(cx);
        let work = cx.background_executor().spawn(async move {
            let (sources, playing, complete) = scan_sources();
            let suggested = if triggers.is_empty() {
                None
            } else {
                let capturing = anlg_detect::list_capturing_pids().unwrap_or_default();
                preselect(&sources, &triggers, &playing, &capturing)
            };
            (sources, suggested, !triggers.is_empty(), complete)
        });
        cx.spawn_in(window, async move |this, cx| {
            let (mut sources, suggested, reminder, complete) = work.await;
            drop(guard);
            let _ = this.update_in(cx, |this, window, cx| {
                if gate != lock::times_gated(cx) || this.product.is_some()
                    || this.mixer_popup.is_some() || this.preflight.is_some() || this.writers_paused {
                    this.abandon_source(session.as_ref(), cx);
                    return;
                }
                if reminder {
                    if this.product.is_some() || this.preflight.is_some() || this.writers_paused
                        || this.recording_busy(cx)
                        || lock::is_gated(cx) || this.shutdown_begun() { return; }
                    if let Some(index) = suggested
                        && matches!(&sources[index].source, RecordingSource::Application(_, live) if live()) {
                        this.show_preflight(session, sources.remove(index), mic, window, cx);
                        return;
                    }
                }
                this.show_mixer_popup(session, sources, mic, complete && !reminder, window, cx)
            });
        })
        .detach();
    }

    fn start_selected(
        &mut self,
        session: SessionId,
        choice: Choice,
        mic: bool,
        cx: &mut Context<Self>,
    ) {
        let Choice { name, source, .. } = choice;
        if lock::is_gated(cx) || self.recording_busy(cx) || self.shutdown_begun() {
            self.start_answered(&session, cx);
            return;
        }
        self.source_watch = None;
        if let RecordingSource::Application(_, live) = &source {
            if !live() {
                self.status(
                    ("目标应用已退出，请重新选择录音来源。".to_owned(), "zh"),
                    cx,
                );
                self.start_answered(&session, cx);
                return;
            }
            if let Some(path) = remembered_path() {
                if let Err(error) = anlg_storage::fs::atomic_write(&path, &name) {
                    tracing::warn!(%error,"Could not remember application");
                }
            }
            self.watch_recording_target(session.clone(), live.clone(), cx);
        }
        anlg_audio_actual::configure_inputs(source, mic, choice.input);
        self.dispatch_meeting(
            MeetingIntent::Start {
                session_id: session,
            },
            cx,
        );
    }

    fn watch_recording_target(
        &mut self,
        session: SessionId,
        live: std::sync::Arc<dyn Fn() -> bool + Send + Sync>,
        cx: &mut Context<Self>,
    ) {
        self.source_watch = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(500))
                    .await;
                let keep = this.update(cx, |this, cx| {
                    if this.closing || this.drained {
                        return false;
                    }
                    let pending = this.pending_starts.iter().any(|(id, _)| id == &session);
                    let active = this.recording_in_progress()
                        && this.services.as_ref().is_some_and(|s| {
                            s.capture.take_update(u64::MAX).session.as_ref() == Some(&session)
                        });
                    if !active && !pending {
                        return false;
                    }
                    if live() {
                        return true;
                    }
                    if pending && !active {
                        if let Some(services) = &this.services {
                            services.capture.cancel_start(&session);
                        }
                    } else {
                        this.dispatch_meeting(
                            MeetingIntent::Stop {
                                sessions: vec![session.clone()],
                            },
                            cx,
                        );
                    }
                    this.status(
                        (
                            "所选应用已退出，录音已请求停止。重新选择应用可继续记录。".to_owned(),
                            "zh",
                        ),
                        cx,
                    );
                    false
                });
                if !matches!(keep, Ok(true)) {
                    break;
                }
            }
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Run alone: the Windows source selection is shared by the whole process.
    #[tokio::test]
    #[ignore = "Silent Windows process loopback test; no mic or system capture"]
    async fn klein_silent_process_exit() {
        use anlg_audio_actual::SpeakerInput;
        use futures_util::StreamExt;
        use std::io::Read;
        use std::os::windows::process::CommandExt;
        use std::process::{Command, Stdio};
        use std::time::{Duration, Instant};

        if std::env::var_os("KLEIN_SILENT_CHILD").is_some() {
            // EOF also releases this child if a parent assertion fails.
            std::io::stdin().read_to_end(&mut Vec::new()).unwrap();
            return;
        }
        let spawn = || {
            Command::new(std::env::current_exe().unwrap())
                .args(["--ignored", "klein_silent_process_exit"])
                .env("KLEIN_SILENT_CHILD", "1")
                .stdin(Stdio::piped())
                .creation_flags(0x08000000)
                .spawn()
                .unwrap()
        };
        let select = |pid| {
            let mut rows = Candidates::new();
            add_pid(&mut rows, pid, &[]);
            let target = rows.remove(&pid).expect("open child process");
            configure_recording(target.source.clone(), false);
            target
        };
        let mut first = spawn();
        let chosen = select(first.id());
        let RecordingSource::Application(_, live) = &chosen.source else {
            panic!()
        };
        assert!(live());
        let mut stream = SpeakerInput::new().unwrap().stream().unwrap();
        tokio::time::sleep(Duration::from_millis(300)).await;
        drop(first.stdin.take());
        assert!(first.wait().unwrap().success());
        assert!(!live());
        let now = Instant::now();
        tokio::time::timeout(Duration::from_secs(2), async {
            while let Some(sample) = stream.next().await {
                assert_eq!(sample, 0.);
            }
        })
        .await
        .expect("dead target must end even without audio packets");
        drop(stream);
        println!("Silent process exit to EOF: {:?}", now.elapsed());
        let mut second = spawn();
        assert!(!live());
        assert!(SpeakerInput::new().unwrap().stream().is_err());
        let replacement = select(second.id());
        assert_eq!(replacement.name, chosen.name);
        let reopened = SpeakerInput::new().unwrap().stream().unwrap();
        drop(reopened);
        configure_recording(RecordingSource::Microphone, true);
        drop(second.stdin.take());
        assert!(second.wait().unwrap().success());
        println!("Stale process rejected, explicit reselection succeeded");
    }
    #[test]
    fn klein_source_reminder_requires_unique_live_duplex_process() {
        let app = |pid, live| Choice {
            input: None,
            name: "Zoom.EXE".into(),
            label: String::new(),
            source: RecordingSource::Application(pid, Arc::new(move || live)),
        };
        let zoom = ["zoom".to_string()];
        let choose = |rows: &[Choice]| preselect(rows, &zoom, &[15], &[15]);
        assert_eq!(choose(&[app(15, true)]), Some(0));
        assert_eq!(choose(&[app(15, false)]), None);
        assert_eq!(choose(&[app(15, true), app(42, true)]), None);
        assert_eq!(preselect(&[app(15, true)], &zoom, &[15], &[13]), None);
        assert_eq!(preselect(&[app(15, true)], &zoom, &[13], &[15]), None);
        assert_eq!(
            preselect(&[app(15, true)], &["zoomx".into()], &[15], &[15]),
            None
        );
        assert_eq!(preselect(&[app(15, true)], &[], &[15], &[15]), None);
    }

    #[test]
    fn klein_source_meeting_hint_preserves_identity_and_requires_active_audio_for_priority() {
        let choices = ordered(
            [
                (1, "Audio.exe"),
                (2, "WeMeetApp.EXE"),
                (3, "wemeetapp.exe"),
                (4, "Another.exe"),
            ]
            .into_iter()
            .map(|(pid, name)| {
                (
                    pid,
                    Choice {
                        input: None,
                        name: name.to_owned(),
                        label: format!("{name} · {pid}"),
                        source: RecordingSource::Application(pid, std::sync::Arc::new(|| true)),
                    },
                )
            })
            .collect(),
            &[1, 3],
            "",
        );
        assert_eq!(choices[0].label, "正在播放 · 腾讯会议 · wemeetapp.exe · 3");
        assert_eq!(choices[1].name, "Audio.exe");
        assert_eq!(choices[2].name, "WeMeetApp.EXE");
        assert!(matches!(
            choices[0].source,
            RecordingSource::Application(3, _)
        ));
        assert_eq!(meeting_name("notwemeetapp.exe"), None);
        assert_eq!(preselect(&choices, &["wemeetapp".into()], &[3], &[3]), None);
    }

    #[test]
    fn klein_source_rank_audible_session_meeting_media_other() {
        let rows = [
            "aaa.exe",
            "qqmusic.exe",
            "chrome.exe",
            "Zoom.exe",
            "bbb.exe",
            "msedge.exe",
        ]
        .into_iter()
        .enumerate()
        .map(|(i, name)| {
            let pid = (i + 1) as u32;
            (
                pid,
                Choice {
                    input: None,
                    name: name.into(),
                    label: name.into(),
                    source: RecordingSource::Application(pid, std::sync::Arc::new(|| true)),
                },
            )
        })
        .collect();
        let choices = ranked(rows, &[6], &[5, 6], "qqmusic.exe");
        assert_eq!(
            choices.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(),
            [
                "msedge.exe",
                "bbb.exe",
                "Zoom.exe",
                "qqmusic.exe",
                "chrome.exe",
                "aaa.exe"
            ]
        );
        assert!(choices[0].label.starts_with("正在播放"));
        assert!(choices[1].label.starts_with("音频会话"));
        assert_eq!(media("CloudMusic.EXE").unwrap().0, "网易云音乐");
    }

    #[test]
    fn klein_source_active_and_recent_use_live_pids() {
        let mut rows = Candidates::new();
        for (pid, name) in [
            (1, "a.exe"),
            (82, "zoom.exe"),
            (37, "zoom.exe"),
            (6, "b.exe"),
        ] {
            rows.insert(
                pid,
                Choice {
                    input: None,
                    name: name.into(),
                    label: pid.to_string(),
                    source: RecordingSource::Application(pid, std::sync::Arc::new(|| true)),
                },
            );
        }
        let choices = ordered(rows, &[6, 82], "Zoom.exe");
        let pids: Vec<_> = choices
            .into_iter()
            .map(|choice| match choice.source {
                RecordingSource::Application(pid, _) => pid,
                _ => panic!("unexpected source"),
            })
            .collect();
        assert_eq!(pids, [82, 6, 37, 1]);
    }
}

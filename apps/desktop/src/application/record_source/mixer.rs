//! A single source selector for the home page, shortcuts and existing notes.
//! Discovery inspects process/session metadata only. No capture stream is
//! opened until the user explicitly chooses a test or starts a recording.
use super::*;
use crate::product::controls;
use crate::ui::{
    a11y::Accessible,
    components::{Button, ButtonVariant},
    input::{InputEvent, TextInput},
    theme::{MEDIUM, Theme},
};
use gpui::{AnyElement, EventEmitter, FontWeight, SharedString, px};

const MODE_SPRING: gpui::SpringConfig = gpui::SpringConfig {
    stiffness: 484.,
    damping: 44.,
    mass: 1.,
};

fn pid(choice: &Choice) -> u32 {
    match choice.source {
        RecordingSource::Application(id, _) => id,
        _ => 0,
    }
}
fn live(choice: &Choice) -> bool {
    !matches!(&choice.source,RecordingSource::Application(_,alive) if !alive())
}
fn system() -> Choice {
    Choice {
        input: None,
        source: RecordingSource::System,
        name: String::new(),
        label: String::new(),
    }
}
fn friendly(choice: &Choice) -> String {
    if pid(choice) == 0 {
        return "全部电脑声音".into();
    }
    let name = choice.name.as_str();
    if let Some(app) = meeting_name(name) {
        return app.to_owned();
    }
    if let Some((label, _)) = media(name) {
        return label.to_owned();
    }
    match name.to_ascii_lowercase().as_str() {
        "msedge.exe" => "Microsoft Edge".into(),
        "chrome.exe" => "Google Chrome".into(),
        "firefox.exe" => "Firefox".into(),
        "wechat.exe" | "weixin.exe" => "微信".into(),
        "wxwork.exe" => "企业微信".into(),
        _ => name.strip_suffix(".exe").unwrap_or(name).to_owned(),
    }
}
fn playing(choice: &Choice) -> bool {
    choice.label.starts_with("正在播放")
}

#[derive(Clone)]
enum Selection {
    Scanning,
    Choose,
    All,
    App(Choice, bool),
}

impl Selection {
    fn discover(&mut self, rows: &[Choice], complete: bool, allow_all: bool) {
        // Once displayed, a specific application is pinned to its original live handle.
        // Even a PID reuse, failed scan or app exit must never expand recording scope.
        if !matches!(self, Self::Scanning | Self::Choose) {
            return;
        }
        let mut meetings = rows
            .iter()
            .filter(|c| meeting_name(&c.name).is_some() && live(c));
        let first = meetings.next();
        let second = meetings.next();
        *self = match first {
            Some(c) if second.is_none() || (playing(c) && !second.is_some_and(playing)) => {
                Self::App(c.clone(), true)
            }
            None if complete && allow_all => Self::Scanning,
            _ => Self::Choose,
        };
    }
    fn choice(&self, complete: bool) -> Option<Choice> {
        match self {
            Self::Scanning if complete => Some(system()),
            Self::All => Some(system()),
            Self::App(c, _) if live(c) => Some(c.clone()),
            _ => None,
        }
    }
}

#[derive(Clone)]
enum MixerRequest {
    Record(Choice, bool, bool),
    Cancel,
}
impl EventEmitter<MixerRequest> for Mixer {}

pub(crate) struct Mixer {
    trial: bool,
    report: Option<&'static str>,
    levels: preflight::Levels,
    device_menu: Option<bool>,
    devices: Vec<(String, String)>,
    device_scan: Option<gpui::Task<()>>,
    endpoint: Option<(String, String)>,
    input: Option<String>,
    input_label: Option<String>,
    rows: Vec<Choice>,
    selection: Selection,
    scanned: bool,
    complete: bool,
    allow_all: bool,
    output: bool,
    mic: bool,
    meeting_mic: Option<bool>,
    mode_slide: Option<(std::time::Instant, gpui::SpringState)>,
    menu: bool,
    enabled: bool,
    compact: bool,
    narrow: bool,
    popup: bool,
    query: Entity<TextInput>,
    _input: Subscription,
    poll: Option<gpui::Task<()>>,
}
pub(crate) struct MixerPopup {
    session: Option<SessionId>,
    panel: Entity<Mixer>,
    _subscription: Subscription,
    focus: gpui::FocusHandle,
    gate: usize,
}

impl Mixer {
    pub(crate) fn new(cx: &mut Context<Self>) -> Self {
        let query = cx.new(|cx| {
            TextInput::new("搜索应用名称或进程号", cx)
                .inline()
                .label("搜索录音来源")
        });
        let input = cx.subscribe(&query, |_, _, _: &InputEvent, cx| cx.notify());
        Self {
            trial: false,
            report: None,
            levels: Default::default(),
            device_menu: None,
            devices: vec![],
            device_scan: None,
            endpoint: None,
            input: None,
            input_label: None,
            rows: vec![],
            selection: Selection::Scanning,
            scanned: false,
            complete: false,
            allow_all: true,
            output: true,
            mic: true,
            meeting_mic: None,
            mode_slide: None,
            menu: false,
            enabled: true,
            compact: false,
            narrow: false,
            popup: false,
            query,
            _input: input,
            poll: None,
        }
    }
    pub(crate) fn layout(
        &mut self,
        enabled: bool,
        compact: bool,
        narrow: bool,
        cx: &mut Context<Self>,
    ) {
        if (self.enabled, self.compact, self.narrow) != (enabled, compact, narrow) {
            self.enabled = enabled;
            self.compact = compact;
            self.narrow = narrow;
            if !enabled {
                self.device_menu = None;
                self.menu = false;
            }
            cx.notify();
        }
    }
    fn apply(&mut self, rows: Vec<Choice>, complete: bool) {
        if self.trial {
            return;
        }
        let previous = self.selection.choice(self.complete).as_ref().map(pid);
        self.scanned = true;
        self.complete = complete;
        self.selection.discover(&rows, complete, self.allow_all);
        if previous != self.selection.choice(complete).as_ref().map(pid) {
            self.reset_meter();
        }
        self.rows = rows;
    }
    fn poll(&mut self, cx: &mut Context<Self>) {
        if self.trial || self.device_menu.is_some() || self.poll.is_some() || !self.enabled {
            return;
        }
        #[cfg(test)]
        if cx.is_test() {
            return;
        }
        let initial = !self.scanned;
        self.poll = Some(cx.spawn(async move |this, cx| {
            if !initial {
                cx.background_executor().timer(Duration::from_secs(3)).await;
            }
            let (rows, _, complete) = cx
                .background_executor()
                .spawn(async move { scan_sources() })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.poll = None;
                // Do not reorder a list beneath the pointer. Re-arm only while rendered.
                if !this.menu || !this.scanned {
                    this.apply(rows, complete);
                } else {
                    for c in &mut this.rows {
                        if let Some(new) =
                            rows.iter().find(|v| pid(v) == pid(c) && v.name == c.name)
                        {
                            c.label.clone_from(&new.label);
                        }
                    }
                }
                cx.notify();
            });
        }));
    }
    fn chosen(&self) -> Option<Choice> {
        if !self.enabled {
            return None;
        }
        if self.output {
            let mut selected = self.selection.choice(self.complete)?;
            if matches!(selected.source, RecordingSource::System)
                && let Some((id, _)) = &self.endpoint
            {
                selected.source = RecordingSource::Endpoint(id.clone());
            }
            // Some("") explicitly follows the system. None inherits the note preference.
            selected.input = Some(self.input.clone().unwrap_or_default());
            Some(selected)
        } else if self.mic {
            Some(Choice {
                input: Some(self.input.clone().unwrap_or_default()),
                name: String::new(),
                label: String::new(),
                source: RecordingSource::Microphone,
            })
        } else {
            None
        }
    }
    fn submit(&mut self, preview: bool, cx: &mut Context<Self>) {
        if self.menu || self.device_menu.is_some() || (!preview && self.blocked()) {
            return;
        }
        if let Some(choice) = self
            .chosen()
            .or_else(|| (preview && self.trial).then(system))
        {
            cx.emit(MixerRequest::Record(choice, self.mic, preview));
        } else {
            cx.notify();
        }
    }
    fn choose(&mut self, option: &Choice, cx: &mut Context<Self>) {
        self.menu = false;
        self.reset_meter();
        self.set_output(true, cx);
        self.selection = if pid(option) == 0 {
            Selection::All
        } else {
            Selection::App(option.clone(), false)
        };
        cx.notify();
    }
    fn toggle_menu(&mut self, cx: &mut Context<Self>) {
        if self.trial {
            return;
        }
        self.device_menu = None;
        self.menu = !self.menu;
        self.query
            .update(cx, |input, cx| input.set_text(String::new(), cx));
        cx.notify();
    }
    fn resume_discovery(&mut self, cx: &mut Context<Self>) {
        self.endpoint = None;
        self.menu = false;
        self.reset_meter();
        self.set_output(true, cx);
        self.selection = Selection::Scanning;
        self.selection
            .discover(&self.rows, self.complete, self.allow_all);
        cx.notify();
    }
    fn selector(&self, colors: &Theme, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let selected = self.selection.choice(self.complete);
        let current = selected.as_ref().map(pid);
        let label = match &self.selection {
            Selection::Scanning if !self.scanned => "正在检测会议应用…".to_owned(),
            Selection::Choose => "请选择一个录音程序".to_owned(),
            Selection::App(c, _) if !live(c) => format!("{} 已退出，请重选", friendly(c)),
            Selection::App(c, auto) => format!(
                "{}  ·  {}  ·  PID {}{}",
                friendly(c),
                if *auto {
                    "自动识别"
                } else {
                    "指定程序"
                },
                pid(c),
                if self.rows.iter().any(|r| pid(c) == pid(r) && playing(r)) {
                    "  ·  检测到声音"
                } else {
                    ""
                }
            ),
            _ => "全部电脑声音".to_owned(),
        };
        let trigger = controls::select_trigger(
            "mixer-source",
            Some(label.into()),
            "选择程序",
            self.enabled && !self.trial,
            colors,
        )
        .debug_selector(|| "mixer-source".into())
        .h(px(if self.compact { 34. } else { 40. }))
        .aria_label("选择电脑录音来源")
        .aria_expanded(self.menu)
        .when(self.menu, |v| v.border_color(colors.primary))
        .when(self.enabled, |v| {
            v.on_click(cx.listener(|this, _, _, cx| this.toggle_menu(cx)))
                .a11y_press(cx, |this, _, cx| this.toggle_menu(cx))
                .on_key_down(cx.listener(|this, ev: &gpui::KeyDownEvent, _, cx| {
                    if matches!(ev.keystroke.key.as_str(), "space" | "enter" | "down")
                        && !ev.is_held
                    {
                        cx.stop_propagation();
                        this.toggle_menu(cx);
                    }
                }))
        });
        let menu = self.menu.then(|| {
            let query = self.query.read(cx).buffer.text.trim().to_lowercase();
            let items = std::iter::once(system())
                .chain(self.rows.iter().filter(|c| live(c)).cloned())
                .filter(|c| {
                    query.is_empty()
                        || format!("{} {} {}", friendly(c), c.name, pid(c))
                            .to_lowercase()
                            .contains(&query)
                })
                .collect::<Vec<_>>();
            let empty = items.is_empty();
            let manual = match &self.selection {
                Selection::App(c, auto) => !auto || !live(c),
                Selection::All => true,
                _ => false,
            };
            // A centered 40px trigger leaves half the remaining height on each side.
            // Reserve room for the search field, borders and the window edge.
            let max_h = (window.viewport_size().height * 0.5 - px(94.)).clamp(px(52.), px(232.));
            controls::menu_panel(colors)
                .debug_selector(|| "mixer-options".into())
                .child(
                    div()
                        .p_1()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            controls::search_field(true, self.query.clone(), colors)
                                .flex_1()
                                .min_w_0(),
                        )
                        .when(manual && self.allow_all, |row| {
                            row.child(
                                Button::new("mixer-auto", ButtonVariant::Ghost, colors)
                                    .label("自动识别")
                                    .debug_selector(|| "mixer-auto".into())
                                    .disabled(!self.scanned)
                                    .on_click(
                                        cx.listener(|this, _, _, cx| this.resume_discovery(cx)),
                                    ),
                            )
                        })
                        .child(
                            Button::new("mixer-refresh", ButtonVariant::Ghost, colors)
                                .label("刷新")
                                .disabled(!self.scanned)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.poll = None;
                                    this.scanned = false;
                                    cx.notify();
                                })),
                        ),
                )
                .child(
                    div()
                        .id("mixer-list")
                        .max_h(max_h)
                        .overflow_y_scroll()
                        .when(empty, |v| {
                            v.child(
                                div()
                                    .p_3()
                                    .text_sm()
                                    .text_color(colors.muted_foreground)
                                    .child("没有匹配的应用，请先打开程序。"),
                            )
                        })
                        .children(items.into_iter().map(|c| {
                            let key = pid(&c);
                            let name = friendly(&c);
                            let (icon, detail) = if key == 0 {
                                (
                                    "product/VolumeHighIcon.svg",
                                    "包括其他应用和通知".to_owned(),
                                )
                            } else {
                                let tag = if playing(&c) {
                                    "检测到声音 · "
                                } else if c.label.starts_with("音频会话") {
                                    "音频会话活跃 · "
                                } else if let Some((_, kind)) = media(&c.name) {
                                    match kind {
                                        "浏览器" => "浏览器 · ",
                                        "音乐" => "音乐 · ",
                                        _ => "影音 · ",
                                    }
                                } else if meeting_name(&c.name).is_some() {
                                    "会议应用 · "
                                } else {
                                    ""
                                };
                                (
                                    "product/AudioWaveformIcon.svg",
                                    format!("{tag}{} · PID {key}", c.name),
                                )
                            };
                            controls::select_item(
                                SharedString::from(format!("source-{key}")),
                                format!("{name}，{detail}").into(),
                                current == Some(key),
                                colors,
                            )
                            .debug_selector(move || format!("source-{key}"))
                            .rounded(px(8.))
                            .min_h(px(46.))
                            .gap_3()
                            .when(current == Some(key), |v| v.bg(colors.accent))
                            .child(controls::icon(
                                icon,
                                17.,
                                if current == Some(key) {
                                    colors.primary
                                } else {
                                    colors.muted_foreground
                                },
                            ))
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .flex()
                                    .flex_col()
                                    .child(div().truncate().font_weight(MEDIUM).child(name))
                                    .child(
                                        div()
                                            .text_xs()
                                            .truncate()
                                            .text_color(colors.muted_foreground)
                                            .child(detail),
                                    ),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| this.choose(&c, cx)))
                        })),
                )
        });
        div()
            .relative()
            .w_full()
            .min_w_0()
            .child(trigger)
            .child(controls::dropdown_focusing(
                "klein-source-menu",
                menu,
                false,
                Some(self.query.focus_handle(cx)),
                |this: &mut Self| this.menu = false,
                window,
                cx,
            ))
    }

    fn mode_state(&self, now: std::time::Instant) -> gpui::SpringState {
        let position = if self.output { 0. } else { 1. };
        match self.mode_slide {
            Some((start, from)) => MODE_SPRING.step(
                from,
                position,
                now.saturating_duration_since(start).as_secs_f32(),
            ),
            None => gpui::SpringState {
                position,
                velocity: 0.,
            },
        }
    }

    fn set_output(&mut self, output: bool, cx: &mut Context<Self>) {
        if self.output == output {
            return;
        }
        if output && let Some(mic) = self.meeting_mic.take() {
            // Returning via the program picker also restores a muted meeting.
            // Never unmute a channel turned off explicitly in the meantime.
            self.mic &= mic;
        }
        let now = cx.background_executor().now();
        self.mode_slide = Some((now, self.mode_state(now)));
        self.output = output;
    }

    fn preset(&mut self, meeting: bool, cx: &mut Context<Self>) {
        if self.trial {
            return;
        }
        self.reset_meter();
        if !self.enabled {
            return;
        }
        self.menu = false;
        if !meeting {
            self.meeting_mic.get_or_insert(self.mic);
            self.mic = true;
        }
        self.set_output(meeting, cx);
        cx.notify();
    }

    fn presets(
        &mut self,
        colors: Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let target = if self.output { 0. } else { 1. };
        let state = self.mode_state(cx.background_executor().now());
        let share = if self.mode_slide.is_none()
            || cx.reduce_motion()
            || (!cx.is_test() && crate::platform::os::reduce_motion())
            || MODE_SPRING.is_settled(state, target, 0.004)
        {
            self.mode_slide = None;
            target
        } else {
            window.request_animation_frame();
            state.position.clamp(0., 1.)
        };
        let pill = crate::workspace::TabPill::new(vec![1. - share, share], 1.);
        let tabs = [
            (
                true,
                "mode-meeting",
                "会议录音",
                "product/AudioWaveformIcon.svg",
            ),
            (false, "mode-memo", "随手记", "product/Mic01Icon.svg"),
        ]
        .map(|(meeting, id, text, icon)| {
            let selected = self.output == meeting;
            let ink = if selected {
                colors.primary
            } else {
                colors.muted_foreground
            };
            div()
                .id(id)
                .debug_selector(move || id.into())
                .a11y_tab(text, selected)
                .h(px(30.))
                .px_3()
                .flex()
                .items_center()
                .gap_1()
                .text_sm()
                .font_weight(MEDIUM)
                .text_color(ink)
                .child(controls::icon(icon, 15., ink))
                .child(text)
                .when(self.enabled, |tab| {
                    tab.tab_index(0)
                        .rounded(px(8.))
                        .border_1()
                        .border_color(gpui::transparent_black())
                        .focus_visible(move |s| s.border_color(colors.ring))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| this.preset(meeting, cx)))
                        .a11y_press(cx, move |this, _, cx| this.preset(meeting, cx))
                        .on_key_down(cx.listener(move |this, ev: &gpui::KeyDownEvent, _, cx| {
                            let mode = match ev.keystroke.key.as_str() {
                                "enter" | "space" => meeting,
                                "left" => true,
                                "right" => false,
                                _ => return,
                            };
                            cx.stop_propagation();
                            if !ev.is_held {
                                this.preset(mode, cx);
                            }
                        }))
                })
        });
        div()
            .on_children_prepainted(pill.measure())
            .id("recording-mode")
            .a11y_group(gpui::Role::TabList, "录音模式")
            .flex()
            .items_center()
            .gap(px(2.))
            .p(px(3.))
            .rounded(crate::ui::theme::radius::TAB_TRACK)
            .bg(colors.muted)
            .child(pill.paint(colors))
            .children(tabs)
    }

    fn toggle_channel(&mut self, computer: bool, cx: &mut Context<Self>) {
        if self.trial {
            return;
        }
        self.reset_meter();
        if self.enabled {
            if computer {
                self.set_output(!self.output, cx);
            } else {
                self.mic = !self.mic;
            }
            cx.notify();
        }
    }
    pub(crate) fn testing(&self) -> bool {
        self.trial
    }
    fn blocked(&self) -> bool {
        self.trial
            || (self.output && (self.levels.failed[1] || self.levels.target_exited))
            || (self.mic && self.levels.failed[0])
    }
    fn reset_meter(&mut self) {
        self.report = None;
        self.levels = Default::default();
        self.device_menu = None;
    }
    pub(super) fn report(
        &mut self,
        levels: preflight::Levels,
        running: bool,
        info: Option<&'static str>,
        cx: &mut Context<Self>,
    ) {
        self.trial = running;
        self.levels = levels;
        self.report = info;
        cx.notify();
    }
    fn scan_devices(&mut self, output: bool, cx: &mut Context<Self>) {
        if self.trial || !self.enabled {
            return;
        }
        self.menu = false;
        if self.device_menu == Some(output) {
            self.device_menu = None;
            cx.notify();
            return;
        }
        self.device_menu = Some(output);
        self.devices.clear();
        self.device_scan = Some(cx.spawn(async move |this, cx| {
            let rows = cx
                .background_executor()
                .spawn(async move {
                    if output {
                        // Isolate COM initialization from the GPUI worker pool.
                        std::thread::spawn(anlg_audio_actual::playback_devices)
                            .join()
                            .ok()
                            .and_then(|r| r.ok())
                            .unwrap_or_default()
                    } else {
                        anlg_audio_actual::MicInput::input_choices()
                    }
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.devices = rows;
                this.device_scan = None;
                cx.notify();
            });
        }));
        cx.notify();
    }
    fn device_picker(
        &self,
        output: bool,
        colors: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let id = if output {
            "output-device"
        } else {
            "input-device"
        };
        let default = "自动";
        let current = if output {
            self.endpoint.as_ref().map(|p| p.0.clone())
        } else {
            self.input.clone()
        };
        let label = if output {
            self.endpoint.as_ref().map(|p| p.1.clone())
        } else {
            self.input_label.clone().or_else(|| self.input.clone())
        }
        .unwrap_or_else(|| default.into());
        let open = self.device_menu == Some(output);
        let trigger = controls::select_trigger(
            id,
            Some(label.into()),
            default,
            self.enabled && !self.trial,
            colors,
        )
        .h(px(28.))
        .aria_expanded(open)
        .debug_selector(move || id.into())
        .on_click(cx.listener(move |this, _, _, cx| {
            cx.stop_propagation();
            this.scan_devices(output, cx)
        }))
        .a11y_press(cx, move |this, _, cx| this.scan_devices(output, cx))
        .on_key_down(cx.listener(move |this, event: &gpui::KeyDownEvent, _, cx| {
            if !event.is_held && matches!(event.keystroke.key.as_str(), "space" | "down" | "enter")
            {
                cx.stop_propagation();
                this.scan_devices(output, cx)
            }
        }));
        let menu = open.then(|| {
            let choices =
                std::iter::once((String::new(), default.to_owned())).chain(self.devices.clone());
            controls::menu_panel(colors)
                .min_w(px(206.))
                .max_h(px(175.))
                .overflow_y_scroll()
                .children(choices.enumerate().map(|(i, (key, name))| {
                    controls::menu_item(
                        ("device-option", i),
                        name.clone(),
                        None,
                        current.as_deref().unwrap_or("") == key,
                        colors,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        if output {
                            this.endpoint = (i > 0).then(|| (key.clone(), name.clone()));
                        } else {
                            this.input = (i > 0).then(|| key.clone());
                            this.input_label = (i > 0).then(|| name.clone());
                        }
                        this.reset_meter();
                        cx.notify();
                    }))
                }))
                .when(self.devices.is_empty(), |v| {
                    v.child(
                        div()
                            .p_2()
                            .text_xs()
                            .text_color(colors.muted_foreground)
                            .child(if self.device_scan.is_some() {
                                "正在查找设备…"
                            } else {
                                "未发现更多设备"
                            }),
                    )
                })
        });
        div()
            .relative()
            .min_w_0()
            .w_full()
            .child(trigger)
            .child(controls::dropdown(
                id,
                menu,
                false,
                |this: &mut Self| this.device_menu = None,
                window,
                cx,
            ))
    }

    fn channel(
        &self,
        computer: bool,
        compact: bool,
        narrow: bool,
        colors: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let (name, icon, id, on, i) = if computer {
            (
                "电脑声音",
                "product/VolumeHighIcon.svg",
                "mixer-output",
                self.output,
                1,
            )
        } else {
            ("麦克风", "product/Mic01Icon.svg", "mixer-mic", self.mic, 0)
        };
        let enabled = self.enabled && !self.trial;
        let app = if computer {
            match &self.selection {
                Selection::App(c, _) => Some(friendly(c)),
                _ => None,
            }
        } else {
            None
        };
        let small = narrow || window.viewport_size().width < px(480.);
        let field = if let Some(app) = app {
            div()
                .text_xs()
                .truncate()
                .text_color(colors.muted_foreground)
                .child(format!("仅捕获 {app}"))
        } else {
            self.device_picker(computer, colors, window, cx)
        };
        let levels = &self.levels;
        let reduced = cx.reduce_motion() || (!cx.is_test() && crate::platform::os::reduce_motion());
        let power = if self.trial && !reduced {
            levels.peaks[i]
        } else {
            levels
                .history
                .iter()
                .flatten()
                .map(|p| p[i])
                .fold(0f32, f32::max)
        };
        let lit = if !on || levels.failed[i] {
            0
        } else {
            (preflight::meter(power) * 32.).ceil() as usize
        };
        let caption = if lit > 0 && !self.trial && !levels.target_exited {
            format!("峰值 {:.0} dBFS", 20. * power.log10())
        } else {
            levels.status(i, on, self.trial)
        };
        let ink = if on && levels.failed[i] {
            colors.destructive
        } else if lit > 0 {
            colors.primary
        } else {
            colors.muted_foreground
        };
        let meter = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_1()
            .child(div().text_xs().text_color(ink).truncate().child(caption))
            .child(
                div()
                    .flex()
                    .w_full()
                    .items_center()
                    .gap(px(2.))
                    .h(px(if compact { 23. } else { 28. }))
                    .children(levels.history.iter().map(|sample| {
                        let v = if on && !(reduced && self.trial) {
                            sample.map(|pair| preflight::meter(pair[i])).unwrap_or(0.)
                        } else {
                            0.
                        };
                        let ink = if v <= 0. {
                            colors.border
                        } else if v >= 1. {
                            colors.destructive
                        } else {
                            crate::meeting::wave::ink(colors, i)
                        };
                        div()
                            .flex_1()
                            .rounded(px(3.))
                            .h(px(2. + v * if compact { 21. } else { 26. }))
                            .bg(ink)
                    })),
            )
            .when(!small && !compact, |v| {
                v.child(
                    div()
                        .flex()
                        .justify_between()
                        .text_size(px(10.))
                        .text_color(colors.muted_foreground)
                        .children(["0 秒", "2", "4", "6", "8 秒"].map(|label| div().child(label))),
                )
            });
        div()
            .w_full()
            .flex()
            .items_center()
            // Include the switch hit target inside the row bounds.
            .pr(px(8.))
            .gap(px(if small { 8. } else { 18. }))
            .h(px(if compact { 56. } else { 72. }))
            .child(
                div()
                    .w(px(if small { 134. } else { 196. }))
                    .flex_shrink_0()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .id(if computer { "output-card" } else { "mic-card" })
                            .debug_selector(move || {
                                if computer {
                                    "output-card".into()
                                } else {
                                    "mic-card".into()
                                }
                            })
                            .when(enabled, |v| {
                                v.cursor_pointer()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.toggle_channel(computer, cx)
                                    }))
                            })
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .text_sm()
                                    .font_weight(MEDIUM)
                                    .child(controls::icon(icon, 16., colors.foreground))
                                    .child(name),
                            ),
                    )
                    .child(field),
            )
            .child(meter)
            .child(
                controls::switch(
                    id,
                    on,
                    enabled,
                    colors,
                    cx.listener(move |this, _, _, cx| this.toggle_channel(computer, cx)),
                )
                .aria_label(format!("录制{name}"))
                .debug_selector(move || id.into()),
            )
    }
}

impl Render for Mixer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.poll(cx);
        let colors = theme(window);
        let compact = self.compact || window.viewport_size().height < px(570.);
        let narrow = self.narrow || window.viewport_size().width < px(525.);
        let ready = self.chosen().is_some() || self.trial;
        let all = self
            .selection
            .choice(self.complete)
            .as_ref()
            .is_some_and(|c| pid(c) == 0);
        let status = if self.trial {
            "试音中 · 不保存音频"
        } else if let Some(message) = self.report {
            message
        } else if !self.enabled {
            "当前无法开始新录音"
        } else if !self.output && !self.mic {
            "请至少开启一路声音"
        } else if !self.output {
            "随手记 · 只录麦克风"
        } else if !self.scanned {
            "正在查找会议应用…"
        } else if !ready {
            "请重新选择电脑声音来源"
        } else if all && self.mic {
            "麦克风 + 全部电脑声音，包含通知"
        } else if all {
            "全部电脑声音，包含通知"
        } else if self.mic {
            "麦克风 + 所选应用及其子进程"
        } else {
            "仅录所选应用及其子进程"
        };
        let source_hint = match &self.selection {
            _ if !self.output => "选取程序将开启电脑声音",
            Selection::Scanning if self.complete => "未检测到会议，可改选应用",
            Selection::App(c, _) if !live(c) => "应用已退出，不会切换为全系统",
            Selection::App(c, _)
                if matches!(
                    c.name.to_ascii_lowercase().as_str(),
                    "chrome.exe" | "msedge.exe" | "firefox.exe" | "brave.exe"
                ) =>
            {
                "可能包含同一浏览器的其他标签页"
            }
            Selection::App(c, _) if meeting_name(&c.name).is_some() => "建议在对方说话时试音",
            _ => "打开应用后可从列表选择",
        };
        let home = !self.popup;
        let presets = home.then(|| self.presets(colors, window, cx));
        div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .gap(px(if compact { 8. } else { 16. }))
            .when(self.popup, |v| {
                v.p(px(if compact { 12. } else { 22. }))
                    .rounded(px(21.))
                    .border_1()
                    .border_color(colors.border)
                    .bg(colors.card)
            })
            .text_color(colors.foreground)
            .when_some(presets, |v, tabs| {
                v.child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(tabs)
                        .when(!narrow, |row| {
                            row.child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_right()
                                    .text_xs()
                                    .text_color(colors.muted_foreground)
                                    .child(if self.trial {
                                        format!(
                                            "试音中  00:{:02}",
                                            8u64.saturating_sub(self.levels.elapsed)
                                        )
                                    } else if self.blocked() {
                                        "请重选设备或重试".to_owned()
                                    } else if ready {
                                        "准备就绪  ·  本机保存".to_owned()
                                    } else {
                                        "本机保存".to_owned()
                                    }),
                            )
                        }),
                )
            })
            .when(self.popup, |v| {
                v.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .child(
                            div()
                                .size(px(36.))
                                .bg(colors.primary)
                                .rounded(px(12.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(controls::icon(
                                    "product/AudioWaveformIcon.svg",
                                    21.,
                                    colors.primary_foreground,
                                )),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(px(19.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child("选择录音来源"),
                        )
                        .child(
                            div()
                                .rounded(px(8.))
                                .bg(colors.muted)
                                .px_2()
                                .py_1()
                                .text_xs()
                                .text_color(colors.muted_foreground)
                                .child("本机保存"),
                        ),
                )
            })
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .when(!compact || home, |v| {
                        v.child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .justify_between()
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .text_sm()
                                        .font_weight(MEDIUM)
                                        .child("电脑录音来源"),
                                )
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_xs()
                                        .text_color(colors.muted_foreground)
                                        .child(source_hint),
                                ),
                        )
                    })
                    .child(self.selector(&colors, window, cx)),
            )
            .child(
                div()
                    .flex()
                    .gap_2()
                    .w_full()
                    .border_b_1()
                    .border_color(colors.border)
                    .pb_2()
                    .flex_col()
                    .child(self.channel(true, compact, narrow, &colors, window, cx))
                    .child(div().w_full().h(px(1.)).bg(colors.border))
                    .child(self.channel(false, compact, narrow, &colors, window, cx)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .flex_wrap()
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(148.))
                            .text_xs()
                            .text_color(if !ready && self.scanned {
                                colors.destructive
                            } else {
                                colors.muted_foreground
                            })
                            .child(status),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .ml_auto()
                            .gap_2()
                            .when(self.popup, |v| {
                                v.child(
                                    Button::new("mixer-dismiss", ButtonVariant::Ghost, &colors)
                                        .label("取消")
                                        .on_click(
                                            cx.listener(|_, _, _, cx| {
                                                cx.emit(MixerRequest::Cancel)
                                            }),
                                        ),
                                )
                            })
                            .child(
                                Button::new("mixer-test", ButtonVariant::Outline, &colors)
                                    .label(if self.trial {
                                        "停止试音"
                                    } else if narrow {
                                        "试音"
                                    } else {
                                        "试音 8 秒"
                                    })
                                    .debug_selector(|| "mixer-test".into())
                                    .disabled(!ready)
                                    .on_click(cx.listener(|this, _, _, cx| this.submit(true, cx))),
                            )
                            .child(
                                Button::new("Start Recording", ButtonVariant::Primary, &colors)
                                    .child(
                                        div()
                                            .size(px(9.))
                                            .rounded(px(6.))
                                            .bg(colors.primary_foreground),
                                    )
                                    .label("开始录音")
                                    .debug_selector(|| "mixer-start".into())
                                    .disabled(!ready || self.blocked())
                                    .on_click(cx.listener(|this, _, _, cx| this.submit(false, cx))),
                            ),
                    ),
            )
    }
}

impl ApplicationView {
    pub(in crate::application) fn listen_mixer(
        panel: &Entity<Mixer>,
        popup: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Subscription {
        cx.subscribe_in(
            panel,
            window,
            move |this, sender, event: &MixerRequest, window, cx| {
                if popup
                    && !this
                        .mixer_popup
                        .as_ref()
                        .is_some_and(|p| p.panel == *sender)
                {
                    return;
                }
                if !popup && this.mixer_popup.is_some() {
                    return;
                }
                let MixerRequest::Record(choice, mic, trial) = event else {
                    this.dismiss_mixer(cx);
                    return;
                };
                if !popup && *trial && this.preflight.as_ref().is_some_and(|p| p.inline) {
                    this.cancel_preflight(cx);
                    return;
                }
                if this.preflight.is_some()
                    || this.product.is_some()
                    || this.writers_paused
                    || this.shutdown_begun()
                    || this.recording_busy(cx)
                    || lock::is_gated(cx)
                    || !live(choice)
                {
                    cx.notify();
                    return;
                }
                let session = if popup {
                    this.mixer_popup.take().and_then(|p| p.session)
                } else {
                    None
                };
                this.show_preflight(session, choice.clone(), *mic, window, cx);
                if *trial {
                    if !popup {
                        if let Some(pre) = this.preflight.as_mut() {
                            pre.inline = true;
                        }
                        sender.update(cx, |m, cx| m.report(Default::default(), true, None, cx));
                    }
                    this.preview_levels(cx);
                } else {
                    this.confirm_preflight(cx);
                }
            },
        )
    }
    pub(super) fn open_shortcut_mixer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let home = self.workspace.read(cx).mixer.clone();
        let panel = cx.new(|cx| {
            let mut m = Mixer::new(cx);
            let previous = home.read(cx);
            m.popup = true;
            m.output = previous.output;
            m.mic = previous.mic;
            m.selection = previous.selection.clone();
            m.endpoint = previous.endpoint.clone();
            m.input = previous.input.clone();
            // Re-enumerate on entry. Never widen a pinned application to system audio.
            #[cfg(test)]
            if cx.is_test() {
                m.apply(previous.rows.clone(), true);
            }
            m
        });
        self.present_mixer(None, panel, window, cx);
    }
    pub(super) fn show_mixer_popup(
        &mut self,
        session: Option<SessionId>,
        rows: Vec<Choice>,
        mic: bool,
        allow_all: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.mixer_popup.is_some()
            || lock::is_gated(cx)
            || self.recording_busy(cx)
            || self.shutdown_begun()
        {
            self.abandon_source(session.as_ref(), cx);
            return;
        }
        let panel = cx.new(|cx| {
            let mut m = Mixer::new(cx);
            m.popup = true;
            m.allow_all = allow_all;
            m.mic = mic;
            m.apply(rows, allow_all);
            m
        });
        self.present_mixer(session, panel, window, cx);
    }
    fn present_mixer(
        &mut self,
        session: Option<SessionId>,
        panel: Entity<Mixer>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let subscription = Self::listen_mixer(&panel, true, window, cx);
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        self.mixer_popup = Some(MixerPopup {
            session,
            panel,
            focus,
            gate: lock::times_gated(cx),
            _subscription: subscription,
        });
        cx.notify();
    }
    pub(in crate::application) fn dismiss_mixer(&mut self, cx: &mut Context<Self>) {
        if let Some(p) = self.mixer_popup.take() {
            self.abandon_source(p.session.as_ref(), cx);
            cx.notify();
        }
    }
    pub(in crate::application) fn render_mixer_popup(
        &self,
        _window: &Window,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let popup = self.mixer_popup.as_ref()?;
        if popup.gate != lock::times_gated(cx) {
            return None;
        }
        Some(
            div()
                .id("mixer-popup")
                .absolute()
                .inset_0()
                .occlude()
                .track_focus(&popup.focus)
                .flex()
                .items_center()
                .justify_center()
                .p_3()
                .bg(gpui::black().opacity(0.25))
                .on_key_down(cx.listener(|this, e: &gpui::KeyDownEvent, window, cx| {
                    if e.keystroke.key == "escape" {
                        this.dismiss_mixer(cx);
                    } else if e.keystroke.key == "enter"
                        && !e.is_held
                        && let Some(p) = &this.mixer_popup
                        && p.focus.is_focused(window)
                    {
                        p.panel.update(cx, |m, cx| m.submit(false, cx));
                    }
                    cx.stop_propagation();
                }))
                .child(
                    div()
                        .id("mixer-scroll")
                        .w_full()
                        .max_w(px(594.))
                        .max_h_full()
                        .overflow_y_scroll()
                        .rounded(px(21.))
                        .shadow_lg()
                        .child(popup.panel.clone()),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    };

    fn app(id: u32, name: &str, active: bool, running: Arc<AtomicBool>) -> Choice {
        Choice {
            input: None,
            name: name.into(),
            label: if active {
                "正在播放 · ".into()
            } else {
                String::new()
            },
            source: RecordingSource::Application(
                id,
                Arc::new(move || running.load(Ordering::SeqCst)),
            ),
        }
    }

    #[test]
    fn klein_mixer_recognizes_meeting_even_before_audio_and_pins_handle() {
        let active = Arc::new(AtomicBool::new(true));
        let mut selection = Selection::Scanning;
        assert!(selection.choice(false).is_none());
        selection.discover(&[], true, true);
        assert!(matches!(
            selection.choice(true).unwrap().source,
            RecordingSource::System
        ));
        let meeting = app(87, "WeMeetApp.exe", false, active.clone());
        selection.discover(&[meeting], true, true);
        let found = selection.choice(true).unwrap();
        assert_eq!(friendly(&found), "腾讯会议");
        assert_eq!(pid(&found), 87);
        active.store(false, Ordering::SeqCst);
        selection.discover(&[], true, true);
        assert!(selection.choice(true).is_none());
        selection.discover(
            &[app(
                87,
                "WeMeetApp.exe",
                true,
                Arc::new(AtomicBool::new(true)),
            )],
            true,
            true,
        );
        assert!(selection.choice(true).is_none());
    }

    #[test]
    fn klein_mixer_needs_an_explicit_choice_when_ambiguous_or_discovery_fails() {
        let running = Arc::new(AtomicBool::new(true));
        let tencent = app(23, "wemeetapp.exe", true, running.clone());
        let zoom = app(42, "zoom.exe", true, running);
        let mut s = Selection::Scanning;
        s.discover(&[], false, true);
        assert!(s.choice(false).is_none());
        s.discover(&[tencent.clone(), zoom], true, true);
        assert!(s.choice(true).is_none());
        s.discover(&[tencent], true, true);
        assert_eq!(pid(&s.choice(true).unwrap()), 23);
        let mut reminder = Selection::Scanning;
        reminder.discover(&[], true, false);
        assert!(reminder.choice(true).is_none());
    }

    fn draw(cx: &mut gpui::VisualTestContext) {
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
    }
    fn click(cx: &mut gpui::VisualTestContext, id: &'static str) {
        let b = cx
            .debug_bounds(id)
            .unwrap_or_else(|| panic!("missing {id}"));
        cx.simulate_click(b.center(), gpui::Modifiers::none());
        draw(cx);
    }

    #[gpui::test]
    fn klein_mixer_device_scope_and_trial_guard(cx: &mut gpui::TestAppContext) {
        cx.update(crate::ui::theme::UiFonts::init);
        let (view, cx) = cx.add_window_view(|_, cx| Mixer::new(cx));
        view.update(cx, |m, cx| {
            m.apply(vec![], true);
            m.endpoint = Some(("id".into(), "name".into()));
            m.input = Some("USB".into());
            let selected = m.chosen().unwrap();
            assert!(matches!(selected.source, RecordingSource::Endpoint(ref id) if id=="id"));
            assert_eq!(selected.input.as_deref(), Some("USB"));
            m.choose(
                &app(99, "Zoom.exe", true, Arc::new(AtomicBool::new(true))),
                cx,
            );
            assert_eq!(pid(&m.chosen().unwrap()), 99);
            m.report(Default::default(), true, None, cx);
            m.toggle_channel(true, cx);
            assert!(m.output && m.blocked());
            let mut failure = preflight::Levels::default();
            failure.failed[1] = true;
            m.report(failure, false, Some("failed"), cx);
            assert!(m.blocked());
            m.toggle_channel(true, cx);
            assert!(!m.blocked());
            assert!(matches!(
                m.chosen().unwrap().source,
                RecordingSource::Microphone
            ));
            assert_eq!(m.chosen().unwrap().input.as_deref(), Some("USB"));
        });
    }

    #[gpui::test]
    fn klein_mixer_stacks_in_a_narrow_workspace(cx: &mut gpui::TestAppContext) {
        cx.update(crate::ui::theme::UiFonts::init);
        let (view, cx) = cx.add_window_view(|_, cx| Mixer::new(cx));
        cx.simulate_resize(gpui::size(px(800.), px(600.)));
        view.update(cx, |m, cx| m.layout(true, true, true, cx));
        draw(cx);
        let output = cx.debug_bounds("output-card").unwrap();
        let mic = cx.debug_bounds("mic-card").unwrap();
        assert!(output.bottom() <= mic.top());
        view.update(cx, |m, cx| m.layout(true, true, false, cx));
        draw(cx);
        let output = cx.debug_bounds("output-card").unwrap();
        let mic = cx.debug_bounds("mic-card").unwrap();
        assert!(output.bottom() <= mic.top());
    }

    #[gpui::test]
    fn klein_mixer_presets_preserve_pinned_source_and_mute(cx: &mut gpui::TestAppContext) {
        cx.update(crate::ui::theme::UiFonts::init);
        let (view, cx) = cx.add_window_view(|_, cx| Mixer::new(cx));
        let running = Arc::new(AtomicBool::new(true));
        let _sub = view.update(cx, |v, cx| {
            v.apply(vec![app(29, "wemeetapp.exe", false, running.clone())], true);
            cx.subscribe(&cx.entity(), |_, _, _: &MixerRequest, _| {
                panic!("changing modes must not open a stream");
            })
        });
        cx.simulate_resize(gpui::size(px(616.), px(510.)));
        draw(cx);
        click(cx, "mixer-mic");
        click(cx, "mode-memo");
        click(cx, "mode-memo");
        assert!(view.read_with(cx, |m, _| m.mic && !m.output));
        click(cx, "mode-meeting");
        assert!(view.read_with(cx, |m, _| !m.mic && pid(&m.chosen().unwrap()) == 29));
        click(cx, "mode-memo");
        click(cx, "mixer-source");
        click(cx, "source-29");
        assert!(view.read_with(cx, |m, _| !m.mic && pid(&m.chosen().unwrap()) == 29));
        click(cx, "mode-memo");
        running.store(false, Ordering::SeqCst);
        click(cx, "mode-meeting");
        assert!(view.read_with(cx, |m, _| !m.mic && m.chosen().is_none()));
    }

    #[gpui::test]
    fn klein_mixer_popup_keeps_the_trigger_visible(cx: &mut gpui::TestAppContext) {
        struct Centered(Entity<Mixer>);
        impl Render for Centered {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(div().w_full().max_w(px(624.)).child(self.0.clone()))
            }
        }
        cx.update(crate::ui::theme::UiFonts::init);
        let (parent, cx) = cx.add_window_view(|_, cx| Centered(cx.new(Mixer::new)));
        let panel = parent.read_with(cx, |v, _| v.0.clone());
        panel.update(cx, |m, cx| {
            let mut apps: Vec<_> = (100..120)
                .map(|id| app(id, "example.exe", true, Arc::new(AtomicBool::new(true))))
                .collect();
            apps.push(app(
                42,
                "WeMeetApp.exe",
                false,
                Arc::new(AtomicBool::new(true)),
            ));
            m.apply(apps, true);
            m.choose(&system(), cx);
        });
        for (width, height) in [(912., 600.), (540., 480.), (375., 520.)] {
            cx.simulate_resize(gpui::size(px(width), px(height)));
            draw(cx);
            click(cx, "mixer-source");
            let source = cx.debug_bounds("mixer-source").unwrap();
            let menu = cx.debug_bounds("mixer-options").unwrap();
            assert!(
                source.bottom() <= menu.top() || menu.bottom() <= source.top(),
                "{source:?} occluded by {menu:?}"
            );
            assert!(
                menu.top() >= px(0.)
                    && menu.bottom() <= px(height)
                    && menu.left() >= px(0.)
                    && menu.right() <= px(width),
                "{menu:?}"
            );
            let meeting = cx.debug_bounds("source-42").unwrap();
            assert!(
                meeting.bottom() <= menu.bottom(),
                "meeting must be visible before scrolling"
            );
            click(cx, "mixer-auto");
            assert_eq!(panel.read_with(cx, |m, _| pid(&m.chosen().unwrap())), 42);
            click(cx, "mixer-source");
            click(cx, "source-0");
        }
    }

    #[gpui::test]
    fn klein_mixer_two_switches_search_selection_and_explicit_start(cx: &mut gpui::TestAppContext) {
        cx.update(crate::ui::theme::UiFonts::init);
        let (view, cx) = cx.add_window_view(|_, cx| Mixer::new(cx));
        let requests = Arc::new(Mutex::new(Vec::new()));
        let log = requests.clone();
        let _sub = view.update(cx, |v, cx| {
            v.apply(
                vec![
                    app(29, "wemeetapp.exe", false, Arc::new(AtomicBool::new(true))),
                    app(42, "chrome.exe", true, Arc::new(AtomicBool::new(true))),
                ],
                true,
            );
            cx.subscribe(&cx.entity(), move |_, _, e: &MixerRequest, _| {
                if let MixerRequest::Record(c, m, t) = e {
                    log.lock().unwrap().push((pid(c), *m, *t));
                }
            })
        });
        cx.simulate_resize(gpui::size(px(616.), px(510.)));
        draw(cx);
        assert_eq!(view.read_with(cx, |v, _| pid(&v.chosen().unwrap())), 29);
        click(cx, "output-card");
        assert!(view.read_with(cx, |v, _| matches!(
            v.chosen().unwrap().source,
            RecordingSource::Microphone
        )));
        click(cx, "mic-card");
        click(cx, "mixer-start");
        assert!(requests.lock().unwrap().is_empty());
        click(cx, "mixer-source");
        assert!(cx.debug_bounds("source-0").is_some());
        assert!(cx.debug_bounds("source-29").is_some());
        cx.simulate_input("chrome");
        draw(cx);
        assert!(cx.debug_bounds("source-29").is_none());
        click(cx, "source-42");
        assert!(cx.debug_bounds("mixer-options").is_none());
        assert_eq!(view.read_with(cx, |v, _| pid(&v.chosen().unwrap())), 42);
        assert!(requests.lock().unwrap().is_empty());
        click(cx, "mixer-test");
        click(cx, "mixer-mic");
        click(cx, "mixer-start");
        assert_eq!(
            *requests.lock().unwrap(),
            vec![(42, false, true), (42, true, false)]
        );
        for width in [375., 540., 760.] {
            cx.simulate_resize(gpui::size(px(width), px(480.)));
            draw(cx);
            let output = cx.debug_bounds("mixer-output").unwrap();
            let mic = cx.debug_bounds("mixer-mic").unwrap();
            assert!(output.right() <= mic.left() || output.bottom() <= mic.top());
            for id in [
                "mixer-source",
                "mixer-mic",
                "mixer-output",
                "mixer-test",
                "mixer-start",
            ] {
                let b = cx.debug_bounds(id).unwrap();
                assert!(
                    b.left() >= px(0.)
                        && b.right() <= px(width)
                        && b.bottom() <= px(480.)
                        && b.size.height > px(0.),
                    "{} {:?} at {}",
                    id,
                    b,
                    width
                );
            }
        }
    }
}

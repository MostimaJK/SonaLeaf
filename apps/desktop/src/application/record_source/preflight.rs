use super::*;
use crate::ui::components::{Button, ButtonVariant};
use anlg_audio::{CaptureChannel, CaptureConfig, CaptureEvent, CaptureStream};
use gpui::{AnyElement, FontWeight, px};
use tokio::sync::watch;

const TRIAL_DURATION: Duration = Duration::from_secs(8);
const PEAK_COLUMNS: usize = 32;

#[derive(Clone, Copy, Default, Debug)]
pub(super) struct Levels {
    pub(super) peaks: [f32; 2],
    // Measured frame peaks, independent of the decaying live meter and UI refresh rate.
    // None distinguishes a missing frame from a frame containing silence.
    pub(super) history: [Option<[f32; 2]>; PEAK_COLUMNS],
    ready: [bool; 2],
    pub(super) failed: [bool; 2],
    heard: [bool; 2],
    pub(super) target_exited: bool,
    output_muted: bool,
    pub(super) elapsed: u64,
    completed: bool,
}

fn peak(values: &[f32]) -> f32 {
    values
        .iter()
        .copied()
        .filter(|x| x.is_finite())
        .map(f32::abs)
        .fold(0., f32::max)
        .min(1.)
}

pub(super) fn meter(value: f32) -> f32 {
    // A 60 dBFS range keeps speech visible without magnifying the noise floor.
    ((20. * value.max(0.001).log10() + 60.) / 60.).clamp(0., 1.)
}

impl Levels {
    fn remember(&mut self, elapsed: Duration, frame: [f32; 2]) {
        let column = (elapsed.as_nanos() * PEAK_COLUMNS as u128 / TRIAL_DURATION.as_nanos())
            .min((PEAK_COLUMNS - 1) as u128) as usize;
        let peak = self.history[column].get_or_insert([0.; 2]);
        for i in 0..2 {
            peak[i] = peak[i].max(frame[i]);
        }
    }

    pub(super) fn status(&self, i: usize, enabled: bool, testing: bool) -> String {
        let power = self.peaks[i];
        if !enabled {
            "已关闭".into()
        } else if i == 1 && self.target_exited {
            "应用已退出".into()
        } else if self.failed[i] {
            "设备不可用".into()
        } else if !testing && i == 1 && self.output_muted && !self.heard[i] {
            "默认输出已静音".into()
        } else if !testing && self.heard[i] {
            "已检测到声音".into()
        } else if !testing && self.completed && i == 1 && !self.ready[i] {
            "等待播放声音".into()
        } else if !testing && self.completed {
            "未检测到声音".into()
        } else if !testing {
            "待试音".into()
        } else if !self.ready[i] && i == 1 {
            // A silent WASAPI output may have no packets until playback starts.
            "等待播放声音".into()
        } else if !self.ready[i] {
            "等待麦克风信号".into()
        } else if power < 0.001 {
            "静音".into()
        } else {
            format!("{:.0} dBFS", 20. * power.log10())
        }
    }

    fn outcome(&self, mic: bool, output: bool) -> &'static str {
        if self.target_exited {
            return "应用已退出，试音已停止。请重选应用。";
        }
        if (mic && self.failed[0]) || (output && self.failed[1]) {
            return "试音未完成，请检查不可用的设备或重选来源。";
        }
        match (mic && !self.heard[0], output && !self.heard[1]) {
            (true, true) if self.output_muted => {
                "两路都无信号。Windows 默认输出已静音，请检查麦克风和播放设备。"
            }
            (false, true) if self.output_muted => {
                "未检测到播放声。Windows 默认输出已静音，请检查输出后再试。"
            }
            (true, true) => "两路都没有检测到声音。请检查设备后再试音。",
            (true, false) => "未检测到麦克风声音。请说话并检查输入设备。",
            (false, true) => "未检测到播放声音。请让目标播放声音后再试。",
            _ => "已检测到声音。试音已结束，未保存音频。",
        }
    }
}

fn source_alive(source: &RecordingSource) -> bool {
    !matches!(source, RecordingSource::Application(_, live) if !live())
}

async fn measure(
    mut stream: CaptureStream,
    tx: watch::Sender<Levels>,
    duration: Duration,
    source: RecordingSource,
) {
    let mut levels = Levels::default();
    let mut peak_hold = [0f32; 2];
    let mut tick = tokio::time::interval(Duration::from_millis(80));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let started = tokio::time::Instant::now();
    let deadline = tokio::time::sleep(duration);
    tokio::pin!(deadline);
    let index = |channel| match channel {
        CaptureChannel::Mic => 0,
        CaptureChannel::Speaker => 1,
    };
    loop {
        tokio::select! {
            biased;
            _=tx.closed()=>return,
            _=&mut deadline=>{
                drop(stream);
                levels.completed = true;
                if !levels.heard[1] && matches!(source, RecordingSource::System) {
                    levels.output_muted = tokio::task::spawn_blocking(anlg_audio_actual::default_output_muted)
                        .await.ok().flatten() == Some(true);
                }
                let _=tx.send(levels);
                return;
            },
            _=tick.tick()=>{
                levels.elapsed=started.elapsed().as_secs();
                // A dead target must release the microphone even when the other track is silent.
                if !source_alive(&source) {
                    levels.target_exited=true;
                    levels.peaks=[0.;2];
                    let _=tx.send(levels);
                    return;
                }
                for (out,held) in levels.peaks.iter_mut().zip(&mut peak_hold) {
                    *out=(*out*0.62).max(*held);
                    *held=0.;
                }
                if tx.send(levels).is_err(){return;}
            }
            event=stream.next_event()=>match event{
                Some(Ok(CaptureEvent::Frame(frame)))=>{
                    let measured = [peak(&frame.raw_mic), peak(&frame.raw_speaker)];
                    levels.remember(started.elapsed(), measured);
                    for i in 0..2 {
                        peak_hold[i] = peak_hold[i].max(measured[i]);
                        levels.heard[i] |= peak_hold[i] >= 0.001;
                    }
                }
                Some(Ok(CaptureEvent::Gap(_)))=>{},
                Some(Ok(CaptureEvent::ChannelReady{channel,..}))=>{
                    levels.ready[index(channel)]=true;
                    levels.failed[index(channel)]=false;
                }
                Some(Ok(CaptureEvent::ChannelFailed{channel,error}))=>{
                    tracing::warn!(?channel,%error,"klein_preview_channel_failed");
                    levels.failed[index(channel)]=true;
                    levels.ready[index(channel)]=false;
                }
                _=>{
                    levels.failed=[true;2];
                    let _=tx.send(levels);
                    return;
                }
            }
        }
    }
}

pub(crate) struct Preflight {
    pub(super) inline: bool,
    session: Option<SessionId>,
    choice: Choice,
    mic: bool,
    levels: Levels,
    trial: Option<gpui::Task<()>>,
    checking: Option<gpui::Task<()>>,
    storage_error: Option<gpui::SharedString>,
    storage_root: Option<std::path::PathBuf>,
    gate: usize,
    message: &'static str,
    focus: gpui::FocusHandle,
}

impl ApplicationView {
    #[cfg(test)]
    pub(crate) fn preflight_input_state(&self) -> Option<(bool, bool)> {
        self.preflight.as_ref().map(|p| (p.mic, p.trial.is_some()))
    }

    #[cfg(test)]
    pub(crate) fn set_trial_storage(&mut self, root: std::path::PathBuf) {
        self.preflight.as_mut().unwrap().storage_root = Some(root);
    }

    #[cfg(test)]
    pub(crate) fn trial_storage_failed(&self) -> bool {
        self.preflight
            .as_ref()
            .is_some_and(|p| p.storage_error.is_some() && p.checking.is_none())
    }

    #[cfg(test)]
    pub(crate) fn mock_preflight(
        &mut self,
        session: SessionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let choice = Choice {
            input: None,
            name: "test.exe".into(),
            label: String::new(),
            source: RecordingSource::Application(42, Arc::new(|| false)),
        };
        self.show_preflight(Some(session), choice, false, window, cx);
    }

    pub(super) fn show_preflight(
        &mut self,
        session: Option<SessionId>,
        choice: Choice,
        mic: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        self.preflight = Some(Preflight {
            inline: false,
            session,
            choice,
            mic,
            levels: Levels::default(),
            trial: None,
            checking: None,
            storage_error: None,
            storage_root: crate::portable::AUDIO_ROOT.get().cloned(),
            gate: lock::times_gated(cx),
            message: "空格试音 8 秒，不保存声音。按 Enter 开始录音。",
            focus,
        });
        cx.notify();
    }

    pub(crate) fn cancel_preflight(&mut self, cx: &mut Context<Self>) {
        if let Some(p) = self.preflight.take() {
            if p.inline {
                self.send_meter(Levels::default(), false, None, cx);
            }
            let session = p.session;
            drop(p.trial);
            self.abandon_source(session.as_ref(), cx);
            cx.notify();
        }
    }

    fn send_meter(
        &self,
        levels: Levels,
        running: bool,
        info: Option<&'static str>,
        cx: &mut Context<Self>,
    ) {
        let mixer = self.workspace.read(cx).mixer.clone();
        mixer.update(cx, |panel, cx| panel.report(levels, running, info, cx));
    }

    fn toggle_preflight_mic(&mut self, cx: &mut Context<Self>) {
        let Some(p) = self.preflight.as_mut() else {
            return;
        };
        if p.checking.is_some() || matches!(p.choice.source, RecordingSource::Microphone) {
            return;
        }
        // Drop the trial before changing scope. Enabling the mic never starts it.
        drop(p.trial.take());
        p.levels = Levels::default();
        p.mic = !p.mic;
        p.message = if p.mic {
            "将录制麦克风和播放声，按空格重新试音。"
        } else {
            "只录播放声，按空格重新试音。"
        };
        cx.notify();
    }

    pub(super) fn confirm_preflight(&mut self, cx: &mut Context<Self>) {
        let Some(p) = self.preflight.as_mut() else {
            return;
        };
        if p.checking.is_some() {
            return;
        }
        if p.session.is_none()
            && let Some(root) = p.storage_root.clone()
        {
            drop(p.trial.take());
            p.levels.peaks = [0.; 2];
            p.message = "正在检查录音目录和可用空间…";
            p.storage_error = None;
            let work = cx
                .background_executor()
                .spawn(async move { crate::portable::new_recording_ready(&root) });
            p.checking = Some(cx.spawn(async move |this, cx| {
                let result = work.await;
                let _ = this.update(cx, |this, cx| {
                    let Some(p) = this.preflight.as_mut() else {
                        return;
                    };
                    p.checking = None;
                    if p.gate != lock::times_gated(cx)
                        || lock::is_gated(cx)
                        || this.shutdown_begun()
                    {
                        this.cancel_preflight(cx);
                    } else if let Err(error) = result {
                        if let Some(p) = this.preflight.as_mut() {
                            p.storage_error = Some(format!("无法开始录音。{error}").into());
                            p.message = "请检查录音目录后重试。";
                        }
                        cx.notify();
                    } else {
                        this.finish_preflight(cx);
                    }
                });
            }));
            cx.notify();
            return;
        }
        self.finish_preflight(cx);
    }

    fn finish_preflight(&mut self, cx: &mut Context<Self>) {
        if let Some(p) = self.preflight.take() {
            drop(p.trial);
            if p.gate != lock::times_gated(cx) || lock::is_gated(cx) || self.shutdown_begun() {
                self.abandon_source(p.session.as_ref(), cx);
            } else if !source_alive(&p.choice.source) {
                self.abandon_source(p.session.as_ref(), cx);
                self.status(
                    ("目标应用已退出，请重新选择录音来源。".to_owned(), "zh"),
                    cx,
                );
            } else if let Some(session) = p.session {
                self.start_selected(session, p.choice, p.mic, cx);
            } else {
                self.start_new_selection(p.choice, p.mic, cx);
            }
            cx.notify();
        }
    }

    pub(super) fn preview_levels(&mut self, cx: &mut Context<Self>) {
        if lock::is_gated(cx)
            || self.shutdown_begun()
            || self
                .preflight
                .as_ref()
                .is_some_and(|p| p.gate != lock::times_gated(cx))
        {
            self.cancel_preflight(cx);
            return;
        }
        let Some(p) = self.preflight.as_mut() else {
            return;
        };
        if p.checking.is_some() {
            return;
        }
        p.storage_error = None;
        p.levels = Levels::default();
        if p.trial.take().is_some() {
            p.message = "试音已停止，未保存音频。";
            cx.notify();
            return;
        }
        if !source_alive(&p.choice.source) {
            p.message = "应用已退出，请重新选择。";
            cx.notify();
            return;
        }
        let input = p.choice.input.clone();
        let source = p.choice.source.clone();
        let mic = p.mic;
        let runtime = self.runtime.clone();
        p.message = if matches!(source, RecordingSource::Microphone) {
            "请说几句话。8 秒后结束，不保存音频。"
        } else {
            "请让所选来源播放声音。8 秒后结束，不保存音频。"
        };
        p.trial = Some(cx.spawn(async move |this, cx| {
            let (tx, mut rx) = watch::channel(Levels::default());
            let prefs = crate::meeting::config::preferences(&runtime).await;
            let result = match prefs {
                Ok(prefs) => {
                    if !this
                        .update(cx, |this, cx| {
                            !lock::is_gated(cx)
                                && !this.shutdown_begun()
                                && this
                                    .preflight
                                    .as_ref()
                                    .is_some_and(|p| p.gate == lock::times_gated(cx))
                        })
                        .unwrap_or(false)
                    {
                        return;
                    }
                    let device = input.unwrap_or_else(|| prefs.text("microphone_device"));
                    let reply = runtime.service(move |_| async move {
                        if tx.is_closed() {
                            return Ok(());
                        }
                        let config = CaptureConfig {
                            sample_rate: 16000,
                            chunk_size: 320,
                            mic_device: (!device.is_empty()).then_some(device),
                            enable_aec: false,
                        };
                        if !source_alive(&source) {
                            let _ = tx.send(Levels {
                                target_exited: true,
                                ..Levels::default()
                            });
                            return Ok(());
                        }
                        let stream = anlg_audio_actual::preview_stream(config, source.clone(), mic);
                        measure(stream, tx, TRIAL_DURATION, source).await;
                        Ok(())
                    });
                    match reply {
                        Ok(reply) => {
                            while rx.changed().await.is_ok() {
                                let levels = *rx.borrow_and_update();
                                if !this
                                    .update(cx, |this, cx| {
                                        if lock::is_gated(cx) || this.closing {
                                            return false;
                                        }
                                        let Some(pre) = this.preflight.as_mut() else {
                                            return false;
                                        };
                                        if pre.gate != lock::times_gated(cx) {
                                            return false;
                                        }
                                        pre.levels = levels;
                                        if pre.inline {
                                            if this.workspace.read(cx).current_route()
                                                != Route::Home
                                            {
                                                this.cancel_preflight(cx);
                                                return false;
                                            }
                                            this.send_meter(levels, true, None, cx);
                                        } else {
                                            cx.notify();
                                        }
                                        true
                                    })
                                    .unwrap_or(false)
                                {
                                    return;
                                }
                            }
                            reply.receive().await
                        }
                        Err(e) => Err(e),
                    }
                }
                Err(e) => Err(e),
            };
            let _ = this.update(cx, |this, cx| {
                if let Some(pre) = this.preflight.as_mut() {
                    pre.trial = None;
                    pre.levels.peaks = [0.; 2];
                    pre.message = if result.is_err() {
                        "试音失败，请检查音频设备。"
                    } else {
                        pre.levels.outcome(
                            pre.mic,
                            !matches!(pre.choice.source, RecordingSource::Microphone),
                        )
                    };
                    if pre.inline {
                        let mut levels = pre.levels;
                        if result.is_err() {
                            levels.failed = [true; 2];
                        }
                        let message = pre.message;
                        this.preflight.take();
                        this.send_meter(levels, false, Some(message), cx);
                    }
                    cx.notify();
                }
            });
        }));
        cx.notify();
    }

    pub(crate) fn render_preflight(
        &self,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let p = self.preflight.as_ref()?;
        if p.inline {
            return None;
        }
        let colors = theme(window);
        let testing = p.trial.is_some();
        let checking = p.checking.is_some();
        let (target, output) = match &p.choice.source {
            RecordingSource::Microphone => ("随手记 · 仅麦克风".to_owned(), false),
            RecordingSource::System | RecordingSource::Endpoint(_) => {
                ("全部电脑声音 · 包含其他应用".to_owned(), true)
            }
            RecordingSource::Application(pid, _) => {
                let name = &p.choice.name;
                let target = match super::meeting_name(name) {
                    Some(app) => format!("{app} · {name} · PID {pid} · 含子进程"),
                    None => format!("{name}  ·  PID {pid}  ·  包含子进程"),
                };
                (target, true)
            }
        };
        let scope = match (&p.choice.source, p.mic) {
            (RecordingSource::Application(..), mic)
                if super::meeting_name(&p.choice.name).is_some() =>
            {
                Some(if mic {
                    "请在对方说话时试音，分别检查两路电平。戴耳机可减少外放串音。"
                } else {
                    "只录应用声音。对方说话时若电平不动，请切换到标有「正在播放」的进程。"
                })
            }
            (RecordingSource::Application(..), true) => {
                Some("浏览器可能包含其他标签页。麦克风也会录到外放声音。")
            }
            (RecordingSource::Application(..), false) => {
                Some("浏览器可能包含同一进程树的其他标签页。")
            }
            (RecordingSource::System | RecordingSource::Endpoint(_), _) => {
                Some("将录制所有应用的播放声音，包括通知和其他通话。")
            }
            _ => None,
        };
        let compact = window.viewport_size().height < px(500.);
        let reduced = cx.reduce_motion() || (!cx.is_test() && crate::platform::os::reduce_motion());
        let row = |i: usize, title: &'static str, enabled: bool| {
            let power = p.levels.peaks[i];
            let text = p.levels.status(i, enabled, testing);
            let lit = if testing && enabled && !p.levels.failed[i] {
                (meter(power) * 24.).ceil() as usize
            } else {
                0
            };
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            gpui::svg()
                                .path(if i == 0 {
                                    "catalog/Mic01Icon.svg"
                                } else {
                                    "meeting/AudioWaveformIcon.svg"
                                })
                                .size(px(16.))
                                .text_color(if enabled {
                                    colors.primary
                                } else {
                                    colors.muted_foreground
                                }),
                        )
                        .child(div().font_weight(crate::ui::theme::MEDIUM).child(title))
                        .child(div().flex_1())
                        .child(
                            div()
                                .text_xs()
                                .text_color(if p.levels.failed[i] {
                                    colors.destructive
                                } else {
                                    colors.muted_foreground
                                })
                                .child(text),
                        )
                        .when(i == 0 && output, |el| {
                            el.child(
                                crate::product::recording_switch(
                                    "preflight-mic",
                                    p.mic,
                                    !checking,
                                    &colors,
                                    cx.listener(|this, _, _, cx| this.toggle_preflight_mic(cx)),
                                )
                                .aria_label("录制麦克风，按 M 切换"),
                            )
                        }),
                )
                .when(enabled && (testing || p.levels.completed), |row| {
                    row.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(2.))
                            .h(px(if compact { 22. } else { 34. }))
                            .children(p.levels.history.iter().map(|sample| {
                                let value = sample.map(|peaks| peaks[i]);
                                let fraction = value.map(meter).unwrap_or(0.);
                                let ink = if reduced && testing || value.is_none() {
                                    colors.border
                                } else if fraction <= 0. {
                                    colors.muted_foreground.opacity(0.45)
                                } else if fraction >= 1. {
                                    colors.destructive
                                } else {
                                    crate::meeting::wave::ink(&colors, i)
                                };
                                div().flex_1().rounded(px(3.)).bg(ink).h(px(
                                    if reduced && testing {
                                        2.
                                    } else {
                                        2. + fraction * if compact { 20. } else { 32. }
                                    },
                                ))
                            })),
                    )
                })
                .when(!p.levels.completed || !enabled, |row| {
                    row.child(div().flex().gap(px(3.)).children((0..24).map(|n| {
                        div()
                            .flex_1()
                            .h(px(if compact { 6. } else { 9. }))
                            .rounded(px(3.))
                            .bg(if n >= lit {
                                colors.border
                            } else if n == 23 {
                                colors.destructive
                            } else {
                                colors.primary
                            })
                    })))
                })
        };
        let panel = div()
            .id("klein-source-panel")
            .w(px(462.))
            .max_w_full()
            .max_h_full()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(if compact { 10. } else { 16. }))
            .p(px(if compact { 14. } else { 22. }))
            .rounded(px(22.))
            .shadow_lg()
            .bg(colors.card)
            .text_color(colors.foreground)
            .text_sm()
            .border_1()
            .border_color(colors.border)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .flex_shrink_0()
                    .child(
                        div()
                            .size(px(42.))
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(14.))
                            .bg(colors.accent)
                            .child(
                                gpui::svg()
                                    .path(if output {
                                        "meeting/AudioWaveformIcon.svg"
                                    } else {
                                        "catalog/Mic01Icon.svg"
                                    })
                                    .size(px(22.))
                                    .text_color(colors.primary),
                            ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_size(px(18.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(if testing {
                                        "正在试音"
                                    } else {
                                        "录音准备"
                                    }),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_xs()
                                    .text_color(colors.muted_foreground)
                                    .child(target),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_shrink_0()
                    .bg(colors.muted)
                    .rounded(px(15.))
                    .p(px(if compact { 10. } else { 16. }))
                    .gap(px(if compact { 10. } else { 14. }))
                    .when(output, |el| {
                        el.child(row(
                            1,
                            if matches!(
                                &p.choice.source,
                                RecordingSource::System | RecordingSource::Endpoint(_)
                            ) {
                                "电脑声音"
                            } else {
                                "应用声音"
                            },
                            true,
                        ))
                        .child(div().h(px(1.)).bg(colors.border))
                    })
                    .child(row(0, "麦克风", p.mic))
                    .when(testing || p.levels.completed, |v| {
                        v.child(div().text_xs().text_color(colors.muted_foreground).child(
                            if reduced && testing {
                                "试音结束后显示音量变化"
                            } else {
                                "试音峰值    0 至 8 秒  ·  每格 0.25 秒"
                            },
                        ))
                    }),
            )
            .children(scope.map(|text| {
                div()
                    .text_xs()
                    .text_color(colors.muted_foreground)
                    .child(text)
            }))
            .child(
                div()
                    .text_xs()
                    .text_color(if p.storage_error.is_some() {
                        colors.destructive
                    } else {
                        colors.muted_foreground
                    })
                    .child(p.storage_error.clone().unwrap_or_else(|| p.message.into())),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .flex_wrap()
                    .child(
                        Button::new("klein-cancel", ButtonVariant::Ghost, &colors)
                            .label("取消")
                            .on_click(cx.listener(|this, _, _, cx| this.cancel_preflight(cx))),
                    )
                    .child(
                        Button::new("klein-reselect", ButtonVariant::Ghost, &colors)
                            .label("切换来源")
                            .on_click(cx.listener(|this, _, window, cx| {
                                if let Some(p) = this.preflight.take() {
                                    drop(p.trial);
                                    this.choose_with_mic(p.session, p.mic, window, cx);
                                    cx.notify();
                                }
                            })),
                    )
                    .child(div().flex_1())
                    .child(
                        Button::new("klein-test", ButtonVariant::Secondary, &colors)
                            .disabled(checking)
                            .label(if testing { "停止试音" } else { "试音" })
                            .on_click(cx.listener(|this, _, _, cx| this.preview_levels(cx))),
                    )
                    .child(
                        Button::new("klein-start", ButtonVariant::Primary, &colors)
                            .disabled(checking)
                            .label(if checking {
                                "检查中…"
                            } else {
                                "开始录音"
                            })
                            .on_click(cx.listener(|this, _, _, cx| this.confirm_preflight(cx))),
                    ),
            );
        Some(
            div()
                .id("klein-record-preflight")
                .absolute()
                .inset_0()
                .occlude()
                .track_focus(&p.focus)
                .flex()
                .items_center()
                .justify_center()
                .p_3()
                .bg(gpui::black().opacity(0.25))
                .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                    if event.is_held {
                        return;
                    }
                    match event.keystroke.key.as_str() {
                        "escape" => this.cancel_preflight(cx),
                        "enter" => this.confirm_preflight(cx),
                        "space" => this.preview_levels(cx),
                        "m" if !event.keystroke.modifiers.control
                            && !event.keystroke.modifiers.alt
                            && !event.keystroke.modifiers.platform =>
                        {
                            this.toggle_preflight_mic(cx)
                        }
                        _ => return,
                    }
                    cx.stop_propagation();
                }))
                .child(panel)
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn klein_source_trial_peak_history_has_independent_time_buckets() {
        let mut levels = Levels::default();
        levels.remember(Duration::ZERO, [0.3, 0.7]);
        levels.remember(Duration::from_millis(249), [0.9, 0.2]);
        levels.remember(Duration::from_millis(250), [0., 0.]);
        levels.remember(TRIAL_DURATION, [0.1, 1.]);
        assert_eq!(levels.history[0], Some([0.9, 0.7]));
        assert_eq!(levels.history[1], Some([0., 0.]));
        assert_eq!(levels.history[2], None);
        assert_eq!(levels.history[PEAK_COLUMNS - 1], Some([0.1, 1.]));
    }

    #[tokio::test]
    async fn klein_source_meter_reports_two_independent_peaks() {
        let values = vec![
            Ok(CaptureEvent::ChannelReady {
                channel: CaptureChannel::Mic,
                device: None,
            }),
            Ok(CaptureEvent::ChannelReady {
                channel: CaptureChannel::Speaker,
                device: None,
            }),
            Ok(CaptureEvent::Frame(anlg_audio::CaptureFrame {
                raw_mic: Arc::from([0.2, -0.8]),
                raw_speaker: Arc::from([0.1, -0.4]),
                aec_mic: None,
            })),
        ];
        let stream = CaptureStream::with_events(
            futures::stream::iter(values).chain(futures::stream::pending()),
        );
        let (tx, mut rx) = watch::channel(Levels::default());
        let task = tokio::spawn(measure(
            stream,
            tx,
            Duration::from_secs(1),
            RecordingSource::System,
        ));
        let levels = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                rx.changed().await.unwrap();
                let state = *rx.borrow();
                if state.peaks[0] > 0. {
                    break state;
                }
            }
        })
        .await
        .unwrap();
        assert_eq!(levels.ready, [true, true]);
        assert_eq!(levels.peaks, [0.8, 0.4]);
        assert!(levels.history.contains(&Some([0.8, 0.4])));
        assert!(
            tokio::time::timeout(Duration::from_secs(2), task)
                .await
                .unwrap()
                .is_ok()
        );
    }

    #[tokio::test]
    async fn klein_source_preview_ends_when_target_exits_even_without_frames() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let alive = Arc::new(AtomicBool::new(true));
        let watcher = alive.clone();
        let source =
            RecordingSource::Application(42, Arc::new(move || watcher.load(Ordering::SeqCst)));
        let (tx, mut rx) = watch::channel(Levels::default());
        let stream = CaptureStream::with_events(futures::stream::pending());
        let task = tokio::spawn(measure(stream, tx, Duration::from_secs(8), source));
        rx.changed().await.unwrap();
        assert!(!rx.borrow().target_exited);
        alive.store(false, Ordering::SeqCst);
        tokio::time::timeout(Duration::from_secs(1), task)
            .await
            .unwrap()
            .unwrap();
        assert!(rx.borrow().target_exited);
        assert!(rx.borrow().outcome(true, true).contains("退出"));
    }

    #[test]
    fn klein_source_trial_status_distinguishes_waiting_silence_and_failure() {
        let mut levels = Levels::default();
        assert_eq!(levels.status(1, true, false), "待试音");
        assert_eq!(levels.status(1, true, true), "等待播放声音");
        levels.ready[1] = true;
        assert_eq!(levels.status(1, true, true), "静音");
        levels.completed = true;
        assert_eq!(levels.status(1, true, false), "未检测到声音");
        levels.heard[1] = true;
        assert_eq!(levels.status(1, true, false), "已检测到声音");
        levels.failed[1] = true;
        assert_eq!(levels.status(1, true, false), "设备不可用");
        assert_eq!(levels.status(1, false, false), "已关闭");
    }

    #[test]
    fn klein_source_trial_result_accounts_only_for_enabled_tracks() {
        let mut levels = Levels::default();
        assert!(levels.outcome(true, true).contains("两路"));
        levels.heard[1] = true;
        assert!(levels.outcome(true, true).contains("麦克风"));
        levels.failed[0] = true;
        assert!(levels.outcome(false, true).contains("已检测到"));
        assert!(levels.outcome(true, true).contains("不可用"));
        levels.failed = [false; 2];
        levels.heard = [true, false];
        assert!(levels.outcome(true, false).contains("已检测到"));
        assert!(levels.outcome(true, true).contains("播放"));
        levels.output_muted = true;
        assert!(levels.outcome(false, true).contains("静音"));
        assert!(!levels.outcome(true, false).contains("静音"));
        levels.heard[1] = true;
        assert!(levels.outcome(false, true).contains("已检测到"));
    }

    #[test]
    fn klein_source_meter_matches_input() {
        assert_eq!(peak(&[f32::NAN, -0.25, 0.1]), 0.25);
        assert_eq!(meter(0.), 0.);
        assert_eq!(meter(peak(&[1.4])), 1.);
        assert!((meter(0.1) - 2. / 3.).abs() < 0.001);
    }
    #[tokio::test]
    async fn klein_source_meter_releases_silent_device_on_cancel() {
        let (tx, rx) = watch::channel(Levels::default());
        let stream = CaptureStream::with_events(futures::stream::pending());
        let task = tokio::spawn(measure(
            stream,
            tx,
            Duration::from_secs(8),
            RecordingSource::Microphone,
        ));
        drop(rx);
        tokio::time::timeout(Duration::from_secs(1), task)
            .await
            .unwrap()
            .unwrap();
    }
}

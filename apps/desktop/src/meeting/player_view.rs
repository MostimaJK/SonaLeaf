use std::path::PathBuf;
use std::time::Duration;

use desktop_runtime::{RuntimeHandle, SessionId};
use gpui::{
    Bounds, Context, FontWeight, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, Point,
    Render, Task, Window, canvas, div, point, prelude::*, px, rgb, size, svg,
};

use super::playback::{Command, Playback, RATES, Snapshot, State};
use super::upload::Uploads;
use crate::ui::a11y::Accessible;
use crate::{
    ui::theme::{Theme, monospace_font, radius, theme},
    workspace::resource_list,
};

const BAR_WIDTH: f32 = 3.;
const BAR_GAP: f32 = 2.;
const HEIGHT: f32 = 24.;
const LIGHT_TRACKS: [(u32, u32); 2] = [(0xabc0f5, 0x002fa7), (0x9fd7dd, 0x087f91)];
const DARK_TRACKS: [(u32, u32); 2] = [(0x465c90, 0xa8c3ff), (0x35616c, 0x72dbea)];

pub struct PlayerView {
    playback: Playback,
    snapshot: Snapshot,
    path: Option<PathBuf>,
    bounds: Option<Bounds<Pixels>>,
    dragging: bool,
    rates_open: bool,
    rate_button_hovered: bool,
    menu: Option<Point<Pixels>>,
    recording: Option<(RuntimeHandle, SessionId)>,
    _poll: Task<()>,
}

#[derive(Clone, Copy)]
enum MenuAction {
    Play,
    Pause,
    Stop,
    Delete,
}

fn menu_items(state: State) -> Vec<Option<(MenuAction, &'static str)>> {
    let mut items = vec![Some(match state {
        State::Paused => (MenuAction::Play, "Resume"),
        State::Stopped => (MenuAction::Play, "Play"),
        State::Playing => (MenuAction::Pause, "Pause"),
    })];
    if state != State::Stopped {
        items.push(Some((MenuAction::Stop, "Stop")));
    }
    items.push(None);
    items.push(Some((MenuAction::Delete, "Delete recording")));
    items
}

impl PlayerView {
    pub fn new(playback: Playback, cx: &mut Context<Self>) -> Self {
        let poll = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                if this
                    .update(cx, |this, cx| {
                        let snapshot = this.playback.snapshot();
                        if snapshot.revision != this.snapshot.revision {
                            this.snapshot = snapshot;
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        let snapshot = playback.snapshot();
        Self {
            playback,
            snapshot,
            path: None,
            bounds: None,
            dragging: false,
            rates_open: false,
            rate_button_hovered: false,
            menu: None,
            recording: None,
            _poll: poll,
        }
    }

    pub fn set_recording(&mut self, runtime: RuntimeHandle, session: SessionId) {
        self.recording = Some((runtime, session));
    }

    fn menu_action(&mut self, action: MenuAction, cx: &mut Context<Self>) {
        self.menu = None;
        self.rates_open = false;
        match action {
            MenuAction::Play => self.command(Command::Play, cx),
            MenuAction::Pause => self.command(Command::Pause, cx),
            MenuAction::Stop => self.command(Command::Stop, cx),
            MenuAction::Delete => {
                if let Some((runtime, session)) = self.recording.clone() {
                    Uploads::global(cx).update(cx, |uploads, cx| {
                        uploads.delete_recording(&runtime, session, cx)
                    });
                }
            }
        }
        cx.notify();
    }

    fn menu_rows(
        &self,
        cx: &mut gpui::App,
    ) -> Vec<Option<(MenuAction, crate::i18n::LocalizedText, bool)>> {
        let deleting = self
            .recording
            .as_ref()
            .is_none_or(|(_, session)| Uploads::global(cx).read(cx).deleting(session));
        let state = self.snapshot.state();
        menu_items(state)
            .into_iter()
            .map(|item| {
                item.map(|(action, label)| {
                    let localized = match action {
                        MenuAction::Play if state == State::Paused => {
                            crate::i18n::t_resolved("Resume", cx)
                        }
                        MenuAction::Pause => crate::i18n::t_resolved("Pause", cx),
                        MenuAction::Stop => crate::i18n::t_resolved("Stop", cx),
                        _ => crate::i18n::LocalizedText::english(label),
                    };
                    (
                        action,
                        localized,
                        matches!(action, MenuAction::Delete) && deleting,
                    )
                })
            })
            .collect()
    }

    fn open_menu(&mut self, position: Point<Pixels>, window: &Window, cx: &mut Context<Self>) {
        let (mut items, mut actions, mut separator) = (Vec::new(), Vec::new(), false);
        for row in self.menu_rows(cx) {
            let Some((action, label, disabled)) = row else {
                separator = true;
                continue;
            };
            let item = resource_list::MenuItem::new(label.text).disabled(disabled);
            items.push(if separator {
                item.after_separator()
            } else {
                item
            });
            actions.push(action);
            separator = false;
        }
        if !resource_list::native_context_menu(
            position,
            &items,
            window,
            cx,
            move |this, index, _, cx| {
                use crate::application::lock;
                if let Some((_, session)) = &this.recording
                    && lock::note_access(session, cx) != lock::NoteAccess::Open
                {
                    return;
                }
                if let Some(action) = actions.get(index) {
                    this.menu_action(*action, cx);
                }
            },
        ) {
            self.menu = Some(position);
        }
        cx.notify();
    }

    fn context_menu(
        &self,
        position: Point<Pixels>,
        colors: Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        gpui::deferred(
            gpui::anchored().position(position).snap_to_window().child(
                resource_list::context_menu(colors)
                    .id("timeline-menu")
                    .occlude()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                        this.menu = None;
                        cx.notify();
                    }))
                    .children(self.menu_rows(cx).into_iter().enumerate().map(
                        move |(index, row)| {
                            let Some((action, localized, disabled)) = row else {
                                return div()
                                    .id(("timeline-menu-separator", index))
                                    .mx(px(-4.))
                                    .my_1()
                                    .h(px(1.))
                                    .bg(colors.muted)
                                    .into_any_element();
                            };
                            crate::i18n::locale_scope(
                                ("timeline-menu-locale", index),
                                localized.locale,
                                div()
                                    .id(("timeline-menu", index))
                                    .a11y_menu_item(localized.text)
                                    .a11y_disabled(disabled)
                                    .h(px(30.))
                                    .px_3()
                                    .rounded(radius::FULL)
                                    .flex()
                                    .items_center()
                                    .text_sm()
                                    .text_color(colors.foreground)
                                    .when_else(
                                        disabled,
                                        |item| item.opacity(0.5),
                                        |item| {
                                            item.cursor_pointer()
                                                .hover(move |style| style.bg(colors.accent))
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    cx.stop_propagation();
                                                    this.menu_action(action, cx);
                                                }))
                                        },
                                    )
                                    .child(localized.text),
                            )
                            .into_any_element()
                        },
                    )),
            ),
        )
        .with_priority(2)
    }

    pub fn open(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.path = Some(path.clone());
        self.command(Command::Open(path), cx);
    }

    #[cfg(test)]
    pub(crate) fn loaded_playback_path(&self) -> Option<PathBuf> {
        self.playback.snapshot().path
    }

    fn command(&mut self, command: Command, cx: &mut Context<Self>) {
        if let Err(error) = self.playback.send(command) {
            self.snapshot.error = Some(error);
        }
        cx.notify();
    }

    fn step_seek(&mut self, seconds: f32, cx: &mut Context<Self>) {
        let position = self.snapshot.position.as_secs_f32() + seconds;
        let target = position.clamp(0., self.snapshot.duration.as_secs_f32());
        self.command(
            Command::Seek(std::time::Duration::from_secs_f32(target)),
            cx,
        );
    }

    fn seek(&mut self, x: Pixels, cx: &mut Context<Self>) {
        if let Some(bounds) = self.bounds {
            let fraction = ((x - bounds.left()) / bounds.size.width).clamp(0., 1.);
            self.command(Command::Seek(self.snapshot.duration.mul_f32(fraction)), cx);
        }
    }
}

fn clock(seconds: f32) -> String {
    let seconds = seconds.max(0.) as u64;
    format!("{:02}:{:02}", seconds / 60, seconds % 60)
}

fn rate_label(rate: f32) -> String {
    format!("{rate}x")
}

fn bars(peaks: &[[f32; 2]], width: f32) -> Vec<[f32; 2]> {
    let count = (width / (BAR_WIDTH + BAR_GAP)).floor().max(0.) as usize;
    if peaks.is_empty() || count == 0 {
        return Vec::new();
    }
    (0..count)
        .map(|index| {
            let start = index * peaks.len() / count;
            let end = ((index + 1) * peaks.len() / count)
                .max(start + 1)
                .min(peaks.len());
            peaks[start..end]
                .iter()
                .fold([0_f32; 2], |a, b| [a[0].max(b[0]), a[1].max(b[1])])
        })
        .collect()
}

impl Render for PlayerView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let track = self.snapshot.tracks.selected();
        let colors = theme(window);
        let row = div()
            .relative()
            .w_full()
            .flex()
            .items_center()
            .gap_2()
            .px_2().rounded(px(12.)).bg(colors.muted)
            .py(px(6.))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    this.open_menu(event.position, window, cx);
                    cx.stop_propagation();
                }),
            );
        let menu = self
            .menu
            .map(|position| self.context_menu(position, colors, cx));
        let row = row.children(menu);
        if let Some(error) = &self.snapshot.error {
            return row
                .h(px(40.))
                .text_xs()
                .text_color(colors.muted_foreground)
                .child(error.to_string());
        }
        let peaks = if self.path.is_some() && self.path == self.snapshot.path {
            self.snapshot.waveform.clone()
        } else {
            Default::default()
        };
        let position = self.snapshot.position.as_secs_f32();
        let duration = self.snapshot.duration.as_secs_f32();
        let progress = if duration > 0. {
            (position / duration).clamp(0., 1.)
        } else {
            0.
        };
        let view = cx.entity().downgrade();
        let channels = if crate::ui::theme::is_dark(window) { DARK_TRACKS } else { LIGHT_TRACKS };
        let waveform = canvas(
            move |bounds, _, cx| {
                let _ = view.update(cx, |view, _| view.bounds = Some(bounds));
            },
            move |bounds, _, window, _| {
                let bars = bars(&peaks, f32::from(bounds.size.width));
                let cursor = bounds.left() + bounds.size.width * progress;
                let middle = bounds.center().y;
                for (index, bar) in bars.iter().enumerate() {
                    let left = bounds.left() + px(index as f32 * (BAR_WIDTH + BAR_GAP));
                    for (channel, (wave, played)) in channels.iter().enumerate() {
                        if track != 0 && track != channel + 1 {
                            continue;
                        }
                        let height =
                            (bar[channel] * HEIGHT * if track == 0 { 0.5 } else { 1. }).max(1.);
                        let top = match (track, channel) {
                            (0, 0) => middle - px(height),
                            (0, _) => middle,
                            _ => middle - px(height / 2.),
                        };
                        let bar_bounds =
                            Bounds::new(point(left, top), size(px(BAR_WIDTH), px(height)));
                        let color = if left < cursor { *played } else { *wave };
                        window.paint_quad(radius::pill_fill(bar_bounds, rgb(color)));
                    }
                }
                if duration > 0. {
                    window.paint_quad(radius::pill_fill(
                        Bounds::new(
                            point(cursor - px(1.), bounds.top()),
                            size(px(2.), px(HEIGHT)),
                        ),
                        colors.foreground,
                    ));
                }
            },
        )
        .size_full();
        let mono = monospace_font(cx);
        let state = self.snapshot.state();
        let playing = state == State::Playing;
        let transport = if playing {
            crate::i18n::t_resolved("Pause", cx)
        } else {
            crate::i18n::LocalizedText::english("Play")
        };
        row.child(
            div()
                .id("play-pause")
                .debug_selector(|| "play-pause".into())
                .a11y_button(transport.text)
                .a11y_language(transport.locale)
                .size(px(32.))
                .rounded(radius::FULL)
                .flex()
                .flex_shrink_0()
                .items_center()
                .justify_center()
                .border_1()
                .border_color(colors.primary)
                .bg(colors.primary)
                .cursor_pointer()
                .hover(|style| style.bg(colors.primary.opacity(0.9)))
                .child(
                    svg()
                        .path(if playing {
                            "meeting/PauseIcon.svg"
                        } else {
                            "meeting/PlayIcon.svg"
                        })
                        .size(px(14.))
                        .text_color(colors.primary_foreground),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.command(
                        if playing {
                            Command::Pause
                        } else {
                            Command::Play
                        },
                        cx,
                    )
                })),
        )
        .child(
            div()
                .flex()
                .flex_shrink_0()
                .items_center()
                .gap_1()
                .font_family(mono.clone())
                .text_xs()
                .line_height(px(16.))
                .text_color(colors.muted_foreground)
                .child(clock(position))
                .child("/")
                .child(clock(duration)),
        )
        .when(
            self.snapshot.stereo && self.path == self.snapshot.path,
            |row| {
                let zh = crate::i18n::current_locale(cx).starts_with("zh");
                let labels = if zh {
                    ["混合", "左轨", "右轨"]
                } else {
                    ["Mix", "Left", "Right"]
                };
                let label = labels[track];
                let description = if zh {
                    format!("当前播放{label}，点击切换为{}", labels[(track + 1) % 3])
                } else {
                    format!("Playing {label}, switch to {}", labels[(track + 1) % 3])
                };
                row.child(
                    div()
                        .id("playback-track")
                        .debug_selector(|| "playback-track".into())
                        .a11y_button(description)
                        .h_6()
                        .w(px(52.))
                        .flex_shrink_0()
                        .rounded(radius::FULL)
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_xs()
                        .bg(colors.accent)
                        .text_color(colors.foreground)
                        .when(track != 0, |button| {
                            button.bg(colors.primary).text_color(colors.primary_foreground)
                        })
                        .cursor_pointer()
                        .child(label)
                        .on_click(cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.snapshot.tracks.cycle();
                            cx.notify();
                        })),
                )
            },
        )
        .map(|row| {
            let current_label = rate_label(self.snapshot.rate);
            row.child(
                div()
                    .relative()
                    .flex_shrink_0()
                    .child(
                        div()
                            .id("playback-rate")
                            .debug_selector(|| "playback-rate".into())
                            .a11y_button(format!("Playback speed, {current_label}"))
                            .aria_expanded(self.rates_open)
                            .h_6()
                            .px_2()
                            .rounded(radius::FULL)
                            .flex()
                            .items_center()
                            .justify_center()
                            .border_1()
                            .border_color(colors.border)
                            .bg(colors.card)
                            .shadow_xs()
                            .cursor_pointer()
                            .hover(|style| style.bg(colors.accent))
                            .font_family(mono.clone())
                            .text_xs()
                            .text_color(colors.muted_foreground)
                            .child(current_label)
                            .on_hover(cx.listener(|this, hovered, _, _| {
                                this.rate_button_hovered = *hovered;
                            }))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.rates_open = !this.rates_open;
                                cx.notify();
                            })),
                    )
                    .when(self.rates_open, |container| {
                        container.child(
                            div().absolute().top(px(28.)).left_0().child(
                                gpui::deferred(
                                    gpui::anchored()
                                        .anchor(gpui::Anchor::TopLeft)
                                        .snap_to_window()
                                        .child(
                                            div()
                                                .id("playback-rate-menu")
                                                .a11y_group(gpui::Role::Menu, "Playback speed")
                                                .occlude()
                                                .p_1()
                                                .overflow_hidden()
                                                .rounded(radius::LG)
                                                .border_1()
                                                .border_color(colors.border)
                                                .bg(colors.card)
                                                .shadow_md()
                                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                    cx.stop_propagation()
                                                })
                                                .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                                                    if !this.rate_button_hovered {
                                                        this.rates_open = false;
                                                        cx.notify();
                                                    }
                                                }))
                                                .children(RATES.into_iter().enumerate().map(
                                                    |(index, rate)| {
                                                        let current = rate == self.snapshot.rate;
                                                        let label = rate_label(rate);
                                                        div()
                                                            .id(("rate", index))
                                                            .a11y_menu_radio(label.clone(), current)
                                                            .px_3()
                                                            .py_1()
                                                            .rounded(radius::FULL)
                                                            .font_family(mono.clone())
                                                            .text_xs()
                                                            .cursor_pointer()
                                                            .text_color(if current {
                                                                colors.foreground
                                                            } else {
                                                                colors.muted_foreground
                                                            })
                                                            .when(current, |item| {
                                                                item.font_weight(
                                                                    FontWeight::SEMIBOLD,
                                                                )
                                                            })
                                                            .hover(|style| style.bg(colors.accent))
                                                            .child(label)
                                                            .on_click(cx.listener(
                                                                move |this, _, _, cx| {
                                                                    cx.stop_propagation();
                                                                    this.rates_open = false;
                                                                    this.command(
                                                                        Command::Rate(rate),
                                                                        cx,
                                                                    );
                                                                },
                                                            ))
                                                    },
                                                )),
                                        ),
                                )
                                .with_priority(1),
                            ),
                        )
                    }),
            )
        })
        .child(
            div()
                .id("waveform")
                .debug_selector(|| "waveform".into())
                .role(gpui::Role::Slider)
                .aria_label("Playback position")
                .aria_numeric_value(position.into())
                .aria_min_numeric_value(0.)
                .aria_max_numeric_value(duration.into())
                .aria_numeric_value_step(5.)
                .on_a11y_action(gpui::AccessibleAction::Increment, {
                    let view = cx.entity().downgrade();
                    move |_, window, cx| {
                        if crate::ui::a11y::is_window_input_blocked(window, cx) {
                            return;
                        }
                        let _ = view.update(cx, |this, cx| this.step_seek(5., cx));
                    }
                })
                .on_a11y_action(gpui::AccessibleAction::Decrement, {
                    let view = cx.entity().downgrade();
                    move |_, window, cx| {
                        if crate::ui::a11y::is_window_input_blocked(window, cx) {
                            return;
                        }
                        let _ = view.update(cx, |this, cx| this.step_seek(-5., cx));
                    }
                })
                .flex_1()
                .min_w_0()
                .h(px(HEIGHT))
                .cursor_pointer()
                .child(waveform)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, event: &MouseDownEvent, _, cx| {
                        this.dragging = true;
                        this.seek(event.position.x, cx);
                    }),
                )
                .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                    if this.dragging && event.pressed_button == Some(MouseButton::Left) {
                        this.seek(event.position.x, cx);
                    }
                }))
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(|this, _, _, _| this.dragging = false),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn klein_tracks_button_switches_the_loaded_file_only(cx: &mut gpui::TestAppContext) {
        cx.update(crate::ui::theme::UiFonts::init);
        cx.update(|cx| cx.set_global(crate::i18n::LocaleState::default()));
        let (playback, _rx) = Playback::test_channel();
        let (player, cx) = cx.add_window_view(|_, cx| {
            let mut player = PlayerView::new(playback, cx);
            player.path = Some(PathBuf::from("stereo.mp3"));
            player.snapshot.path = player.path.clone();
            player.snapshot.stereo = true;
            player
        });
        let draw = |cx: &mut gpui::VisualTestContext| {
            cx.update(|window, cx| window.draw(cx).clear(cx));
            cx.run_until_parked();
        };
        draw(cx);
        let tracks = player.read_with(cx, |player, _| player.snapshot.tracks.clone());
        assert!(cx.debug_bounds("playback-rate").is_some());
        for expected in [1, 2, 0] {
            let button = cx.debug_bounds("playback-track").unwrap();
            cx.simulate_click(button.center(), gpui::Modifiers::none());
            draw(cx);
            assert_eq!(tracks.selected(), expected);
        }
        player.update(cx, |player, cx| {
            player.snapshot.stereo = false;
            cx.notify();
        });
        draw(cx);
        assert!(cx.debug_bounds("playback-track").is_none());
        assert!(cx.debug_bounds("playback-rate").is_some());
    }

    #[test]
    fn the_timeline_menu_offers_the_transport_action_for_the_player_state() {
        let labels = |state| {
            menu_items(state)
                .into_iter()
                .map(|item| item.map_or("-", |(_, label)| label))
                .collect::<Vec<_>>()
        };
        assert_eq!(labels(State::Stopped), ["Play", "-", "Delete recording"]);
        assert_eq!(
            labels(State::Paused),
            ["Resume", "Stop", "-", "Delete recording"]
        );
        assert_eq!(
            labels(State::Playing),
            ["Pause", "Stop", "-", "Delete recording"]
        );
    }

    #[test]
    fn waveform_bars_keep_each_ranges_loudest_peak() {
        let peaks = [[0.1, 0.2], [0.9, 0.1], [0.3, 0.8], [0.2, 0.2]];
        assert_eq!(bars(&peaks, 10.), [[0.9, 0.2], [0.3, 0.8]]);
        assert_eq!(clock(75.9), "01:15");
    }

    #[test]
    fn playback_rate_labels_cover_supported_speeds_through_3x() {
        let labels: Vec<String> = RATES.into_iter().map(rate_label).collect();
        assert_eq!(
            labels,
            [
                "0.5x", "0.75x", "1x", "1.25x", "1.5x", "1.75x", "2x", "2.5x", "3x"
            ]
        );
    }
}

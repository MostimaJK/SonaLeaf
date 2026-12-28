//! Native Windows home. Keep actions in the same place once the first note exists.
use super::*;
use crate::ui::theme::{MEDIUM, Theme};

pub(in crate::workspace) fn mark(_colors: Theme, size: f32) -> gpui::Div {
    div()
        .size(px(size))
        .flex_shrink_0()
        .child(gpui::img("product/SonaLeafIcon.png").size(px(size)))
}

fn compact_layout(width: Pixels, height: Pixels, timeline: bool) -> bool {
    width < px(470.) || height < px(if timeline { 500. } else { 400. })
}

impl WorkspaceView {
    fn recorder_header(&self, colors: Theme, narrow: bool, cx: &mut Context<Self>) -> gpui::Div {
        let settings = div()
            .id("Settings")
            .a11y_button("录音与转写设置")
            .flex()
            .items_center()
            .gap_2()
            .rounded(radius::LG)
            .py_1()
            .px_2()
            .text_sm()
            .text_color(colors.muted_foreground)
            .cursor_pointer()
            .hover(|s| s.bg(colors.muted).text_color(colors.foreground))
            .child(
                gpui::svg()
                    .path("product/Settings02Icon.svg")
                    .size(px(15.))
                    .text_color(colors.muted_foreground),
            )
            .when(!narrow, |v| v.child("录音与转写设置"))
            .a11y_press(cx, |this, _, cx| {
                this.navigate(Navigate::Open(Route::settings("meetings"), false), cx)
            })
            .on_click(cx.listener(|this, _, _, cx| {
                this.navigate(Navigate::Open(Route::settings("meetings"), false), cx)
            }));
        self.studio_header(colors, cx)
            .child(div().flex_1())
            .child(settings)
    }

    pub(super) fn klein_home(&mut self, window: &Window, cx: &mut Context<Self>) -> gpui::Div {
        let colors = theme(window);
        let timeline = self.home_shows_timeline(cx);
        let height = window.viewport_size().height;
        let width = window.viewport_size().width
            - if self.sidebar_expanded() {
                px(sidebar_column_width(cx))
            } else {
                px(0.)
            }
            - px(crate::chat::reserved_width(&self.chat, window, cx));
        let compact = timeline || compact_layout(width, height, false);
        let enabled = self.ready
            && !self.is_creating()
            && !self.recording.iter().any(|id| !self.undo_offered(id));
        let mixer = self.mixer.clone();
        // The sidebar can leave a narrow mixer even in a wide window.
        let narrow = width < px(525.);
        mixer.update(cx, |panel, cx| panel.layout(enabled, compact, narrow, cx));
        let column = div().relative().size_full().flex().justify_center();
        if self.ready && self.page.is_some() && self.studio.needs_refresh() {
            self.refresh_week(cx);
        }
        if self.studio.pane != 0 {
            self.library
                .update(cx, |library, _| library.klein_header = None);
            let header = self.studio_header(colors, cx);
            let chart =
                (self.studio.pane == 2 && height > px(398.)).then(|| self.week_chart(colors, cx));
            let body = column
                .child(
                    div()
                        .size_full()
                        .max_w(px(HOME_COLUMN_WIDTH))
                        .px_4()
                        .py_2()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(header)
                        .when(self.studio.pane == 1, |v| {
                            v.child(
                                div()
                                    .id("library-file-picker")
                                    .a11y_button("选择音频文件")
                                    .flex()
                                    .gap_2()
                                    .items_center()
                                    .justify_center()
                                    .rounded(radius::LG)
                                    .cursor_pointer()
                                    .border_1()
                                    .border_color(colors.border)
                                    .bg(colors.muted)
                                    .hover(|s| s.bg(colors.accent))
                                    .py_3()
                                    .px_2()
                                    .text_sm()
                                    .text_color(colors.primary)
                                    .child(
                                        gpui::svg()
                                            .path("product/AudioWaveformIcon.svg")
                                            .size(px(16.))
                                            .text_color(colors.primary),
                                    )
                                    .child(if narrow {
                                        "拖入或选择音频"
                                    } else {
                                        "拖入一个音频文件，或点击选择   ·   MP3、WAV、M4A、FLAC 等"
                                    })
                                    .a11y_press(cx, |this, _, cx| this.import_audio_note(None, cx))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.import_audio_note(None, cx)
                                    })),
                            )
                        })
                        .children(chart)
                        .when(self.studio.pane == 2 && height <= px(398.), |v| {
                            v.child("增高窗口后可查看图表")
                        })
                        .when(!timeline, |v| {
                            v.child(
                                div()
                                    .text_color(colors.muted_foreground)
                                    .text_sm()
                                    .child("暂无记录，可从录音台开始或导入音频。"),
                            )
                        })
                        .child(
                            div()
                                .flex_1()
                                .min_h_0()
                                .w_full()
                                .child(self.library.clone()),
                        ),
                )
                .child(LibraryView::marquee_layer(self.library.clone(), cx));
            if self.studio.pane == 1 {
                return div().size_full().child(
                    body.id("library-audio-drop")
                        .drag_over::<gpui::ExternalPaths>(move |style, _, _, _| {
                            style.bg(colors.accent)
                        })
                        .on_drop(cx.listener(|this, paths: &gpui::ExternalPaths, _, cx| {
                            if this.studio.pane != 1 || this.current_route() != Route::Home {
                                return;
                            }
                            match paths.paths() {
                                [path]
                                    if crate::meeting::upload::is_audio(path) && path.is_file() =>
                                {
                                    this.import_audio_note(Some(path.to_owned()), cx)
                                }
                                _ => this.set_status(
                                    ("请一次拖入一个支持的音频文件。".to_string(), "zh"),
                                    cx,
                                ),
                            }
                        })),
                );
            }
            return body;
        }
        if !timeline {
            self.library
                .update(cx, |library, _| library.klein_header = None);
            let bar = div()
                .flex_shrink_0()
                .w_full()
                .max_w(px(HOME_COLUMN_WIDTH))
                .px_2()
                .h(self.library.read(cx).header_height())
                .child(self.library.clone());
            return column.flex_col().items_center().child(bar).child(
                div()
                    .id("home-mixer-scroll")
                    .w_full()
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(
                        div()
                            .w_full()
                            .min_h_full()
                            .flex()
                            .flex_col()
                            .items_center()
                            .pt(px(2.))
                            .child(
                                div()
                                    .w_full()
                                    .max_w(px(HOME_COLUMN_WIDTH))
                                    .px_5()
                                    .py_3()
                                    .flex_shrink_0()
                                    .flex()
                                    .flex_col()
                                    .items_center()
                                    .gap_3()
                                    .child(self.recorder_header(colors, narrow, cx))
                                    .child(mixer)
                                    .when(!narrow && height > px(565.), |v| {
                                        v.child(self.week_strip(colors, cx))
                                    }),
                            ),
                    ),
            );
        }
        let owner = cx.weak_entity();
        let short = height < px(if narrow { 500. } else { 458. }) || width < px(320.);
        let banner = move |app: &mut gpui::App| {
            let (header, strip) = owner
                .update(app, |view, cx| {
                    (
                        view.recorder_header(colors, narrow, cx),
                        (!narrow && height > px(725.)).then(|| view.week_strip(colors, cx)),
                    )
                })
                .unwrap_or_else(|_| (div(), None));
            let owner = owner.clone();
            div()
                .w_full()
                .px_3()
                .flex()
                .flex_col()
                .gap_2()
                .child(header)
                .when_else(
                    short,
                    |v| {
                        v.child(
                            div()
                                .id("compact-recorder")
                                .a11y_button("打开录音面板")
                                .h(px(40.))
                                .rounded(px(11.))
                                .bg(colors.primary)
                                .text_color(colors.primary_foreground)
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_sm()
                                .font_weight(MEDIUM)
                                .child("选择来源并录音")
                                .cursor_pointer()
                                .on_click(move |_, _, cx| {
                                    let _ = owner
                                        .update(cx, |this, cx| this.request_recording(false, cx));
                                }),
                        )
                    },
                    |v| v.child(mixer.clone()),
                )
                .children(strip)
                .when(height > px(520.), |v| {
                    v.child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(
                                div()
                                    .text_size(px(15.))
                                    .font_weight(MEDIUM)
                                    .text_color(colors.foreground)
                                    .child("最近记录"),
                            )
                            .child(div().flex_1().h(px(1.)).bg(colors.border)),
                    )
                })
        };
        self.library.update(cx, |library, _| {
            library.klein_header = Some(Box::new(banner));
        });
        column
            .child(
                div()
                    .size_full()
                    .max_w(px(HOME_COLUMN_WIDTH))
                    .px_2()
                    .pb_2()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .w_full()
                            .child(self.library.clone()),
                    ),
            )
            .child(LibraryView::marquee_layer(self.library.clone(), cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn klein_home_preserves_list_space_on_short_windows() {
        assert!(compact_layout(px(440.), px(800.), false));
        assert!(compact_layout(px(900.), px(470.), true));
        assert!(!compact_layout(px(900.), px(470.), false));
        assert!(!compact_layout(px(740.), px(600.), true));
    }
}

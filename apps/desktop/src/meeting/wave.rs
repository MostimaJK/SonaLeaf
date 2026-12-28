//! A short, per-capture history of measured levels. No audio samples retained.
use crate::ui::theme::{Theme, radius};
use gpui::{Hsla, canvas, div, point, prelude::*, px, rgb, size};
use std::{
    collections::VecDeque,
    sync::Arc,
    time::{Duration, Instant},
};

const SPAN: Duration = Duration::from_secs(8);

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Trace(Arc<VecDeque<(Instant, [u16; 2])>>);
impl Trace {
    pub(super) fn push(&mut self, now: Instant, mic: u16, computer: u16) {
        let q = Arc::make_mut(&mut self.0);
        while q.len() >= 96
            || q.front()
                .is_some_and(|(at, _)| now.saturating_duration_since(*at) >= SPAN)
        {
            q.pop_front();
        }
        q.push_back((now, [mic.min(1000), computer.min(1000)]));
    }
    fn latest(&self, channel: usize, now: Instant) -> Option<u16> {
        self.0
            .back()
            .filter(|(t, _)| now.saturating_duration_since(*t) < Duration::from_millis(650))
            .map(|(_, v)| v[channel])
    }
}
pub(crate) fn ink(colors: &Theme, channel: usize) -> Hsla {
    let dark = colors.background.l < 0.5;
    rgb(match (channel, dark) {
        (1, false) => 0x0036ba,
        (1, true) => 0x91b5ff,
        (_, false) => 0x07867f,
        (_, true) => 0x57d6cd,
    })
    .into()
}

fn draw(
    trace: Trace,
    channel: usize,
    ink: Hsla,
    base: Hsla,
    mini: bool,
    reduced: bool,
) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let width = f32::from(bounds.size.width);
            let height = f32::from(bounds.size.height);
            if width < 3. || height < 2. {
                return;
            }
            let range = if mini { 1.0 } else { 8.0 };
            let now = Instant::now();
            let w = (width / (range * 10.) * 0.57).clamp(1., 4.);
            let mut bar = |x: f32, h: f32, color: Hsla| {
                window.paint_quad(radius::pill_fill(
                    gpui::Bounds::new(
                        point(bounds.left() + px(x), bounds.center().y - px(h * 0.5)),
                        size(px(w), px(h)),
                    ),
                    color,
                ));
            };
            for j in 0..(width / 5.) as usize {
                bar(j as f32 * 5., 1.5, base);
            }
            for (stamp, levels) in trace.0.iter().rev() {
                let mut age = now.saturating_duration_since(*stamp).as_secs_f32();
                if age >= range {
                    break;
                }
                if reduced {
                    age = (age * 10.).floor() / 10.;
                }
                let x = (1. - age / range) * (width - w);
                let v = levels[channel] as f32 / 1000.;
                let h = (2. + (height - 2.) * v.powf(1.25)).min(height);
                bar(x, h, if v == 0. { base } else { ink });
            }
            if !mini && !reduced && trace.latest(channel, now).is_some() {
                window.request_animation_frame();
            }
        },
    )
    .size_full()
}

pub fn mini(trace: &Trace, colors: Theme) -> gpui::Div {
    div()
        .w(px(26.))
        .h(px(20.))
        .flex()
        .flex_col()
        .gap(px(2.))
        .children([1, 0].map(|i| {
            div().h(px(9.)).w_full().child(draw(
                trace.clone(),
                i,
                ink(&colors, i),
                colors.muted_foreground.opacity(0.5),
                true,
                true,
            ))
        }))
}
pub fn panel(trace: &Trace, colors: Theme, compact: bool, reduced: bool) -> gpui::Div {
    let now = Instant::now();
    div()
        .flex_shrink_0()
        .w_full()
        .px_3()
        .py_1()
        .flex()
        .flex_col()
        .gap_1()
        .border_b_1()
        .border_color(colors.border)
        .children([1, 0].map(|i| {
            let color = ink(&colors, i);
            let (name, icon) = if i == 1 {
                ("电脑声音", "product/VolumeHighIcon.svg")
            } else {
                ("麦克风", "product/Mic01Icon.svg")
            };
            let last = trace.latest(i, now);
            let readout = match last {
                None => "待信号".to_owned(),
                Some(0) => "≤ −60 dBFS".to_owned(),
                Some(v) => format!("{:.0} dBFS", v as f32 * 0.06 - 60.),
            };
            div()
                .w_full()
                .flex()
                .items_center()
                .gap_2()
                .h(px(if compact { 26. } else { 46. }))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .w(px(if compact { 20. } else { 93. }))
                        .flex_shrink_0()
                        .text_sm()
                        .child(gpui::svg().path(icon).size(px(16.)).text_color(color))
                        .when(!compact, |v| v.child(name)),
                )
                .child(div().min_w_0().flex_1().h_full().child(draw(
                    trace.clone(),
                    i,
                    color,
                    colors.border,
                    false,
                    reduced,
                )))
                .child(
                    div()
                        .w(px(77.))
                        .flex_shrink_0()
                        .text_xs()
                        .text_color(if last.unwrap_or(0) > 0 {
                            color
                        } else {
                            colors.muted_foreground
                        })
                        .child(readout),
                )
        }))
        .when(!compact, |v| {
            v.child(
                div()
                    .ml(px(101.))
                    .mr(px(85.))
                    .flex()
                    .justify_between()
                    .text_xs()
                    .text_color(colors.muted_foreground)
                    .children(["−8 秒", "−6", "−4", "−2", "现在"].map(|x| div().child(x))),
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn independent_measured_levels_and_empty_intervals() {
        let mut history = Trace::default();
        let start = Instant::now();
        assert_eq!(history.latest(0, start), None);
        history.push(start, 0, 730);
        assert_eq!(history.latest(0, start), Some(0));
        assert_eq!(history.latest(1, start), Some(730));
        let old = history.clone();
        let t = start + Duration::from_millis(800);
        assert_eq!(history.latest(1, t), None);
        history.push(t, 990, 0);
        assert_eq!(history.latest(0, t), Some(990));
        assert_eq!(old.0.len(), 1);
        history.push(t + SPAN, 0, 0);
        assert_eq!(history.0.len(), 1);
    }
    #[test]
    fn history_cannot_grow_unbounded() {
        let mut history = Trace::default();
        let t = Instant::now();
        for i in 0..300 {
            history.push(t + Duration::from_millis(i), 1200, 15);
        }
        assert_eq!(history.0.len(), 96);
        assert_eq!(history.0.back().unwrap().1, [1000, 15]);
    }
}

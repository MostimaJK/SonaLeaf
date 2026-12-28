use super::*;
use crate::ui::theme::Theme;
use gpui::SharedString;

#[derive(Default)]
pub(in crate::workspace) struct Studio {
    pub(in crate::workspace) pane: usize,
    days: Vec<(String, u64, u64, u64, u64)>,
    task: Option<gpui::Task<()>>,
    failed: bool,
    metric: usize,
    pub(in crate::workspace) dirty: bool,
}

// Only aggregate catalog entries. Never assume that calendar duration equals audio duration.
const WEEK:&str = "
WITH RECURSIVE days(d) AS (
 SELECT date('now','localtime','-6 days')
 UNION ALL SELECT date(d,'+1 day') FROM days WHERE d<date('now','localtime')
), audio AS (
 SELECT date(a.created_at,'localtime') AS recorded,a.session_id,MAX(a.size_bytes,0) AS bytes,
 CASE WHEN json_valid(a.metadata_json) THEN CAST(json_extract(a.metadata_json,'$.klein_duration_ms') AS INTEGER) END AS ms
 FROM session_attachments a JOIN sessions s ON a.session_id=s.id
 WHERE a.deleted_at IS NULL AND s.deleted_at IS NULL AND s.locked=0
 AND (a.content_type LIKE 'audio/%' OR lower(a.filename) GLOB '*.mp3' OR lower(a.filename) GLOB '*.flac' OR lower(a.filename) GLOB '*.wav')
 AND date(a.created_at,'localtime')>=date('now','localtime','-6 days')
)
SELECT substr(d,6) AS stamp, COUNT(DISTINCT session_id) AS records, COALESCE(SUM(bytes),0) AS volume, COALESCE(SUM(ms),0) AS duration, COUNT(session_id)-COUNT(ms) AS missing
FROM days LEFT JOIN audio ON d=recorded GROUP BY d ORDER BY d";
const LABELS: [&str; 3] = ["录音台", "录音库", "录音分析"];

impl Studio {
    pub(super) fn needs_refresh(&self) -> bool {
        self.pane != 1
            && (self.dirty || (self.days.is_empty() && self.task.is_none() && !self.failed))
    }
}

impl WorkspaceView {
    pub(in crate::workspace) fn studio_pane(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.mixer.read(cx).testing() {
            return;
        }
        self.studio.pane = index;
        if self.current_route() != Route::Home {
            self.navigate(Navigate::Open(Route::Home, false), cx);
        }
        if index == 2 || index == 0 {
            self.refresh_week(cx);
        }
        cx.notify();
    }
    pub(super) fn refresh_week(&mut self, cx: &mut Context<Self>) {
        self.studio.dirty = false;
        {
            self.studio.failed = false;
            self.studio.days.clear();
            let runtime = self.runtime.clone();
            self.studio.task = Some(cx.spawn(async move |this, cx| {
                let response =
                    async { runtime.read_rows(WEEK.into(), vec![])?.receive().await }.await;
                let _ = this.update(cx, |this, cx| {
                    this.studio.task = None;
                    match response {
                        Ok(rows) => {
                            this.studio.days = rows
                                .into_iter()
                                .filter_map(|row| {
                                    Some((
                                        row["stamp"].as_str()?.replace('-', "/"),
                                        row["records"].as_u64()?,
                                        row["volume"].as_u64()?,
                                        row["duration"].as_u64()?,
                                        row["missing"].as_u64()?,
                                    ))
                                })
                                .collect();
                            this.studio.failed = this.studio.days.len() != 7;
                        }
                        Err(err) => {
                            tracing::warn!(%err,"klein_week_query");
                            this.studio.failed = true;
                        }
                    }
                    cx.notify();
                });
            }));
        }
    }

    pub(super) fn studio_header(&self, colors: Theme, cx: &mut Context<Self>) -> gpui::Div {
        div()
            .w_full()
            .flex()
            .gap_1()
            .items_center()
            .flex_shrink_0()
            .children(LABELS.into_iter().enumerate().map(|(index, label)| {
                let selected = index == self.studio.pane;
                div()
                    .id(("studio-pane", index))
                    .a11y_button(label)
                    .child(label)
                    .py_1()
                    .px_2()
                    .rounded(px(9.))
                    .text_size(px(14.))
                    .cursor_pointer()
                    .when_else(
                        selected,
                        |v| {
                            v.bg(colors.primary.opacity(0.09))
                                .text_color(colors.primary)
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                        },
                        |v| {
                            v.text_color(colors.muted_foreground)
                                .hover(|s| s.bg(colors.muted))
                        },
                    )
                    .on_click(cx.listener(move |this, _, _, cx| this.studio_pane(index, cx)))
                    .a11y_press(cx, move |this, _, cx| this.studio_pane(index, cx))
            }))
    }

    pub(super) fn week_strip(&self, colors: Theme, cx: &mut Context<Self>) -> gpui::Div {
        let days = &self.studio.days;
        let row = div()
            .w_full()
            .flex_shrink_0()
            .border_t_1()
            .border_color(colors.border)
            .pt_3();
        if self.studio.failed {
            return row.child("暂时无法读取本周统计");
        }
        if days.len() != 7 {
            return row;
        }
        let total = days.iter().map(|d| d.1).sum::<u64>();
        let active = days.iter().filter(|d| d.1 > 0).count();
        let max = days.iter().map(|d| d.1).max().unwrap_or_default().max(1);
        let bars = div()
            .flex()
            .flex_1()
            .gap_2()
            .items_end()
            .children(days.iter().enumerate().map(|(i, (stamp, n, ..))| {
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .items_center()
                    .text_xs()
                    .text_color(colors.muted_foreground)
                    .child(n.to_string())
                    .child(
                        div()
                            .w_full()
                            .max_w(px(46.))
                            .rounded(px(4.))
                            .h(px(if *n == 0 {
                                2.
                            } else {
                                (26. * *n as f32 / max as f32).max(3.)
                            }))
                            .bg(if *n == 0 {
                                colors.border
                            } else if i == 6 {
                                colors.primary
                            } else {
                                colors.primary.opacity(0.45)
                            }),
                    )
                    .child(if i == 6 {
                        "今天".to_string()
                    } else {
                        stamp.clone()
                    })
            }));
        row.child(
            div()
                .id("home-week")
                .a11y_button("查看近七天录音分析")
                .flex()
                .items_center()
                .gap_3()
                .rounded(radius::LG)
                .px_3()
                .py_2()
                .cursor_pointer()
                .hover(|s| s.bg(colors.muted))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .text_sm()
                        .text_color(colors.muted_foreground)
                        .child("近 7 天录音")
                        .child(
                            div()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(colors.foreground)
                                .child(format!("{total} 条  ·  {active} 天")),
                        ),
                )
                .child(bars)
                .on_click(cx.listener(|this, _, _, cx| this.studio_pane(2, cx)))
                .a11y_press(cx, |this, _, cx| this.studio_pane(2, cx)),
        )
    }

    pub(super) fn week_chart(&self, colors: Theme, cx: &mut Context<Self>) -> gpui::Div {
        let metric = self.studio.metric;
        let mut area = div().flex().flex_col().w_full().gap_2().py_2();
        if self.studio.failed {
            return area.child("无法读取统计，请点击录音分析重试");
        }
        if self.studio.task.is_some() {
            return area.child("正在读取录音统计…");
        }
        let metrics = self
            .studio
            .days
            .iter()
            .map(|(_, records, size, duration, _)| [*records, *duration, *size][metric]);
        let max = metrics.clone().max().unwrap_or(0).max(1);
        let total = metrics.clone().sum::<u64>();
        let fmt = |n: u64| {
            if metric == 1 {
                format!("{}:{:02}", n / 60000, (n / 1000) % 60)
            } else if metric == 2 {
                format!("{:.1}", n as f64 / 1048576.)
            } else {
                n.to_string()
            }
        };
        let unit = ["条", "分:秒", "MiB"][metric];
        area = area.child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_sm()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(format!("近 7 天   {} {unit}", fmt(total))),
                )
                .child(
                    div()
                        .id("week-metric")
                        .a11y_button("切换统计指标")
                        .text_xs()
                        .px_2()
                        .py_1()
                        .rounded(px(8.))
                        .bg(colors.muted)
                        .cursor_pointer()
                        .text_color(colors.primary)
                        .child(["查看时长", "查看音频大小", "查看录音记录数"][metric])
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.studio.metric = (this.studio.metric + 1) % 3;
                            cx.notify();
                        })),
                ),
        );
        area.child(
            div()
                .flex()
                .gap_1()
                .w_full()
                .children(
                    self.studio
                        .days
                        .iter()
                        .zip(metrics)
                        .map(|((stamp, ..), n)| {
                            let height = if n == 0 {
                                0.
                            } else {
                                (82. * n as f32 / max as f32).max(3.)
                            };
                            let label: SharedString = fmt(n).into();
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .items_center()
                                .justify_end()
                                .gap_1()
                                .text_xs()
                                .text_color(colors.muted_foreground)
                                .child(div().truncate().child(label))
                                .child(
                                    div()
                                        .h(px(height))
                                        .w_full()
                                        .max_w(px(32.))
                                        .rounded(px(5.))
                                        .bg(colors.primary),
                                )
                                .child(div().h(px(1.)).w_full().bg(colors.border))
                                .child(stamp.clone())
                        }),
                ),
        )
        .child(
            div()
                .text_xs()
                .text_color(colors.muted_foreground)
                .child(if metric == 1 {
                    let missing = self.studio.days.iter().map(|d| d.4).sum::<u64>();
                    format!("仅合计已知时长。缺少时长的音频共 {missing} 个。")
                } else {
                    "按音频入库日期汇总，排除锁定和已删除记录。同日同一笔记计一次。".to_owned()
                }),
        )
    }
}

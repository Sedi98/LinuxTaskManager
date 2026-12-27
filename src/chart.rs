//! A chart whose horizontal axis is real time. The library's charts space points
//! evenly, which would stretch history whenever the update speed changes.

use crate::monitor::HISTORY;
use std::time::Instant;
use gpui_kit::{
    App, Bounds, ElementId, Hsla, IntoElement, PathBuilder, Pixels, RenderOnce, Styled as _, Window, canvas,
    component::ActiveTheme as _, fill, linear_color_stop, linear_gradient, point, px, size,
};

pub struct Series {
    pub points: Vec<(f32, f64)>,
    pub color: Hsla,
}

#[derive(IntoElement)]
pub struct TimeChart {
    series: Vec<Series>,
    max: f64,
    grid: bool,
    ease: Option<ElementId>,
}

/// The scale on screen while it moves to a new maximum.
struct Scale {
    max: f64,
    at: Instant,
}

impl TimeChart {
    pub fn new(series: Vec<Series>, max: f64) -> Self {
        Self { series, max, grid: true, ease: None }
    }

    pub fn grid(mut self, grid: bool) -> Self {
        self.grid = grid;
        self
    }

    /// Moves to a new maximum over a few frames. The caller must keep drawing frames.
    pub fn ease(mut self, id: impl Into<ElementId>) -> Self {
        self.ease = Some(id.into());
        self
    }
}

impl RenderOnce for TimeChart {
    fn render(mut self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        if let Some(id) = self.ease.take() {
            let (now, target) = (Instant::now(), self.max);
            let scale = window.use_keyed_state(id, cx, |_, _| Scale { max: target, at: now });
            self.max = scale.update(cx, |scale, _| {
                let passed = (now - scale.at).as_secs_f64();
                scale.max = target + (scale.max - target) * (-passed / 0.12).exp();
                scale.at = now;
                scale.max
            });
        }
        let line = cx.theme().chart_grid;
        canvas(
            |_, _, _| (),
            move |b: Bounds<Pixels>, _, window, _| {
                let hairline = px(1.); // physical boundary, not scaled with zoom
                if self.grid {
                    for i in 1..5 {
                        let y = b.top() + b.size.height * (i as f32 / 5.);
                        window.paint_quad(fill(
                            Bounds::new(point(b.left(), y), size(b.size.width, hairline)),
                            line,
                        ));
                    }
                    // One line every ten seconds.
                    for i in 1..6 {
                        let x = b.left() + b.size.width * (i as f32 / 6.);
                        window.paint_quad(fill(
                            Bounds::new(point(x, b.top()), size(hairline, b.size.height)),
                            line,
                        ));
                    }
                }
                let at = |(age, v): (f32, f64)| {
                    let x = 1. - age / HISTORY.as_secs_f32();
                    let y = 1. - (v / self.max).clamp(0., 1.) as f32;
                    point(
                        b.left() + b.size.width * x,
                        b.top() + hairline + (b.size.height - hairline * 2.) * y,
                    )
                };
                window.with_content_mask(Some(gpui_kit::ContentMask { bounds: b }), |window| {
                    for s in &self.series {
                        let [first, .., last] = s.points.as_slice() else { continue };
                        let mut area = PathBuilder::fill();
                        let mut stroke = PathBuilder::stroke(px(1.75));
                        area.move_to(point(at(*first).x, b.bottom()));
                        stroke.move_to(at(*first));
                        for p in &s.points {
                            area.line_to(at(*p));
                            stroke.line_to(at(*p));
                        }
                        area.line_to(point(at(*last).x, b.bottom()));
                        area.close();
                        if let Ok(path) = area.build() {
                            let fade = linear_gradient(
                                180.,
                                linear_color_stop(s.color.opacity(0.28), 0.),
                                linear_color_stop(s.color.opacity(0.02), 1.),
                            );
                            window.paint_path(path, fade);
                        }
                        if let Ok(path) = stroke.build() {
                            window.paint_path(path, s.color);
                        }
                    }
                });
            },
        )
        .size_full()
    }
}

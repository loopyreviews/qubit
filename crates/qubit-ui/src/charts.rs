//! Native GPU-accelerated Grafana-style vector charts for GPUI using `canvas` + `PathBuilder`:
//! - Multi-series smooth area/line time-series chart with horizontal gridlines & vertical gradient fills
//! - 240° horseshoe radial arc gauge with color-threshold outer ring
//! - Bottom-anchored translucent sparkline for compact stat cards

use crate::theme::alpha;
use gpui::{
    Bounds, Hsla, IntoElement, PathBuilder, Pixels, Point, canvas, linear_color_stop,
    linear_gradient, prelude::*, px,
};
use std::f32::consts::PI;

/// One plotted series inside a Grafana-style area/line chart.
#[derive(Clone, Debug)]
pub struct ChartSeries {
    pub color: Hsla,
    pub values: Vec<f32>,
    pub fill_alpha: f32,
}

/// GPU-painted multi-series Grafana-style time-series line & gradient area chart.
pub fn grafana_area_chart(
    series: Vec<ChartSeries>,
    grid_color: Hsla,
    max_val: f32,
) -> impl IntoElement {
    let y_max = max_val.max(1.0);
    canvas(
        |_, _, _| (),
        move |bounds: Bounds<Pixels>, _, window, _| {
            let w = f32::from(bounds.size.width);
            let h = f32::from(bounds.size.height);
            if w <= 4.0 || h <= 4.0 {
                return;
            }
            let x0 = f32::from(bounds.origin.x);
            let y0 = f32::from(bounds.origin.y);
            let pad_top = 6.0;
            let pad_bot = 4.0;
            let plot_h = (h - pad_top - pad_bot).max(4.0);

            // 1. Subtle horizontal gridlines (0%, 25%, 50%, 75%, 100%)
            for step in 0..=4 {
                let gy = y0 + pad_top + plot_h * (step as f32 / 4.0);
                let mut b = PathBuilder::stroke(px(1.0));
                b.move_to(Point::new(px(x0), px(gy)));
                b.line_to(Point::new(px(x0 + w), px(gy)));
                if let Ok(path) = b.build() {
                    window.paint_path(path, alpha(grid_color, 0.55));
                }
            }

            // 2. Subtle vertical time gridlines
            for step in 1..5 {
                let gx = x0 + w * (step as f32 / 5.0);
                let mut b = PathBuilder::stroke(px(1.0));
                b.move_to(Point::new(px(gx), px(y0 + pad_top)));
                b.line_to(Point::new(px(gx), px(y0 + pad_top + plot_h)));
                if let Ok(path) = b.build() {
                    window.paint_path(path, alpha(grid_color, 0.30));
                }
            }

            let base_y = y0 + pad_top + plot_h;

            // 3. Area fills + crisp line strokes + live endpoint dots
            for s in &series {
                if s.values.len() < 2 {
                    continue;
                }
                let n = s.values.len();
                let pts: Vec<Point<Pixels>> = s
                    .values
                    .iter()
                    .enumerate()
                    .map(|(i, &v)| {
                        let t = i as f32 / (n - 1) as f32;
                        let frac = (v / y_max).clamp(0.0, 1.0);
                        Point::new(px(x0 + t * w), px(base_y - frac * plot_h))
                    })
                    .collect();

                // Vertical gradient area fill under curve
                if s.fill_alpha > 0.001 {
                    let mut fill = PathBuilder::fill();
                    fill.move_to(Point::new(pts[0].x, px(base_y)));
                    fill.line_to(pts[0]);
                    for p in &pts[1..] {
                        fill.line_to(*p);
                    }
                    fill.line_to(Point::new(pts[n - 1].x, px(base_y)));
                    fill.close();
                    if let Ok(path) = fill.build() {
                        let grad = linear_gradient(
                            180.0,
                            linear_color_stop(alpha(s.color, s.fill_alpha), 0.0),
                            linear_color_stop(alpha(s.color, 0.01), 1.0),
                        );
                        window.paint_path(path, grad);
                    }
                }

                // Crisp stroke line
                let mut line = PathBuilder::stroke(px(1.75));
                line.move_to(pts[0]);
                for p in &pts[1..] {
                    line.line_to(*p);
                }
                if let Ok(path) = line.build() {
                    window.paint_path(path, s.color);
                }

                // Glowing endpoint dot on latest sample
                if let Some(&last) = pts.last() {
                    paint_dot(window, last, 4.5, alpha(s.color, 0.28));
                    paint_dot(window, last, 2.4, s.color);
                }
            }
        },
    )
    .size_full()
}

/// GPU-painted Grafana 240° horseshoe radial arc gauge with thin color-threshold outer ring.
pub fn grafana_radial_gauge(
    ratio: f32,
    active_color: Hsla,
    track_color: Hsla,
    ok_color: Hsla,
    warn_color: Hsla,
    err_color: Hsla,
) -> impl IntoElement {
    let clamped = ratio.clamp(0.0, 1.0);
    canvas(
        |_, _, _| (),
        move |bounds: Bounds<Pixels>, _, window, _| {
            let w = f32::from(bounds.size.width);
            let h = f32::from(bounds.size.height);
            if w <= 16.0 || h <= 16.0 {
                return;
            }
            let cx = f32::from(bounds.origin.x) + w * 0.5;
            let cy = f32::from(bounds.origin.y) + h * 0.57;
            let radius = (w.min(h) * 0.44).max(16.0);
            let stroke_w = (radius * 0.24).clamp(6.0, 12.0);
            let outer_r = radius + stroke_w * 0.5 + 3.5;

            // Sweep 240° clockwise from 150° (bottom-left) to 390° (bottom-right)
            let start_deg = 150.0f32;
            let total_deg = 240.0f32;

            // Background track arc
            paint_arc(
                window,
                cx,
                cy,
                radius,
                start_deg,
                start_deg + total_deg,
                stroke_w,
                track_color,
            );

            // Outer threshold guide segments (0-70% ok, 70-88% warn, 88-100% err)
            paint_arc(
                window,
                cx,
                cy,
                outer_r,
                start_deg,
                start_deg + total_deg * 0.70,
                1.75,
                alpha(ok_color, 0.75),
            );
            paint_arc(
                window,
                cx,
                cy,
                outer_r,
                start_deg + total_deg * 0.70,
                start_deg + total_deg * 0.88,
                1.75,
                alpha(warn_color, 0.85),
            );
            paint_arc(
                window,
                cx,
                cy,
                outer_r,
                start_deg + total_deg * 0.88,
                start_deg + total_deg,
                1.75,
                alpha(err_color, 0.90),
            );

            // Active value arc
            if clamped > 0.004 {
                let sweep = (clamped * total_deg).max(4.0);
                paint_arc(
                    window,
                    cx,
                    cy,
                    radius,
                    start_deg,
                    start_deg + sweep,
                    stroke_w,
                    active_color,
                );
            }
        },
    )
    .size_full()
}

/// GPU-painted Grafana bottom-anchored stat sparkline (soft gradient area + crisp line).
pub fn grafana_sparkline(values: Vec<f32>, color: Hsla) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds: Bounds<Pixels>, _, window, _| {
            let w = f32::from(bounds.size.width);
            let h = f32::from(bounds.size.height);
            if w <= 4.0 || h <= 4.0 || values.len() < 2 {
                return;
            }
            let x0 = f32::from(bounds.origin.x);
            let y0 = f32::from(bounds.origin.y);
            let min_v = values.iter().copied().fold(f32::INFINITY, f32::min);
            let max_v = values.iter().copied().fold(f32::NEG_INFINITY, f32::max);
            let span = (max_v - min_v).max(1.0);
            let pad_top = h * 0.34;
            let plot_h = (h - pad_top - 2.0).max(4.0);
            let base_y = y0 + h;
            let n = values.len();

            let pts: Vec<Point<Pixels>> = values
                .iter()
                .enumerate()
                .map(|(i, &v)| {
                    let t = i as f32 / (n - 1) as f32;
                    let norm = if (max_v - min_v).abs() < 1e-3 {
                        0.45
                    } else {
                        ((v - min_v) / span).clamp(0.08, 1.0)
                    };
                    Point::new(px(x0 + t * w), px(base_y - norm * plot_h))
                })
                .collect();

            let mut fill = PathBuilder::fill();
            fill.move_to(Point::new(pts[0].x, px(base_y)));
            fill.line_to(pts[0]);
            for p in &pts[1..] {
                fill.line_to(*p);
            }
            fill.line_to(Point::new(pts[n - 1].x, px(base_y)));
            fill.close();
            if let Ok(path) = fill.build() {
                let grad = linear_gradient(
                    180.0,
                    linear_color_stop(alpha(color, 0.28), 0.0),
                    linear_color_stop(alpha(color, 0.02), 1.0),
                );
                window.paint_path(path, grad);
            }

            let mut line = PathBuilder::stroke(px(1.5));
            line.move_to(pts[0]);
            for p in &pts[1..] {
                line.line_to(*p);
            }
            if let Ok(path) = line.build() {
                window.paint_path(path, color);
            }
        },
    )
    .size_full()
}

fn paint_arc(
    window: &mut gpui::Window,
    cx: f32,
    cy: f32,
    radius: f32,
    start_deg: f32,
    end_deg: f32,
    stroke_w: f32,
    color: Hsla,
) {
    let steps = (((end_deg - start_deg).abs() / 5.0).ceil() as usize).max(4);
    let mut b = PathBuilder::stroke(px(stroke_w));
    for i in 0..=steps {
        let deg = start_deg + (end_deg - start_deg) * (i as f32 / steps as f32);
        let rad = deg * (PI / 180.0);
        let pt = Point::new(px(cx + radius * rad.cos()), px(cy + radius * rad.sin()));
        if i == 0 {
            b.move_to(pt);
        } else {
            b.line_to(pt);
        }
    }
    if let Ok(path) = b.build() {
        window.paint_path(path, color);
    }
}

fn paint_dot(window: &mut gpui::Window, center: Point<Pixels>, r: f32, color: Hsla) {
    let cx = f32::from(center.x);
    let cy = f32::from(center.y);
    let steps = 12usize;
    let mut b = PathBuilder::fill();
    for i in 0..steps {
        let rad = (i as f32 / steps as f32) * 2.0 * PI;
        let pt = Point::new(px(cx + r * rad.cos()), px(cy + r * rad.sin()));
        if i == 0 {
            b.move_to(pt);
        } else {
            b.line_to(pt);
        }
    }
    b.close();
    if let Ok(path) = b.build() {
        window.paint_path(path, color);
    }
}

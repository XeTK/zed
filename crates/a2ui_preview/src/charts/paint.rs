//! Draws chart marks as GPUI paths. Paths are in window coordinates, so they must be built from
//! the bounds the chart paints into. Building a path tessellates it, which costs far more than
//! painting one. Charts that draw the same geometry frame after frame should build the paths
//! once and paint clones of them.

use std::f32::consts::{PI, TAU};

use gpui::{Bounds, Hsla, Path, PathBuilder, Pixels, Point, Window, fill, point, px};

/// Control points of a monotone cubic through `points`, one `[first, second]` pair per
/// segment. Tangents follow Fritsch and Carlson (1980), so between two points the curve stays
/// within their range: a local peak or valley is flat. Points must be sorted by `x`.
pub fn monotone_control_points(points: &[(f32, f32)]) -> Vec<[(f32, f32); 2]> {
    if points.len() < 2 {
        return Vec::new();
    }
    let slopes: Vec<f32> = points
        .iter()
        .zip(points.iter().skip(1))
        .map(|(start, end)| segment_slope(*start, *end))
        .collect();
    let mut tangents = Vec::with_capacity(points.len());
    tangents.push(slopes.first().copied().unwrap_or(0.0));
    for pair in slopes.windows(2) {
        let (before, after) = match pair {
            [before, after] => (*before, *after),
            _ => (0.0, 0.0),
        };
        tangents.push(if before * after > 0.0 {
            (before + after) / 2.0
        } else {
            0.0
        });
    }
    tangents.push(slopes.last().copied().unwrap_or(0.0));

    for (segment, &slope) in slopes.iter().enumerate() {
        let (Some(&start_tangent), Some(&end_tangent)) =
            (tangents.get(segment), tangents.get(segment + 1))
        else {
            continue;
        };
        if slope == 0.0 {
            set_tangent(&mut tangents, segment, 0.0);
            set_tangent(&mut tangents, segment + 1, 0.0);
            continue;
        }
        let alpha = start_tangent / slope;
        let beta = end_tangent / slope;
        let length_squared = alpha * alpha + beta * beta;
        if length_squared > 9.0 {
            let tau = 3.0 / length_squared.sqrt();
            set_tangent(&mut tangents, segment, tau * alpha * slope);
            set_tangent(&mut tangents, segment + 1, tau * beta * slope);
        }
    }

    points
        .iter()
        .zip(points.iter().skip(1))
        .enumerate()
        .map(|(segment, (start, end))| {
            let third = (end.0 - start.0) / 3.0;
            let start_tangent = tangents.get(segment).copied().unwrap_or(0.0);
            let end_tangent = tangents.get(segment + 1).copied().unwrap_or(0.0);
            [
                (start.0 + third, start.1 + start_tangent * third),
                (end.0 - third, end.1 - end_tangent * third),
            ]
        })
        .collect()
}

fn segment_slope(start: (f32, f32), end: (f32, f32)) -> f32 {
    let width = end.0 - start.0;
    if width == 0.0 {
        0.0
    } else {
        (end.1 - start.1) / width
    }
}

fn set_tangent(tangents: &mut [f32], index: usize, value: f32) {
    if let Some(tangent) = tangents.get_mut(index) {
        *tangent = value;
    }
}

/// A stroked line through `points`. Fewer than two points have no line.
pub fn polyline_path(points: &[Point<Pixels>], width: Pixels) -> Option<Path<Pixels>> {
    let (first, rest) = points.split_first()?;
    if rest.is_empty() {
        return None;
    }
    let mut builder = PathBuilder::stroke(width);
    builder.move_to(*first);
    for vertex in rest {
        builder.line_to(*vertex);
    }
    finish(builder)
}

/// A stroked monotone cubic through `points`. Fewer than two points have no line.
pub fn smooth_line_path(points: &[Point<Pixels>], width: Pixels) -> Option<Path<Pixels>> {
    let (first, rest) = points.split_first()?;
    if rest.is_empty() {
        return None;
    }
    let coordinates: Vec<(f32, f32)> = points
        .iter()
        .map(|point| (f32::from(point.x), f32::from(point.y)))
        .collect();
    let controls = monotone_control_points(&coordinates);
    let mut builder = PathBuilder::stroke(width);
    builder.move_to(*first);
    for (end, [control_a, control_b]) in rest.iter().zip(controls) {
        builder.cubic_bezier_to(
            *end,
            point(px(control_a.0), px(control_a.1)),
            point(px(control_b.0), px(control_b.1)),
        );
    }
    finish(builder)
}

/// The filled region between `points` and `baseline`. Fewer than two points have no area.
pub fn area_path(points: &[Point<Pixels>], baseline: Pixels) -> Option<Path<Pixels>> {
    let (first, rest) = points.split_first()?;
    let last = rest.last()?;
    let mut builder = PathBuilder::fill();
    builder.move_to(*first);
    for vertex in rest {
        builder.line_to(*vertex);
    }
    builder.line_to(point(last.x, baseline));
    builder.line_to(point(first.x, baseline));
    builder.close();
    finish(builder)
}

/// A stroked arc around `center`, from `start_radians` through `sweep_radians`. Angles run
/// clockwise on screen, from the positive x axis. The sweep is limited to a full turn, and each
/// piece of the arc is at most a half turn, which the path builder requires.
pub fn arc_path(
    center: Point<Pixels>,
    radius: Pixels,
    start_radians: f32,
    sweep_radians: f32,
    width: Pixels,
) -> Option<Path<Pixels>> {
    if radius <= px(0.) || !start_radians.is_finite() || !sweep_radians.is_finite() {
        return None;
    }
    let sweep = sweep_radians.clamp(-TAU, TAU);
    if sweep == 0.0 {
        return None;
    }
    let pieces = (sweep.abs() / PI).ceil().max(1.0);
    let piece_sweep = sweep / pieces;
    let mut builder = PathBuilder::stroke(width);
    builder.move_to(point_on_circle(center, radius, start_radians));
    let mut angle = start_radians;
    for _ in 0..pieces as usize {
        angle += piece_sweep;
        builder.arc_to(
            point(radius, radius),
            px(0.),
            piece_sweep.abs() > PI,
            piece_sweep > 0.0,
            point_on_circle(center, radius, angle),
        );
    }
    finish(builder)
}

fn point_on_circle(center: Point<Pixels>, radius: Pixels, angle: f32) -> Point<Pixels> {
    point(
        center.x + radius * angle.cos(),
        center.y + radius * angle.sin(),
    )
}

fn finish(builder: PathBuilder) -> Option<Path<Pixels>> {
    match builder.build() {
        Ok(path) => Some(path),
        Err(error) => {
            log::warn!("could not build a chart path: {error}");
            None
        }
    }
}

pub fn paint_polyline(window: &mut Window, points: &[Point<Pixels>], width: Pixels, color: Hsla) {
    if let Some(path) = polyline_path(points, width) {
        window.paint_path(path, color);
    }
}

pub fn paint_smooth_line(
    window: &mut Window,
    points: &[Point<Pixels>],
    width: Pixels,
    color: Hsla,
) {
    if let Some(path) = smooth_line_path(points, width) {
        window.paint_path(path, color);
    }
}

pub fn paint_area(window: &mut Window, points: &[Point<Pixels>], baseline: Pixels, color: Hsla) {
    if let Some(path) = area_path(points, baseline) {
        window.paint_path(path, color);
    }
}

pub fn paint_rect(window: &mut Window, bounds: Bounds<Pixels>, color: Hsla) {
    window.paint_quad(fill(bounds, color));
}

pub fn paint_arc(
    window: &mut Window,
    center: Point<Pixels>,
    radius: Pixels,
    start_radians: f32,
    sweep_radians: f32,
    width: Pixels,
    color: Hsla,
) {
    if let Some(path) = arc_path(center, radius, start_radians, sweep_radians, width) {
        window.paint_path(path, color);
    }
}

#[cfg(test)]
mod tests {
    use std::f32::consts::FRAC_PI_2;

    use gpui::{TestAppContext, canvas, size};
    use theme::ActiveTheme;

    use super::*;

    const TOLERANCE: f32 = 1e-5;

    fn at(x: f32, y: f32) -> Point<Pixels> {
        point(px(x), px(y))
    }

    fn assert_close(actual: f32, expected: f32) {
        assert!(
            (actual - expected).abs() < TOLERANCE,
            "{actual} is not close to {expected}"
        );
    }

    fn assert_within(value: f32, low: f32, high: f32) {
        assert!(
            value >= low - TOLERANCE && value <= high + TOLERANCE,
            "{value} is outside {low}..={high}"
        );
    }

    fn segment_ends(points: &[(f32, f32)]) -> Vec<((f32, f32), (f32, f32))> {
        points
            .windows(2)
            .filter_map(|pair| match pair {
                [start, end] => Some((*start, *end)),
                _ => None,
            })
            .collect()
    }

    fn assert_no_overshoot(points: &[(f32, f32)]) {
        let controls = monotone_control_points(points);
        assert_eq!(controls.len(), points.len() - 1);
        for ((start, end), [first, second]) in segment_ends(points).into_iter().zip(controls) {
            let low = start.1.min(end.1);
            let high = start.1.max(end.1);
            assert_within(first.1, low, high);
            assert_within(second.1, low, high);
        }
    }

    #[test]
    fn two_points_give_a_straight_segment_with_thirds_as_controls() {
        let controls = monotone_control_points(&[(0.0, 0.0), (3.0, 3.0)]);
        assert_eq!(controls.len(), 1);
        let [first, second] = controls[0];
        assert_close(first.0, 1.0);
        assert_close(first.1, 1.0);
        assert_close(second.0, 2.0);
        assert_close(second.1, 2.0);
    }

    #[test]
    fn control_points_stay_within_each_segment_for_monotone_data() {
        assert_no_overshoot(&[(0.0, 0.0), (1.0, 1.0), (2.0, 4.0), (3.0, 9.0), (4.0, 10.0)]);
        assert_no_overshoot(&[(0.0, 5.0), (1.0, 5.0), (2.0, 5.0)]);
    }

    #[test]
    fn a_peak_is_flat_so_the_line_does_not_overshoot_it() {
        let controls = monotone_control_points(&[(0.0, 0.0), (1.0, 2.0), (2.0, 0.0)]);
        assert_eq!(controls.len(), 2);
        assert_close(controls[0][1].1, 2.0);
        assert_close(controls[1][0].1, 2.0);
        assert_no_overshoot(&[(0.0, 0.0), (1.0, 2.0), (2.0, 0.0)]);
    }

    #[test]
    fn steep_tangents_are_clamped_to_avoid_overshoot() {
        let controls = monotone_control_points(&[(0.0, 0.0), (1.0, 1.0), (2.0, 1.01)]);
        assert_within(controls[1][0].1, 1.0, 1.01);
    }

    #[test]
    fn zero_width_and_flat_segments_are_finite() {
        let vertical = monotone_control_points(&[(1.0, 0.0), (1.0, 5.0)]);
        assert_eq!(vertical.len(), 1);
        for (x, y) in vertical[0] {
            assert!(x.is_finite() && y.is_finite(), "({x}, {y})");
        }
        let flat = monotone_control_points(&[(0.0, 3.0), (1.0, 3.0)]);
        assert_close(flat[0][0].1, 3.0);
        assert_close(flat[0][1].1, 3.0);
    }

    #[test]
    fn too_few_points_have_no_control_points() {
        assert!(monotone_control_points(&[]).is_empty());
        assert!(monotone_control_points(&[(1.0, 1.0)]).is_empty());
    }

    #[test]
    fn paths_need_two_points() {
        let one = [at(0.0, 0.0)];
        let two = [at(0.0, 0.0), at(10.0, 5.0)];
        assert!(polyline_path(&[], px(2.0)).is_none());
        assert!(polyline_path(&one, px(2.0)).is_none());
        assert!(polyline_path(&two, px(2.0)).is_some());
        assert!(smooth_line_path(&one, px(2.0)).is_none());
        assert!(smooth_line_path(&two, px(2.0)).is_some());
        assert!(area_path(&one, px(20.0)).is_none());
        assert!(area_path(&two, px(20.0)).is_some());
    }

    #[test]
    fn arcs_need_a_radius_and_a_sweep() {
        let center = at(50.0, 50.0);
        assert!(arc_path(center, px(0.0), 0.0, TAU, px(2.0)).is_none());
        assert!(arc_path(center, px(10.0), 0.0, 0.0, px(2.0)).is_none());
        assert!(arc_path(center, px(10.0), f32::NAN, FRAC_PI_2, px(2.0)).is_none());
        assert!(arc_path(center, px(10.0), 0.0, f32::INFINITY, px(2.0)).is_none());
        assert!(arc_path(center, px(10.0), 0.0, FRAC_PI_2, px(2.0)).is_some());
        assert!(arc_path(center, px(10.0), 0.0, TAU, px(2.0)).is_some());
        assert!(arc_path(center, px(10.0), 0.0, -100.0, px(2.0)).is_some());
    }

    #[test]
    fn scenario_a_smooth_line_does_not_overshoot_between_its_points() {
        assert_no_overshoot(&[(0.0, 0.0), (1.0, 3.0), (2.0, 3.5), (3.0, 3.6), (4.0, 0.0)]);
    }

    #[test]
    fn scenario_a_series_with_fewer_than_two_points_draws_no_line() {
        let one = [at(5.0, 5.0)];
        assert!(polyline_path(&one, px(2.0)).is_none());
        assert!(smooth_line_path(&one, px(2.0)).is_none());
        assert!(area_path(&one, px(20.0)).is_none());
    }

    #[gpui::test]
    fn scenario_chart_marks_paint_into_a_canvas(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let settings_store = settings::SettingsStore::test(cx);
            cx.set_global(settings_store);
            theme_settings::init(theme::LoadThemes::JustBase, cx);
        });
        let points = vec![at(0.0, 0.0), at(10.0, 20.0), at(30.0, 10.0), at(40.0, 25.0)];
        let window = cx.add_empty_window();
        window.draw(
            point(px(0.0), px(0.0)),
            size(px(200.0), px(100.0)),
            |_window, _cx| {
                let points = points.clone();
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, cx| {
                        let color = cx.theme().colors().text;
                        let baseline = bounds.origin.y + bounds.size.height;
                        paint_rect(window, bounds, cx.theme().colors().background);
                        paint_polyline(window, &points, px(2.0), color);
                        paint_smooth_line(window, &points, px(2.0), color);
                        paint_area(window, &points, baseline, color);
                        paint_arc(window, bounds.center(), px(20.0), 0.0, TAU, px(3.0), color);
                    },
                )
            },
        );
    }
}

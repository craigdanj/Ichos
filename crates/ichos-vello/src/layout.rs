//! Rectangle arithmetic for laying out an editor without hand-placed
//! coordinates. egui's [`Rect`] has more: `shrink`, `split_left_right_at_x`,
//! `from_center_size` and so on.
//!
//! ```no_run
//! # fn draw(ui: &mut ichos_vello::Ui, a: &ichos_params::FloatParam, b: &ichos_params::FloatParam) {
//! use ichos_vello::{Knob, layout};
//! // A row of labelled knobs, evenly spaced, inside a 16 px margin.
//! let area = layout::inset(ui.rect(), 16.0);
//! let cells = layout::columns(area, 2, 12.0);
//! Knob::new(a).show_labelled(ui, cells[0]);
//! Knob::new(b).show_labelled(ui, cells[1]);
//! # }
//! ```

use emath::{Pos2, Rect};

/// `rect` shrunk by `margin` on every side.
pub fn inset(rect: Rect, margin: f32) -> Rect {
    let r = rect.shrink(margin);
    if r.is_negative() {
        Rect::from_center_size(rect.center(), emath::Vec2::ZERO)
    } else {
        r
    }
}

/// `rect` split into `n` columns of equal width with `gap` between them.
pub fn columns(rect: Rect, n: usize, gap: f32) -> Vec<Rect> {
    let n = n.max(1);
    let width = ((rect.width() - gap * (n - 1) as f32) / n as f32).max(0.0);
    (0..n)
        .map(|i| {
            let x = rect.min.x + i as f32 * (width + gap);
            Rect::from_min_max(Pos2::new(x, rect.min.y), Pos2::new(x + width, rect.max.y))
        })
        .collect()
}

/// `rect` split into `n` rows of equal height with `gap` between them.
pub fn rows(rect: Rect, n: usize, gap: f32) -> Vec<Rect> {
    let n = n.max(1);
    let height = ((rect.height() - gap * (n - 1) as f32) / n as f32).max(0.0);
    (0..n)
        .map(|i| {
            let y = rect.min.y + i as f32 * (height + gap);
            Rect::from_min_max(Pos2::new(rect.min.x, y), Pos2::new(rect.max.x, y + height))
        })
        .collect()
}

/// `rect` split into a strip `height` tall at the top and the rest, `gap`
/// below it.
pub fn split_top(rect: Rect, height: f32, gap: f32) -> (Rect, Rect) {
    let y = (rect.min.y + height).min(rect.max.y);
    (
        Rect::from_min_max(rect.min, Pos2::new(rect.max.x, y)),
        Rect::from_min_max(Pos2::new(rect.min.x, (y + gap).min(rect.max.y)), rect.max),
    )
}

/// `rect` split into the rest and a strip `width` wide on the right, `gap`
/// apart.
pub fn split_right(rect: Rect, width: f32, gap: f32) -> (Rect, Rect) {
    let x = (rect.max.x - width).max(rect.min.x);
    (
        Rect::from_min_max(rect.min, Pos2::new((x - gap).max(rect.min.x), rect.max.y)),
        Rect::from_min_max(Pos2::new(x, rect.min.y), rect.max),
    )
}

/// `rect` split into a strip `width` wide on the left and the rest, `gap`
/// apart.
pub fn split_left(rect: Rect, width: f32, gap: f32) -> (Rect, Rect) {
    let x = (rect.min.x + width).min(rect.max.x);
    (
        Rect::from_min_max(rect.min, Pos2::new(x, rect.max.y)),
        Rect::from_min_max(Pos2::new((x + gap).min(rect.max.x), rect.min.y), rect.max),
    )
}

/// `rect` split into the rest and a strip `height` tall at the bottom,
/// `gap` apart.
pub fn split_bottom(rect: Rect, height: f32, gap: f32) -> (Rect, Rect) {
    let y = (rect.max.y - height).max(rect.min.y);
    (
        Rect::from_min_max(rect.min, Pos2::new(rect.max.x, (y - gap).max(rect.min.y))),
        Rect::from_min_max(Pos2::new(rect.min.x, y), rect.max),
    )
}

/// `rect` split into columns of the given widths (as fractions of what's
/// left after the gaps).
pub fn columns_weighted(rect: Rect, weights: &[f32], gap: f32) -> Vec<Rect> {
    let total: f32 = weights.iter().sum::<f32>().max(1e-6);
    let free = (rect.width() - gap * weights.len().saturating_sub(1) as f32).max(0.0);
    let mut x = rect.min.x;
    weights
        .iter()
        .map(|w| {
            let width = free * w / total;
            let r = Rect::from_min_max(Pos2::new(x, rect.min.y), Pos2::new(x + width, rect.max.y));
            x += width + gap;
            r
        })
        .collect()
}

/// Splits `rect` into rows whose heights are in proportion to `weights`,
/// `gap` apart.
pub fn rows_weighted(rect: Rect, weights: &[f32], gap: f32) -> Vec<Rect> {
    let total: f32 = weights.iter().sum::<f32>().max(1e-6);
    let free = (rect.height() - gap * weights.len().saturating_sub(1) as f32).max(0.0);
    let mut y = rect.min.y;
    weights
        .iter()
        .map(|w| {
            let height = free * w / total;
            let r = Rect::from_min_max(Pos2::new(rect.min.x, y), Pos2::new(rect.max.x, y + height));
            y += height + gap;
            r
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(x0: f32, y0: f32, x1: f32, y1: f32) -> Rect {
        Rect::from_min_max(Pos2::new(x0, y0), Pos2::new(x1, y1))
    }

    #[test]
    fn columns_share_the_width_between_gaps() {
        let cells = columns(r(0.0, 0.0, 320.0, 50.0), 3, 10.0);
        assert_eq!(cells.len(), 3);
        assert_eq!(cells[0], r(0.0, 0.0, 100.0, 50.0));
        assert_eq!(cells[2], r(220.0, 0.0, 320.0, 50.0));
        let cells = rows(r(0.0, 0.0, 50.0, 210.0), 2, 10.0);
        assert_eq!(cells[1], r(0.0, 110.0, 50.0, 210.0));
        let cells = columns_weighted(r(0.0, 0.0, 310.0, 10.0), &[1.0, 2.0], 10.0);
        assert_eq!(cells[1], r(110.0, 0.0, 310.0, 10.0));
    }

    #[test]
    fn insets_and_splits() {
        let rect = inset(r(0.0, 0.0, 100.0, 80.0), 10.0);
        assert_eq!(rect, r(10.0, 10.0, 90.0, 70.0));
        let (top, rest) = split_top(rect, 20.0, 5.0);
        assert_eq!(top, r(10.0, 10.0, 90.0, 30.0));
        assert_eq!(rest, r(10.0, 35.0, 90.0, 70.0));
        let (rest, right) = split_right(rect, 20.0, 4.0);
        assert_eq!(right, r(70.0, 10.0, 90.0, 70.0));
        assert_eq!(rest, r(10.0, 10.0, 66.0, 70.0));
        let (left, rest) = split_left(rect, 20.0, 4.0);
        assert_eq!(left, r(10.0, 10.0, 30.0, 70.0));
        assert_eq!(rest, r(34.0, 10.0, 90.0, 70.0));
    }
}

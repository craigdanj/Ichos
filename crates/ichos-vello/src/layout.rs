//! Rectangle arithmetic for laying out an editor without hand-placed
//! coordinates.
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

use vello::kurbo::Rect;

/// `rect` shrunk by `margin` on every side.
pub fn inset(rect: Rect, margin: f64) -> Rect {
    rect.inset(-margin).abs()
}

/// `rect` cut into `n` equal columns, left to right, with `gap` between them.
pub fn columns(rect: Rect, n: usize, gap: f64) -> Vec<Rect> {
    let n = n.max(1);
    let width = ((rect.width() - gap * (n - 1) as f64) / n as f64).max(0.0);
    (0..n)
        .map(|i| {
            let x = rect.x0 + i as f64 * (width + gap);
            Rect::new(x, rect.y0, x + width, rect.y1)
        })
        .collect()
}

/// `rect` cut into `n` equal rows, top to bottom, with `gap` between them.
pub fn rows(rect: Rect, n: usize, gap: f64) -> Vec<Rect> {
    let n = n.max(1);
    let height = ((rect.height() - gap * (n - 1) as f64) / n as f64).max(0.0);
    (0..n)
        .map(|i| {
            let y = rect.y0 + i as f64 * (height + gap);
            Rect::new(rect.x0, y, rect.x1, y + height)
        })
        .collect()
}

/// Cuts `height` off the top of `rect`: returns the top part, and the rest
/// below it, `gap` lower.
pub fn split_top(rect: Rect, height: f64, gap: f64) -> (Rect, Rect) {
    let y = (rect.y0 + height).min(rect.y1);
    (
        Rect::new(rect.x0, rect.y0, rect.x1, y),
        Rect::new(rect.x0, (y + gap).min(rect.y1), rect.x1, rect.y1),
    )
}

/// Cuts `width` off the right of `rect`: returns the rest, and the right
/// part, `gap` further right.
pub fn split_right(rect: Rect, width: f64, gap: f64) -> (Rect, Rect) {
    let x = (rect.x1 - width).max(rect.x0);
    (
        Rect::new(rect.x0, rect.y0, (x - gap).max(rect.x0), rect.y1),
        Rect::new(x, rect.y0, rect.x1, rect.y1),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columns_share_the_width_between_gaps() {
        let cells = columns(Rect::new(0.0, 0.0, 320.0, 50.0), 3, 10.0);
        assert_eq!(cells.len(), 3);
        assert_eq!(cells[0], Rect::new(0.0, 0.0, 100.0, 50.0));
        assert_eq!(cells[2], Rect::new(220.0, 0.0, 320.0, 50.0));
        let cells = rows(Rect::new(0.0, 0.0, 50.0, 210.0), 2, 10.0);
        assert_eq!(cells[1], Rect::new(0.0, 110.0, 50.0, 210.0));
    }

    #[test]
    fn insets_and_splits() {
        let r = inset(Rect::new(0.0, 0.0, 100.0, 80.0), 10.0);
        assert_eq!(r, Rect::new(10.0, 10.0, 90.0, 70.0));
        let (top, rest) = split_top(r, 20.0, 5.0);
        assert_eq!(top, Rect::new(10.0, 10.0, 90.0, 30.0));
        assert_eq!(rest, Rect::new(10.0, 35.0, 90.0, 70.0));
        let (rest, right) = split_right(r, 20.0, 4.0);
        assert_eq!(right, Rect::new(70.0, 10.0, 90.0, 70.0));
        assert_eq!(rest, Rect::new(10.0, 10.0, 66.0, 70.0));
    }
}

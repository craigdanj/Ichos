//! A mixer channel strip.

use crate::button::ToggleChip;
use crate::container::Module;
use crate::knob::Knob;
use crate::metering::LevelFader;
use crate::paint::alpha;
use crate::theme::Accent;
use crate::ui::{Response, Ui};
use crate::value::Binding;
use ecolor::Color32;
use emath::{Align2, Pos2, Rect, Vec2};

/// One mixer channel's state.
#[derive(Clone, Debug, PartialEq)]
pub struct Channel {
    pub name: String,
    pub color: Color32,
    pub gain_db: f32,
    /// -1 (left) to 1 (right).
    pub pan: f32,
    pub mute: bool,
    pub solo: bool,
    pub arm: bool,
    /// The left and right levels, in dB.
    pub levels_db: [f32; 2],
    /// Send amounts, 0..=1.
    pub sends: Vec<f32>,
}

impl Channel {
    pub fn new(name: impl Into<String>, color: Color32) -> Self {
        Self {
            name: name.into(),
            color,
            gain_db: 0.0,
            pan: 0.0,
            mute: false,
            solo: false,
            arm: false,
            levels_db: [-60.0, -60.0],
            sends: vec![0.0, 0.0],
        }
    }
}

/// A whole channel strip: sends, pan, mute / solo / arm, a meter-fader and
/// the channel's name.
///
/// ```no_run
/// # fn draw(ui: &mut ichos_vello::Ui, ch: &mut ichos_vello::Channel) {
/// use ichos_vello::{ChannelStrip, Pos2, Rect, Vec2};
/// let rect = Rect::from_min_size(Pos2::new(20.0, 20.0), Vec2::new(ChannelStrip::WIDTH, 560.0));
/// ChannelStrip::new(ch).show(ui, rect);
/// # }
/// ```
#[derive(Debug)]
pub struct ChannelStrip<'a> {
    ch: &'a mut Channel,
    inline_sends: bool,
}

impl<'a> ChannelStrip<'a> {
    /// The width a strip is drawn at best.
    pub const WIDTH: f32 = LevelFader::WIDTH + 24.0;

    pub fn new(ch: &'a mut Channel) -> Self {
        Self {
            ch,
            inline_sends: false,
        }
    }

    /// Puts the send knobs side by side, to save height.
    pub fn inline_sends(mut self, on: bool) -> Self {
        self.inline_sends = on;
        self
    }

    /// Draws it in `rect`; the fader takes what height is left. Returns a
    /// response whose `changed` says whether anything on it changed.
    pub fn show(self, ui: &mut Ui<'_>, rect: Rect) -> Response {
        let ch = self.ch;
        let theme = ui.theme().clone();
        let m = Module::new("").radius(16.0).margin(10.0).show(ui, rect);
        let body = m.body;
        let mut y = body.top();
        let mut take = |h: f32| {
            let r = Rect::from_min_size(Pos2::new(body.left(), y), Vec2::new(body.width(), h));
            y += h + 8.0;
            r
        };
        let mut changed = false;
        let send_name = |i: usize| ((b'A' + i as u8) as char).to_string();
        if self.inline_sends && !ch.sends.is_empty() {
            let row = take(50.0);
            let cells = crate::layout::columns(row, ch.sends.len(), 4.0);
            for (i, (s, cell)) in ch.sends.iter_mut().zip(cells).enumerate() {
                changed |= Knob::value(s, 0.0..=1.0)
                    .diameter(24.0)
                    .ticks(0)
                    .label(send_name(i))
                    .accent(Accent::VIOLET)
                    .show_labelled(ui, cell)
                    .changed;
            }
        } else {
            for (i, s) in ch.sends.iter_mut().enumerate() {
                changed |= Knob::value(s, 0.0..=1.0)
                    .diameter(26.0)
                    .ticks(0)
                    .label(format!("SEND {}", send_name(i)))
                    .accent(Accent::VIOLET)
                    .show_labelled(ui, take(52.0))
                    .changed;
            }
        }
        changed |= Knob::new(Binding::value(&mut ch.pan, -1.0..=1.0))
            .diameter(34.0)
            .bipolar()
            .arc(true)
            .label("PAN")
            .default_value(0.0)
            .accent(ch.color)
            .formatter(|t| {
                let v = t * 2.0 - 1.0;
                if v.abs() < 0.01 {
                    "C".into()
                } else if v < 0.0 {
                    format!("L{:.0}", -v * 100.0)
                } else {
                    format!("R{:.0}", v * 100.0)
                }
            })
            .show_labelled(ui, take(62.0))
            .changed;
        let chips = take(22.0);
        let chip = Vec2::new(26.0, 22.0);
        let x0 = chips.center().x - (3.0 * chip.x + 8.0) * 0.5;
        for (i, (flag, text, accent)) in [
            (&mut ch.mute, "M", Accent::ORANGE),
            (&mut ch.solo, "S", Color32::from_rgb(240, 210, 80)),
            (&mut ch.arm, "R", Accent::RED),
        ]
        .into_iter()
        .enumerate()
        {
            changed |= ToggleChip::new(flag, text)
                .accent(accent)
                .size(chip)
                .show(ui, Pos2::new(x0 + i as f32 * (chip.x + 4.0), chips.top()))
                .changed;
        }
        let name_h = 26.0;
        let fader = Rect::from_min_max(
            Pos2::new(body.left(), y),
            Pos2::new(body.right(), body.bottom() - name_h - 8.0),
        );
        let (l, r) = if ch.mute {
            (-120.0, -120.0)
        } else {
            (ch.levels_db[0], ch.levels_db[1])
        };
        changed |= LevelFader::new(Binding::value(&mut ch.gain_db, -60.0..=6.0), -60.0..=6.0)
            .levels(l, r)
            .marks(&[6.0, 0.0, -6.0, -12.0, -24.0, -36.0, -60.0])
            .colors([
                (0.0, Accent::GREEN),
                (0.85, Color32::from_rgb(240, 210, 80)),
                (1.0, Accent::RED),
            ])
            .show(ui, fader)
            .changed;
        let plate = Rect::from_center_size(
            Pos2::new(body.center().x, body.bottom() - name_h * 0.5),
            Vec2::new(body.width().min(96.0), name_h),
        );
        let mut p = ui.painter();
        p.rect_filled(plate, 5.0, alpha(ch.color, 0.25));
        p.rect_filled(
            Rect::from_min_size(plate.min, Vec2::new(plate.width(), 3.0)),
            1.5,
            ch.color,
        );
        let ty = &theme.typography;
        p.engraved_text(
            plate.center() + Vec2::new(0.0, 1.0),
            Align2::CENTER_CENTER,
            &ch.name,
            &ty.label()
                .size(ty.label_size * 1.1)
                .color(theme.palette.text),
        );
        Response {
            changed,
            ..Response::new(rect)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{Bench, press};

    #[test]
    fn the_mute_chip_mutes() {
        let mut b = Bench::new();
        let mut ch = Channel::new("BASS", Accent::BLUE);
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(ChannelStrip::WIDTH, 190.0));
        let body = b.frame(Default::default(), |ui| {
            Module::new("")
                .radius(16.0)
                .margin(10.0)
                .show(ui, rect)
                .body
        });
        // Two sends (52 + 8 each) and the pan (62 + 8) come first.
        let chips_y = body.top() + 2.0 * 60.0 + 70.0 + 11.0;
        let mute_x = body.center().x - (3.0 * 26.0 + 8.0) * 0.5 + 13.0;
        let r = b.frame(press(mute_x, chips_y), |ui| {
            ChannelStrip::new(&mut ch).show(ui, rect)
        });
        assert!(ch.mute && r.changed);
    }
}

use egui::{Color32, Key, Rect, Response, Sense, Stroke, StrokeKind, Ui, pos2, vec2};
use ichos_core::{EventKind, EventSender};

/// Computer keys for one octave and a bit, laid out like a piano:
/// `A S D F G H J K L ;` are white keys and `W E T Y U O P` black ones.
const KEY_MAP: [(Key, u8); 17] = [
    (Key::A, 0),
    (Key::W, 1),
    (Key::S, 2),
    (Key::E, 3),
    (Key::D, 4),
    (Key::F, 5),
    (Key::T, 6),
    (Key::G, 7),
    (Key::Y, 8),
    (Key::H, 9),
    (Key::U, 10),
    (Key::J, 11),
    (Key::K, 12),
    (Key::O, 13),
    (Key::L, 14),
    (Key::P, 15),
    (Key::Semicolon, 16),
];

/// Semitone offsets of the white keys in an octave.
const WHITE: [u8; 7] = [0, 2, 4, 5, 7, 9, 11];

/// An on-screen piano that sends notes to the audio thread.
///
/// Click or drag to play, or use the computer keyboard (`Z` / `X` change octave).
#[derive(Debug, Clone)]
pub struct Keyboard {
    /// Lowest note shown. Should be a C.
    pub first_note: u8,
    pub octaves: u8,
    /// Note-on velocity, `0.0..=1.0`.
    pub velocity: f32,
    /// Lowest note played by the `A` key.
    pub computer_octave_start: u8,
    mouse_note: Option<u8>,
    held: [bool; 128],
}

impl Default for Keyboard {
    fn default() -> Self {
        Self {
            first_note: 48,
            octaves: 3,
            velocity: 0.8,
            computer_octave_start: 60,
            mouse_note: None,
            held: [false; 128],
        }
    }
}

impl Keyboard {
    fn note_on(&mut self, note: u8, events: &mut EventSender) {
        if !self.held[note as usize] {
            self.held[note as usize] = true;
            events.send(EventKind::NoteOn {
                channel: 0,
                key: note,
                velocity: self.velocity,
                note_id: -1,
            });
        }
    }

    fn note_off(&mut self, note: u8, events: &mut EventSender) {
        if self.held[note as usize] {
            self.held[note as usize] = false;
            events.send(EventKind::NoteOff {
                channel: 0,
                key: note,
                velocity: 0.5,
                note_id: -1,
            });
        }
    }

    /// Draws the keyboard across the available width and handles input.
    pub fn show(&mut self, ui: &mut Ui, events: &mut EventSender) -> Response {
        let whites = self.octaves as usize * 7 + 1;
        let width = ui.available_width();
        let (rect, response) = ui.allocate_exact_size(vec2(width, 90.0), Sense::click_and_drag());
        let white_w = rect.width() / whites as f32;
        let keys = self.layout(rect, white_w, whites);

        // Mouse: black keys sit on top, so test them first.
        let pointer = response
            .interact_pointer_pos()
            .filter(|_| response.is_pointer_button_down_on());
        let hovered = pointer.and_then(|p| {
            keys.iter()
                .filter(|k| k.black)
                .chain(keys.iter().filter(|k| !k.black))
                .find(|k| k.rect.contains(p))
        });
        let target = hovered.map(|k| k.note);
        if target != self.mouse_note {
            if let Some(old) = self.mouse_note.take() {
                self.note_off(old, events);
            }
            if let Some(new) = target {
                self.note_on(new, events);
                self.mouse_note = Some(new);
            }
        }

        self.handle_computer_keys(ui, events);

        let painter = ui.painter_at(rect);
        for key in keys
            .iter()
            .filter(|k| !k.black)
            .chain(keys.iter().filter(|k| k.black))
        {
            let down = self.held[key.note as usize];
            let fill = match (key.black, down) {
                (_, true) => ui.visuals().selection.bg_fill,
                (false, false) => Color32::from_gray(235),
                (true, false) => Color32::from_gray(30),
            };
            painter.rect_filled(key.rect, 2.0, fill);
            painter.rect_stroke(
                key.rect,
                2.0,
                Stroke::new(1.0, Color32::from_gray(60)),
                StrokeKind::Inside,
            );
        }
        response
    }

    fn handle_computer_keys(&mut self, ui: &Ui, events: &mut EventSender) {
        if ui.ctx().egui_wants_keyboard_input() {
            return; // a text field has focus
        }
        let (down, octave_down, octave_up): (Vec<bool>, bool, bool) = ui.input(|i| {
            (
                KEY_MAP.iter().map(|(k, _)| i.key_down(*k)).collect(),
                i.key_pressed(Key::Z),
                i.key_pressed(Key::X),
            )
        });
        if octave_down || octave_up {
            for (_, offset) in KEY_MAP {
                self.note_off(
                    self.computer_octave_start.saturating_add(offset).min(127),
                    events,
                );
            }
            let start = self.computer_octave_start as i32 + if octave_up { 12 } else { -12 };
            self.computer_octave_start = start.clamp(0, 108) as u8;
        }
        for ((_, offset), is_down) in KEY_MAP.iter().zip(down) {
            let note = self.computer_octave_start.saturating_add(*offset).min(127);
            if is_down {
                self.note_on(note, events);
            } else if self.mouse_note != Some(note) {
                self.note_off(note, events);
            }
        }
    }

    fn layout(&self, rect: Rect, white_w: f32, whites: usize) -> Vec<KeyRect> {
        let mut keys = Vec::with_capacity(whites * 2);
        for i in 0..whites {
            let note = self.first_note as usize + (i / 7) * 12 + WHITE[i % 7] as usize;
            if note > 127 {
                break;
            }
            let x = rect.left() + i as f32 * white_w;
            keys.push(KeyRect {
                note: note as u8,
                black: false,
                rect: Rect::from_min_size(pos2(x, rect.top()), vec2(white_w, rect.height())),
            });
            // A black key sits after C, D, F, G and A.
            if matches!(i % 7, 0 | 1 | 3 | 4 | 5) && i + 1 < whites && note < 127 {
                let w = white_w * 0.6;
                keys.push(KeyRect {
                    note: note as u8 + 1,
                    black: true,
                    rect: Rect::from_min_size(
                        pos2(x + white_w - w / 2.0, rect.top()),
                        vec2(w, rect.height() * 0.6),
                    ),
                });
            }
        }
        keys
    }
}

struct KeyRect {
    note: u8,
    black: bool,
    rect: Rect,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_has_twelve_notes_per_octave() {
        let kb = Keyboard {
            octaves: 2,
            ..Keyboard::default()
        };
        let keys = kb.layout(
            Rect::from_min_size(pos2(0.0, 0.0), vec2(150.0, 90.0)),
            10.0,
            15,
        );
        let mut notes: Vec<u8> = keys.iter().map(|k| k.note).collect();
        notes.sort();
        assert_eq!(notes, (48..=72).collect::<Vec<u8>>());
    }

    #[test]
    fn note_on_and_off_are_not_repeated() {
        let (mut tx, mut rx) = ichos_core::event_queue(8);
        let mut kb = Keyboard::default();
        kb.note_on(60, &mut tx);
        kb.note_on(60, &mut tx);
        kb.note_off(60, &mut tx);
        kb.note_off(60, &mut tx);
        assert!(matches!(
            rx.try_recv(),
            Some(EventKind::NoteOn { key: 60, .. })
        ));
        assert!(matches!(
            rx.try_recv(),
            Some(EventKind::NoteOff { key: 60, .. })
        ));
        assert_eq!(rx.try_recv(), None);
    }
}

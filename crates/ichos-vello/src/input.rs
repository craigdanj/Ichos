//! Mouse input, gathered from window events between frames.

use crate::access::{NavKey, NavPress};
use emath::{Pos2, Vec2};
use ichos_wgpu_baseview::baseview::{DropData, Event, MouseButton, MouseEvent, ScrollDelta};
use keyboard_types::{Key, KeyState, NamedKey};
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// The longest gap between two clicks that makes a double-click.
const DOUBLE_CLICK_TIME: Duration = Duration::from_millis(400);
/// How far, in logical pixels, the second click of a double-click may land.
const DOUBLE_CLICK_SLOP: f32 = 6.0;
/// Logical pixels per line, for scroll wheels that report pixels.
const PIXELS_PER_LINE: f32 = 20.0;

/// The mouse as one frame sees it: where it is, and what happened since the
/// last frame. Positions are in logical pixels.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Input {
    /// Where the pointer is, or `None` when it's outside the window.
    pub pointer: Option<Pos2>,
    /// Where the primary button went down this frame, if it did.
    pub pressed: Option<Pos2>,
    /// Where the secondary (right) button went down this frame, if it did:
    /// widgets open their menu.
    pub secondary_pressed: Option<Pos2>,
    /// The primary button came up this frame.
    pub released: bool,
    /// The press this frame was the second of a double-click.
    pub double_clicked: bool,
    /// The primary button is held.
    pub primary_down: bool,
    /// Wheel movement this frame in lines; positive is up (away from you).
    pub scroll: f32,
    /// Shift is held: widgets adjust finely.
    pub shift: bool,
    /// Alt (Option) is held.
    pub alt: bool,
    /// Command (macOS) or Control (elsewhere) is held.
    pub command: bool,
    /// Files dropped on the window this frame, from the desktop or another
    /// app; [`pointer`](Self::pointer) is where they landed.
    pub dropped: Vec<PathBuf>,
    /// Keys that move the keyboard focus or act on the focused widget,
    /// pressed this frame: see [`crate::access`].
    pub keys: Vec<NavPress>,
}

/// Collects window events into the next frame's [`Input`].
#[derive(Debug, Default)]
pub(crate) struct InputCollector {
    next: Input,
    last_click: Option<(Instant, Pos2)>,
}

impl InputCollector {
    /// Takes in one event. `scale` converts physical to panel pixels, and
    /// `offset` is the panel's top left in the window, in panel pixels.
    /// Returns whether it was a mouse event (so worth a redraw).
    pub(crate) fn event(&mut self, event: &Event, scale: f64, offset: Vec2) -> bool {
        if let Event::Keyboard(key) = event {
            return match nav_key(key) {
                Some(press) => {
                    self.next.keys.push(press);
                    true
                }
                None => false,
            };
        }
        let Event::Mouse(event) = event else {
            return false;
        };
        match event {
            MouseEvent::CursorMoved {
                position,
                modifiers,
            } => {
                let logical = position.to_logical::<f64>(scale.max(f64::MIN_POSITIVE));
                self.next.pointer = Some(Pos2::new(logical.x as f32, logical.y as f32) - offset);
                self.modifiers(modifiers);
            }
            MouseEvent::ButtonPressed {
                button: MouseButton::Left,
                modifiers,
            } => {
                self.modifiers(modifiers);
                let Some(at) = self.next.pointer else {
                    return true;
                };
                let now = Instant::now();
                let double = self.last_click.is_some_and(|(when, where_)| {
                    now.duration_since(when) <= DOUBLE_CLICK_TIME
                        && where_.distance(at) <= DOUBLE_CLICK_SLOP
                });
                // A third click starts a new pair rather than another double.
                self.last_click = if double { None } else { Some((now, at)) };
                self.next.pressed = Some(at);
                self.next.double_clicked |= double;
                self.next.primary_down = true;
            }
            MouseEvent::ButtonPressed {
                button: MouseButton::Right,
                modifiers,
            } => {
                self.modifiers(modifiers);
                self.next.secondary_pressed = self.next.pointer;
            }
            MouseEvent::ButtonReleased {
                button: MouseButton::Left,
                modifiers,
            } => {
                self.modifiers(modifiers);
                self.next.released = true;
                self.next.primary_down = false;
            }
            MouseEvent::WheelScrolled { delta, modifiers } => {
                self.modifiers(modifiers);
                self.next.scroll += match delta {
                    ScrollDelta::Lines { y, .. } => *y,
                    ScrollDelta::Pixels { y, .. } => *y / scale as f32 / PIXELS_PER_LINE,
                };
            }
            MouseEvent::DragEntered { position, .. } | MouseEvent::DragMoved { position, .. } => {
                let logical = position.to_logical::<f64>(scale.max(f64::MIN_POSITIVE));
                self.next.pointer = Some(Pos2::new(logical.x as f32, logical.y as f32) - offset);
            }
            MouseEvent::DragDropped { position, data, .. } => {
                let logical = position.to_logical::<f64>(scale.max(f64::MIN_POSITIVE));
                self.next.pointer = Some(Pos2::new(logical.x as f32, logical.y as f32) - offset);
                if let DropData::Files(files) = data {
                    self.next.dropped.extend(files.iter().cloned());
                }
            }
            MouseEvent::DragLeft => self.next.pointer = None,
            MouseEvent::CursorLeft => self.next.pointer = None,
            _ => {}
        }
        true
    }

    fn modifiers(&mut self, modifiers: &keyboard_types::Modifiers) {
        self.next.shift = modifiers.shift();
        self.next.alt = modifiers.alt();
        self.next.command = if cfg!(target_os = "macos") {
            modifiers.meta()
        } else {
            modifiers.ctrl()
        };
    }

    /// This frame's input. Clears what happened, keeps what is held.
    pub(crate) fn take(&mut self) -> Input {
        let frame = self.next.clone();
        self.next.pressed = None;
        self.next.secondary_pressed = None;
        self.next.released = false;
        self.next.double_clicked = false;
        self.next.scroll = 0.0;
        self.next.dropped.clear();
        self.next.keys.clear();
        frame
    }
}

/// The navigation key a key press is, if it is one. Presses with Command,
/// Control or Alt are left for the host's shortcuts.
pub(crate) fn nav_key(event: &keyboard_types::KeyboardEvent) -> Option<NavPress> {
    let m = event.modifiers;
    if event.state != KeyState::Down || m.ctrl() || m.meta() || m.alt() || event.is_composing {
        return None;
    }
    let key = match &event.key {
        Key::Named(NamedKey::Tab) => NavKey::Tab,
        Key::Named(NamedKey::ArrowUp) => NavKey::Up,
        Key::Named(NamedKey::ArrowDown) => NavKey::Down,
        Key::Named(NamedKey::ArrowLeft) => NavKey::Left,
        Key::Named(NamedKey::ArrowRight) => NavKey::Right,
        Key::Named(NamedKey::PageUp) => NavKey::PageUp,
        Key::Named(NamedKey::PageDown) => NavKey::PageDown,
        Key::Named(NamedKey::Home) => NavKey::Home,
        Key::Named(NamedKey::End) => NavKey::End,
        Key::Named(NamedKey::Enter) => NavKey::Activate,
        Key::Named(NamedKey::Escape) => NavKey::Escape,
        Key::Character(c) if c == " " => NavKey::Activate,
        _ => return None,
    };
    Some(NavPress {
        key,
        shift: m.shift(),
    })
}

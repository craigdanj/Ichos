//! baseview events to egui input, and egui's platform output back to the
//! system (clipboard, links), for any window that runs egui: the OpenGL
//! [`EguiWindow`](crate::EguiWindow) and other renderers' windows alike.

use copypasta::ClipboardProvider;
use egui::{Pos2, pos2};
use keyboard_types::Modifiers;

use log::error;

/// Turns baseview events into egui input events, keeping the state that
/// needs (the pointer's position, the modifiers held), and carries out
/// egui's clipboard and link requests.
pub struct EventTranslator {
    modifiers: egui::Modifiers,
    pointer: Option<Pos2>,
    clipboard: Option<copypasta::ClipboardContext>,
}

impl std::fmt::Debug for EventTranslator {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EventTranslator")
            .field("modifiers", &self.modifiers)
            .field("pointer", &self.pointer)
            .finish_non_exhaustive()
    }
}

impl Default for EventTranslator {
    fn default() -> Self {
        Self::new()
    }
}

impl EventTranslator {
    pub fn new() -> Self {
        let clipboard = match copypasta::ClipboardContext::new() {
            Ok(clipboard) => Some(clipboard),
            Err(e) => {
                error!("Failed to initialize clipboard: {}", e);
                None
            }
        };
        Self {
            modifiers: egui::Modifiers::default(),
            pointer: None,
            clipboard,
        }
    }

    /// The pointer's last position, in egui points.
    pub fn pointer(&self) -> Option<Pos2> {
        self.pointer
    }

    /// Adds what `event` means to egui to `input`. `points_scale` is physical
    /// pixels per egui point (the system scale times egui's zoom), and
    /// `system_scale` physical pixels per logical pixel. Returns whether
    /// egui had anything to do with it, so the window should redraw.
    pub fn event(
        &mut self,
        event: &baseview::Event,
        points_scale: f64,
        system_scale: f64,
        input: &mut egui::RawInput,
    ) -> bool {
        match event {
            baseview::Event::Mouse(event) => match event {
                baseview::MouseEvent::CursorMoved {
                    position,
                    modifiers,
                } => {
                    self.update_modifiers(modifiers, input);
                    let logical = position.to_logical::<f32>(points_scale);
                    let pos = pos2(logical.x, logical.y);
                    self.pointer = Some(pos);
                    input.events.push(egui::Event::PointerMoved(pos));
                }
                baseview::MouseEvent::ButtonPressed { button, modifiers }
                | baseview::MouseEvent::ButtonReleased { button, modifiers } => {
                    self.update_modifiers(modifiers, input);
                    let pressed = matches!(event, baseview::MouseEvent::ButtonPressed { .. });
                    if let Some(pos) = self.pointer
                        && let Some(button) = crate::translate::translate_mouse_button(*button)
                    {
                        input.events.push(egui::Event::PointerButton {
                            pos,
                            button,
                            pressed,
                            modifiers: self.modifiers,
                        });
                    }
                }
                baseview::MouseEvent::WheelScrolled { delta, modifiers } => {
                    self.update_modifiers(modifiers, input);
                    #[allow(unused_mut)]
                    let (unit, mut delta) = match delta {
                        baseview::ScrollDelta::Lines { x, y } => {
                            (egui::MouseWheelUnit::Line, egui::vec2(*x, *y))
                        }
                        baseview::ScrollDelta::Pixels { x, y } => (
                            egui::MouseWheelUnit::Point,
                            egui::vec2(*x, *y) * system_scale as f32,
                        ),
                    };
                    if cfg!(target_os = "macos") {
                        // This is still buggy in winit despite
                        // https://github.com/rust-windowing/winit/issues/1695 being closed
                        delta.x *= -1.0;
                    }
                    input.events.push(egui::Event::MouseWheel {
                        unit,
                        delta,
                        modifiers: self.modifiers,
                        phase: egui::TouchPhase::Move,
                        source: egui::MouseWheelSource::Unknown,
                    });
                }
                baseview::MouseEvent::CursorLeft => {
                    self.pointer = None;
                    input.events.push(egui::Event::PointerGone);
                }
                _ => return false,
            },
            baseview::Event::Keyboard(event) => {
                self.update_modifiers(&event.modifiers, input);
                let pressed = event.state == keyboard_types::KeyState::Down;
                let modifiers = self.modifiers;
                if let Some(key) = crate::translate::translate_virtual_key(&event.key) {
                    input.events.push(egui::Event::Key {
                        key,
                        physical_key: None,
                        pressed,
                        repeat: event.repeat,
                        modifiers,
                    });
                }
                if pressed {
                    // VirtualKeyCode::Paste etc in winit are broken/untrustworthy,
                    // so we detect these things manually.
                    if is_cut_command(modifiers, event.code) {
                        input.events.push(egui::Event::Cut);
                    } else if is_copy_command(modifiers, event.code) {
                        input.events.push(egui::Event::Copy);
                    } else if is_paste_command(modifiers, event.code) {
                        if let Some(clipboard) = self.clipboard.as_mut() {
                            match clipboard.get_contents() {
                                Ok(contents) => input.events.push(egui::Event::Text(contents)),
                                Err(err) => error!("Paste error: {}", err),
                            }
                        }
                    } else if let keyboard_types::Key::Character(written) = &event.key
                        && !modifiers.ctrl
                        && !modifiers.command
                    {
                        input.events.push(egui::Event::Text(written.clone()));
                    }
                }
            }
            baseview::Event::Window(event) => {
                let focused = match event {
                    baseview::WindowEvent::Focused => true,
                    baseview::WindowEvent::Unfocused => false,
                    _ => return false,
                };
                input.events.push(egui::Event::WindowFocused(focused));
                if let Some(viewport) = input.viewports.get_mut(&input.viewport_id) {
                    viewport.focused = Some(focused);
                }
            }
            _ => return false,
        }
        true
    }

    /// Carries out the clipboard and link requests in `output`, emptying its
    /// list of commands.
    pub fn handle_output(&mut self, output: &mut egui::PlatformOutput) {
        for command in output.commands.drain(..) {
            match command {
                egui::OutputCommand::CopyText(text) => {
                    if let Some(clipboard) = self.clipboard.as_mut()
                        && let Err(err) = clipboard.set_contents(text)
                    {
                        error!("Copy/Cut error: {}", err);
                    }
                }
                egui::OutputCommand::CopyImage(_) => {
                    log::warn!("Copying images is not supported in egui_baseview.");
                }
                egui::OutputCommand::OpenUrl(open_url) => {
                    if let Err(err) = open::that_detached(&open_url.url) {
                        error!("Open error: {}", err);
                    }
                }
                egui::OutputCommand::TextSelectionSettled(_) => {}
            }
        }
    }

    /// Updates the modifiers from a mouse or key event's, telling egui when
    /// they change.
    fn update_modifiers(&mut self, new: &Modifiers, input: &mut egui::RawInput) {
        let (mac_cmd, command) = if cfg!(target_os = "macos") {
            (new.meta(), new.meta())
        } else {
            (false, new.ctrl())
        };
        let new = egui::Modifiers {
            alt: new.alt(),
            ctrl: new.ctrl(),
            shift: new.shift(),
            mac_cmd,
            command,
        };
        if self.modifiers != new {
            self.modifiers = new;
            input.events.push(egui::Event::ModifiersChanged(new));
        }
    }
}

/// baseview's cursor for an egui cursor icon.
pub fn cursor_for(icon: egui::CursorIcon) -> baseview::MouseCursor {
    crate::translate::translate_cursor_icon(icon)
}

fn is_cut_command(modifiers: egui::Modifiers, keycode: keyboard_types::Code) -> bool {
    (modifiers.command && keycode == keyboard_types::Code::KeyX)
        || (cfg!(target_os = "windows")
            && modifiers.shift
            && keycode == keyboard_types::Code::Delete)
}

fn is_copy_command(modifiers: egui::Modifiers, keycode: keyboard_types::Code) -> bool {
    (modifiers.command && keycode == keyboard_types::Code::KeyC)
        || (cfg!(target_os = "windows")
            && modifiers.ctrl
            && keycode == keyboard_types::Code::Insert)
}

fn is_paste_command(modifiers: egui::Modifiers, keycode: keyboard_types::Code) -> bool {
    (modifiers.command && keycode == keyboard_types::Code::KeyV)
        || (cfg!(target_os = "windows")
            && modifiers.shift
            && keycode == keyboard_types::Code::Insert)
}

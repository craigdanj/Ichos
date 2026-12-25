//! What the DAW does with each parameter, for the editor to show.

use ichos_params::ParamHash;
use std::collections::BTreeMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

/// What the DAW's automation does with a parameter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum Automation {
    /// There is none.
    #[default]
    None,
    /// There is some, but it isn't playing.
    Present,
    Playing,
    Recording,
    /// It would be playing, but the user has taken over the knob.
    Overridden,
}

/// The hardware control the DAW has linked to a parameter.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HardwareLink {
    /// Which control, in a few characters. May be empty.
    pub label: String,
    /// The same at more length. May be empty.
    pub description: String,
    /// The color of the control's light, as red, green and blue.
    pub color: Option<[u8; 3]>,
}

/// What the DAW does with one parameter.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ParamMark {
    pub hardware: Option<HardwareLink>,
    pub automation: Automation,
    /// The color the DAW shows the automation in, as red, green and blue.
    pub automation_color: Option<[u8; 3]>,
}

impl ParamMark {
    /// A line for each thing marked, for a tooltip. Empty without any.
    pub fn text(&self) -> String {
        let hardware = self
            .hardware
            .as_ref()
            .map(|h| match (&*h.label, &*h.description) {
                ("", "") => "On a hardware control".to_owned(),
                ("", what) | (what, "") => format!("On {what}"),
                (label, what) => format!("On {label}: {what}"),
            });
        let automation = match self.automation {
            Automation::None => None,
            Automation::Present => Some("Automated"),
            Automation::Playing => Some("Automation playing"),
            Automation::Recording => Some("Automation recording"),
            Automation::Overridden => Some("Automation overridden"),
        };
        let lines: Vec<String> = hardware
            .into_iter()
            .chain(automation.map(str::to_owned))
            .collect();
        lines.join("\n")
    }
}

/// Every parameter's [`ParamMark`], set by the wrapper as the DAW says so and
/// read by the editor through [`GuiHost::param_marks`](crate::GuiHost::param_marks).
/// The widgets of ichos-egui and ichos-vello show them by themselves. Not for
/// the audio thread.
#[derive(Debug, Default)]
pub struct ParamMarks {
    marks: Mutex<BTreeMap<ParamHash, ParamMark>>,
    /// So that editors needn't lock when there are none, as usual.
    any: AtomicBool,
}

impl ParamMarks {
    /// `param`'s mark, or `None` when the DAW does nothing special with it.
    pub fn get(&self, param: ParamHash) -> Option<ParamMark> {
        if !self.any.load(Ordering::Acquire) {
            return None;
        }
        self.lock().get(&param).cloned()
    }

    pub fn set_hardware(&self, param: ParamHash, link: Option<HardwareLink>) {
        self.change(param, |m| m.hardware = link);
    }

    pub fn set_automation(&self, param: ParamHash, automation: Automation, color: Option<[u8; 3]>) {
        self.change(param, |m| {
            m.automation = automation;
            m.automation_color = color.filter(|_| automation != Automation::None);
        });
    }

    fn change(&self, param: ParamHash, change: impl FnOnce(&mut ParamMark)) {
        crate::audio_thread::check("marked a parameter");
        let mut marks = self.lock();
        let mark = marks.entry(param).or_default();
        change(mark);
        if *mark == ParamMark::default() {
            marks.remove(&param);
        }
        self.any.store(!marks.is_empty(), Ordering::Release);
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, BTreeMap<ParamHash, ParamMark>> {
        self.marks.lock().unwrap_or_else(|e| e.into_inner())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_come_and_go() {
        let marks = ParamMarks::default();
        assert_eq!(marks.get(1), None);
        let link = HardwareLink {
            label: "K3".into(),
            description: "Launch Control knob 3".into(),
            color: Some([255, 0, 0]),
        };
        marks.set_hardware(1, Some(link));
        marks.set_automation(1, Automation::Playing, Some([0, 255, 0]));
        assert_eq!(
            marks.get(1).unwrap().text(),
            "On K3: Launch Control knob 3\nAutomation playing"
        );
        assert_eq!(marks.get(2), None);
        marks.set_hardware(1, None);
        assert_eq!(marks.get(1).unwrap().text(), "Automation playing");
        // a color left over from before doesn't keep the mark
        marks.set_automation(1, Automation::None, Some([0, 255, 0]));
        assert_eq!(marks.get(1), None);
    }
}

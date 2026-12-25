//! Pages of parameters for hardware controllers.

/// Parameters that belong together on a controller's eight knobs, returned by
/// [`Plugin::control_pages`](crate::Plugin::control_pages).
///
/// ```
/// use ichos_core::ControlPage;
///
/// let pages = [
///     ControlPage::new("Filter", ["cutoff", "resonance", "drive"]),
///     // an empty ID leaves a knob free, here to start the envelope on the second row
///     ControlPage::new("Amp", ["volume", "", "", "", "attack", "decay", "sustain", "release"]),
///     ControlPage::new("LFO 1", ["lfo1.rate", "lfo1.depth"]).in_section("Modulation"),
/// ];
/// assert_eq!(pages[1].params.len(), ControlPage::KNOBS);
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ControlPage {
    /// Groups pages in the host's list. May be empty.
    pub section: String,
    pub name: String,
    /// The IDs of the parameters, knob by knob; `""` for a knob without one.
    /// More than [`KNOBS`](Self::KNOBS) continue on further pages.
    pub params: Vec<String>,
}

impl ControlPage {
    /// How many knobs a page has.
    pub const KNOBS: usize = 8;

    pub fn new<S: Into<String>>(
        name: impl Into<String>,
        params: impl IntoIterator<Item = S>,
    ) -> Self {
        Self {
            section: String::new(),
            name: name.into(),
            params: params.into_iter().map(Into::into).collect(),
        }
    }

    pub fn in_section(mut self, section: impl Into<String>) -> Self {
        self.section = section.into();
        self
    }
}

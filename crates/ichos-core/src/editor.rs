/// A plugin's GUI, independent of the GUI library that draws it.
///
/// Each GUI adapter (`ichos-egui` today) implements this. A standalone app
/// opens the editor as its main window; plugin wrappers will embed it in the
/// host's window (Phase 3 adds an `attach` method for that).
pub trait Editor: Send {
    /// Initial window size in logical pixels.
    fn size(&self) -> (u32, u32);

    /// Opens the editor as a top-level window and blocks until it closes.
    /// Must be called on the main thread.
    fn run_window(self: Box<Self>, title: &str) -> Result<(), EditorError>;
}

/// Why an editor couldn't be opened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditorError(pub String);

impl std::fmt::Display for EditorError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "editor error: {}", self.0)
    }
}

impl std::error::Error for EditorError {}

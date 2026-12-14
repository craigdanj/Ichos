//! Native open and save dialogs that don't block the editor, and a file slot
//! widget that feeds a [`Loader`](ichos_core::Loader).
//!
//! The same code works in a plugin window inside a DAW and in a standalone
//! app. Dialogs open without stopping the editor (on macOS as a sheet), and
//! the editor polls for the answer each frame, so a slow decision never stalls
//! the host's UI. Audio keeps running either way: the chosen path goes to a
//! loader, which reads the file on its own thread.

use egui::{Color32, Context, Response, RichText, Sense, Stroke, StrokeKind, Ui};
use ichos_core::LoadStatus;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Poll, Wake, Waker};

type Answer = Pin<Box<dyn Future<Output = Option<rfd::FileHandle>> + Send>>;

/// An open, save or folder dialog. Keep it in the editor's state: call
/// [`open`](Self::open) (or [`save`](Self::save), [`pick_folder`](Self::pick_folder))
/// from a button, then [`poll`](Self::poll) every frame for the answer.
///
/// ```no_run
/// # use ichos_egui::FileDialog;
/// # let ui: &mut egui::Ui = todo!();
/// let mut dialog = FileDialog::new("Load sample").filter("Audio", &["wav", "flac"]);
/// // each frame:
/// if ui.button("Browse…").clicked() {
///     dialog.open();
/// }
/// if let Some(path) = dialog.poll(ui.ctx()) {
///     // hand `path` to a Loader
/// }
/// ```
///
/// The folder of the last file chosen is where the next dialog starts.
pub struct FileDialog {
    title: String,
    filters: Vec<(String, Vec<String>)>,
    directory: Option<PathBuf>,
    pending: Option<Answer>,
}

impl std::fmt::Debug for FileDialog {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FileDialog")
            .field("title", &self.title)
            .field("filters", &self.filters)
            .field("directory", &self.directory)
            .field("open", &self.is_open())
            .finish()
    }
}

impl FileDialog {
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            filters: Vec::new(),
            directory: None,
            pending: None,
        }
    }

    /// Adds a file type choice, such as `("Audio", &["wav", "flac"])`
    /// (extensions without the dot). The first one is selected.
    pub fn filter(mut self, name: impl Into<String>, extensions: &[&str]) -> Self {
        self.filters.push((
            name.into(),
            extensions
                .iter()
                .map(|e| e.trim_start_matches('.').to_lowercase())
                .collect(),
        ));
        self
    }

    /// Where the next dialog starts (also set by each choice).
    pub fn directory(mut self, dir: impl Into<PathBuf>) -> Self {
        self.directory = Some(dir.into());
        self
    }

    /// Sets where the next dialog starts, such as the folder of a file restored
    /// with the project.
    pub fn set_directory(&mut self, dir: impl Into<PathBuf>) {
        self.directory = Some(dir.into());
    }

    /// The folder the next dialog starts in.
    pub fn current_directory(&self) -> Option<&Path> {
        self.directory.as_deref()
    }

    /// Whether `path` has one of the filters' extensions (any path, with no filters).
    pub fn accepts(&self, path: &Path) -> bool {
        if self.filters.is_empty() {
            return true;
        }
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_lowercase);
        ext.is_some_and(|ext| self.filters.iter().any(|(_, exts)| exts.contains(&ext)))
    }

    fn rfd(&self) -> rfd::AsyncFileDialog {
        let mut d = rfd::AsyncFileDialog::new().set_title(&self.title);
        for (name, exts) in &self.filters {
            d = d.add_filter(name, exts);
        }
        if let Some(dir) = &self.directory {
            d = d.set_directory(dir);
        }
        d
    }

    /// Shows a dialog for choosing a file to open. Does nothing if one is
    /// already showing.
    pub fn open(&mut self) {
        if self.pending.is_none() {
            self.pending = Some(Box::pin(self.rfd().pick_file()));
        }
    }

    /// Shows a dialog for choosing where to save, suggesting `file_name`.
    pub fn save(&mut self, file_name: &str) {
        if self.pending.is_none() {
            self.pending = Some(Box::pin(self.rfd().set_file_name(file_name).save_file()));
        }
    }

    /// Shows a dialog for choosing a folder.
    pub fn pick_folder(&mut self) {
        if self.pending.is_none() {
            self.pending = Some(Box::pin(self.rfd().pick_folder()));
        }
    }

    /// Whether a dialog is showing.
    pub fn is_open(&self) -> bool {
        self.pending.is_some()
    }

    /// The path chosen, once, when the dialog closes (`None` while it's
    /// open, if it was cancelled, or if none was shown). Call every frame;
    /// the editor is woken when the answer arrives.
    pub fn poll(&mut self, ctx: &Context) -> Option<PathBuf> {
        let pending = self.pending.as_mut()?;
        let waker = Waker::from(Arc::new(Repaint(ctx.clone())));
        let Poll::Ready(answer) = pending
            .as_mut()
            .poll(&mut std::task::Context::from_waker(&waker))
        else {
            return None;
        };
        self.pending = None;
        let path = answer?.path().to_path_buf();
        let folder = if path.is_dir() {
            Some(path.as_path())
        } else {
            path.parent()
        };
        self.directory = folder.map(Path::to_path_buf);
        Some(path)
    }
}

/// Wakes the editor when a dialog answers.
struct Repaint(Context);

impl Wake for Repaint {
    fn wake(self: Arc<Self>) {
        self.0.request_repaint();
    }
}

/// A row for choosing the file a [`Loader`](ichos_core::Loader) reads: a
/// "Browse…" button, the file's name and what the loader is doing with it
/// (from `status`). Files dropped on the editor window are taken too, if
/// `dialog` [accepts](FileDialog::accepts) their type, so several slots
/// with different filters can share a window.
///
/// `idle` is shown before anything is chosen, such as "No sample" or the name
/// of a built-in default. Returns a newly chosen path, to pass to the loader.
pub fn file_slot(
    ui: &mut Ui,
    dialog: &mut FileDialog,
    status: &LoadStatus,
    idle: &str,
) -> Option<PathBuf> {
    let hovering = ui.input(|i| {
        i.raw
            .hovered_files
            .iter()
            .any(|f| f.path.as_deref().is_some_and(|p| dialog.accepts(p)))
    });
    let dropped = ui.input(|i| {
        i.raw
            .dropped_files
            .iter()
            .map(|f| f.path())
            .find(|p| !p.as_os_str().is_empty() && dialog.accepts(p))
            .map(Path::to_path_buf)
    });
    let row = ui.horizontal(|ui| {
        let browse = ui.add_enabled(!dialog.is_open(), egui::Button::new("Browse…"));
        if browse.clicked() {
            dialog.open();
        }
        let (text, colour) = match status {
            LoadStatus::Idle => (idle.to_string(), None),
            LoadStatus::Loading(name) | LoadStatus::Ready(name) => {
                (format!("Loading {name}…"), None)
            }
            LoadStatus::Loaded(name) => (name.clone(), None),
            LoadStatus::Failed { label, error } => (
                format!("Couldn't load {label}: {error}"),
                Some(ui.visuals().error_fg_color),
            ),
            _ => (idle.to_string(), None),
        };
        let mut text = RichText::new(text);
        if let Some(c) = colour {
            text = text.color(c);
        }
        ui.label(text);
    });
    if hovering {
        let stroke = Stroke::new(1.5, ui.visuals().selection.stroke.color);
        ui.painter().rect_stroke(
            row.response.rect.expand(3.0),
            3.0,
            stroke,
            StrokeKind::Outside,
        );
        ui.ctx().request_repaint();
    }
    dialog.poll(ui.ctx()).or(dropped)
}

/// An area to drop files on, for editors that want a bigger target than
/// [`file_slot`]. Returns the first dropped file `dialog` accepts.
pub fn drop_zone(
    ui: &mut Ui,
    dialog: &FileDialog,
    size: egui::Vec2,
    text: &str,
) -> (Response, Option<PathBuf>) {
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let hovering = ui.input(|i| {
        i.raw
            .hovered_files
            .iter()
            .any(|f| f.path.as_deref().is_some_and(|p| dialog.accepts(p)))
    });
    let visuals = ui.visuals();
    let stroke = if hovering {
        visuals.selection.stroke
    } else {
        Stroke::new(1.0, visuals.weak_text_color())
    };
    let painter = ui.painter_at(rect);
    painter.rect(
        rect,
        4.0,
        if hovering {
            visuals.selection.bg_fill.gamma_multiply(0.3)
        } else {
            Color32::TRANSPARENT
        },
        stroke,
        StrokeKind::Inside,
    );
    painter.text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        text,
        egui::FontId::proportional(13.0),
        visuals.text_color(),
    );
    let dropped = ui.input(|i| {
        i.raw
            .dropped_files
            .iter()
            .map(|f| f.path())
            .find(|p| !p.as_os_str().is_empty() && dialog.accepts(p))
            .map(Path::to_path_buf)
    });
    (response, dropped)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_match_extensions_case_insensitively() {
        let d = FileDialog::new("t").filter("Audio", &[".WAV", "flac"]);
        assert!(d.accepts(Path::new("/a/b.wav")));
        assert!(d.accepts(Path::new("/a/b.FLAC")));
        assert!(!d.accepts(Path::new("/a/b.txt")));
        assert!(!d.accepts(Path::new("/a/noext")));
        assert!(FileDialog::new("t").accepts(Path::new("anything")));
    }

    #[derive(Debug)]
    struct Dropped(PathBuf);
    impl egui::DroppedFile for Dropped {
        fn path(&self) -> &Path {
            &self.0
        }
        fn bytes(&self) -> Result<Vec<u8>, String> {
            Err("not read".into())
        }
    }

    #[test]
    fn a_slot_takes_dropped_files_it_accepts() {
        let mut d = FileDialog::new("t").filter("Audio", &["wav"]);
        let ctx = Context::default();
        let mut got = Vec::new();
        for name in ["notes.txt", "hall.wav"] {
            let input = egui::RawInput {
                dropped_files: vec![Arc::new(Dropped(PathBuf::from(name)))],
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                got.push(file_slot(ui, &mut d, &LoadStatus::Idle, "No file"))
            });
            out.textures_delta.clear(); // headless: nothing uploads them
        }
        assert_eq!(got, [None, Some(PathBuf::from("hall.wav"))]);
        assert!(!d.is_open());
        assert_eq!(d.poll(&ctx), None, "no dialog shown");
    }
}

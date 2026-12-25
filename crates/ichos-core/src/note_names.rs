//! Names for keys, such as the drums of a kit.

use std::sync::Mutex;

/// What a key plays, shown by the DAW on its piano roll.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoteName {
    /// The MIDI key (60 is middle C), or `None` for all of them.
    pub key: Option<u8>,
    /// The MIDI channel (0 to 15), or `None` for all of them.
    pub channel: Option<u8>,
    pub name: String,
}

impl NoteName {
    /// Names `key` on every channel.
    pub fn new(key: u8, name: impl Into<String>) -> Self {
        Self {
            key: Some(key),
            channel: None,
            name: name.into(),
        }
    }

    pub fn on_channel(mut self, channel: u8) -> Self {
        self.channel = Some(channel);
        self
    }
}

/// The names of a plugin's keys, returned by
/// [`Plugin::note_names`](crate::Plugin::note_names). Keep the `Arc`, and
/// [`set`](Self::set) new names when the plugin loads another kit; the DAW
/// is told. Not for the audio thread.
///
/// ```
/// use ichos_core::{NoteName, NoteNames};
///
/// let names = NoteNames::new([NoteName::new(36, "Kick"), NoteName::new(38, "Snare")]);
/// names.set([NoteName::new(36, "808 Kick")]);
/// assert_eq!(names.get()[0].name, "808 Kick");
/// ```
#[derive(Default)]
pub struct NoteNames {
    names: Mutex<Vec<NoteName>>,
    listener: Mutex<Option<Listener>>,
}

type Listener = Box<dyn Fn() + Send>;

impl std::fmt::Debug for NoteNames {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NoteNames")
            .field("names", &self.names)
            .finish_non_exhaustive()
    }
}

impl NoteNames {
    pub fn new(names: impl IntoIterator<Item = NoteName>) -> Self {
        Self {
            names: Mutex::new(names.into_iter().collect()),
            listener: Mutex::new(None),
        }
    }

    pub fn get(&self) -> Vec<NoteName> {
        self.lock().clone()
    }

    /// Replaces all the names. Any thread but the audio thread.
    pub fn set(&self, names: impl IntoIterator<Item = NoteName>) {
        crate::audio_thread::check("set note names");
        let new: Vec<_> = names.into_iter().collect();
        {
            let mut names = self.lock();
            if *names == new {
                return;
            }
            *names = new;
        }
        let listener = self.listener.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(changed) = &*listener {
            changed();
        }
    }

    /// For wrappers: calls `changed`, on whichever thread, after each change.
    /// Once `None` is set, the old one isn't running and won't be called.
    #[doc(hidden)]
    pub fn listen(&self, changed: Option<Listener>) {
        *self.listener.lock().unwrap_or_else(|e| e.into_inner()) = changed;
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<NoteName>> {
        self.names.lock().unwrap_or_else(|e| e.into_inner())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn only_real_changes_are_announced() {
        let names = NoteNames::new([NoteName::new(36, "Kick")]);
        let count = Arc::new(AtomicUsize::new(0));
        let c = count.clone();
        names.listen(Some(Box::new(move || {
            _ = c.fetch_add(1, Ordering::Relaxed)
        })));
        names.set([NoteName::new(36, "Kick")]);
        assert_eq!(count.load(Ordering::Relaxed), 0, "the same as before");
        names.set([NoteName::new(36, "Kick").on_channel(9)]);
        assert_eq!(count.load(Ordering::Relaxed), 1);
        names.listen(None);
        names.set([]);
        assert_eq!(count.load(Ordering::Relaxed), 1);
        assert!(names.get().is_empty());
    }
}

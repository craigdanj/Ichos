# Loading files

Samples, impulse responses, wavetables and tuning files take time to read and
prepare, far longer than a block lasts. They must be loaded off the audio
thread and handed over without the audio thread waiting.

## Loaders

`ichos::loader::<T>()` gives you a pair:

- a `Loader<T>` for the editor or main thread, which runs each job (read a
  file, resample it, build an impulse response) on its own worker thread.
  The newest request wins.
- a `LoadReceiver<T>` for the audio thread. In `process`,
  `receiver.update(&mut slot)` swaps a finished result into `slot` without
  blocking or allocating, and sends the old value back to the worker to be
  freed there.

```rust,ignore
// in the plugin:
let (loader, receiver) = ichos::loader::<Sample>();

// in the editor:
loader.load(name, move || read_sample(&path));

// in process():
if self.receiver.update(&mut self.sample) {
    // a new sample arrived
}
```

`loader.status()` tells the editor whether it's idle, loading, loaded or
failed, and why.

The `convolver` example loads impulse responses this way, saves the path with
the project, and loads again when the sample rate changes. The `sampler`
example plays a file across the keyboard: it fades playing notes out (and
reports their ends with `Voices::stop_all`) before swapping in a new sample.

## Choosing a file

`ichos::gui::FileDialog` shows the system's open, save or folder dialog
without blocking the editor; the editor checks for the answer each frame. It
works the same in a plugin window and a standalone app.

`file_slot` combines a **Browse…** button, the file's name, the loader's
status and drag-and-drop, filtered by the dialog's file types:

```rust,ignore
// editor state: FileDialog::new("Load sample").filter("Audio", &["wav", "flac"])
if let Some(path) = file_slot(ui, &mut dialog, &loader.status(), "No sample") {
    loader.load(name_of(&path), move || read_sample(&path));
}
```

`drop_zone` is just the drag-and-drop part, for a larger target.

## Reading audio files

`ichos::io` reads WAV, AIFF, FLAC and MP3, writes WAV and FLAC, resamples, and loads impulse
responses, so the job you give a loader is usually a call or two.

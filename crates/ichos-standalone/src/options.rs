use crate::{StandaloneError, fail};

const HELP: &str = "\
Options:
  --list-devices      List audio devices and exit
  --output <name>     Audio output device (default: system default)
  --input <name>      Audio input device, for effects (default: system default)
  --buffer <frames>   Ask the device for a fixed buffer size
  --no-midi           Don't connect MIDI inputs
  --midi-output <name>
                      Send the plugin's MIDI output to this port (default, for
                      plugins that make MIDI: a virtual port named after it)
  --link              Keep tempo and beat in step with Ableton Link apps on the
                      local network
  --record <file>     Record the plugin's output to a WAV file
  --record-input <file>
                      Record the audio input (before the plugin) to a WAV file
  --record-format <f> float (default), 24 or 16
  --state <file>      Keep the plugin's settings in this file between launches
                      (default: a file in the system's app settings folder)
  --fresh             Start from the default settings (still saved on quit)
  --no-state          Don't restore or save the settings
  --help              Show this help";

/// Where the app keeps the plugin's settings between launches (see
/// [`crate::SavedState`]).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum StateFile {
    /// [`crate::default_state_path`].
    #[default]
    Default,
    At(std::path::PathBuf),
    /// Neither restored nor saved.
    Off,
}

/// Settings for [`crate::run_with`]. All default to "use the system default".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Options {
    pub output_device: Option<String>,
    pub input_device: Option<String>,
    pub buffer_frames: Option<u32>,
    pub midi: bool,
    /// Where plugins that make MIDI send it: an output port whose name
    /// contains this. `None` opens a virtual port named after the plugin
    /// (macOS and Linux).
    pub midi_output: Option<String>,
    /// Follow the tempo and beat of Ableton Link apps on the local network.
    pub link: bool,
    pub list_devices: bool,
    /// Record the plugin's output here.
    pub record: Option<std::path::PathBuf>,
    /// Record the device input here.
    pub record_input: Option<std::path::PathBuf>,
    pub record_format: ichos_io::SampleFormat,
    /// Where the settings are kept between launches.
    pub state: StateFile,
    /// Start from the defaults instead of the saved settings (which are
    /// still saved on quit).
    pub fresh: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            output_device: None,
            input_device: None,
            buffer_frames: None,
            midi: true,
            midi_output: None,
            link: false,
            list_devices: false,
            record: None,
            record_input: None,
            record_format: ichos_io::SampleFormat::Float32,
            state: StateFile::Default,
            fresh: false,
        }
    }
}

impl Options {
    /// Parses command-line arguments (without the program name).
    /// Returns `Ok(None)` after printing help.
    pub fn from_args(
        args: impl IntoIterator<Item = String>,
    ) -> Result<Option<Self>, StandaloneError> {
        let mut options = Self::default();
        let mut args = args.into_iter();
        while let Some(arg) = args.next() {
            let mut value = |flag: &str| {
                args.next()
                    .ok_or_else(|| fail(format!("{flag} needs a value")))
            };
            match arg.as_str() {
                "--list-devices" => options.list_devices = true,
                "--output" => options.output_device = Some(value("--output")?),
                "--input" => options.input_device = Some(value("--input")?),
                "--buffer" => {
                    let frames = value("--buffer")?;
                    let frames = frames.parse().ok().filter(|f| (16..=8192).contains(f));
                    options.buffer_frames =
                        Some(frames.ok_or_else(|| fail("--buffer must be 16 to 8192"))?);
                }
                "--no-midi" => options.midi = false,
                "--link" => options.link = true,
                "--midi-output" => options.midi_output = Some(value("--midi-output")?),
                "--record" => options.record = Some(value("--record")?.into()),
                "--record-input" => options.record_input = Some(value("--record-input")?.into()),
                "--record-format" => {
                    options.record_format = match value("--record-format")?.as_str() {
                        "float" | "32" => ichos_io::SampleFormat::Float32,
                        "24" => ichos_io::SampleFormat::Int24,
                        "16" => ichos_io::SampleFormat::Int16,
                        other => {
                            return Err(fail(format!(
                                "--record-format {other:?}: use float, 24 or 16"
                            )));
                        }
                    }
                }
                "--state" => options.state = StateFile::At(value("--state")?.into()),
                "--fresh" => options.fresh = true,
                "--no-state" => options.state = StateFile::Off,
                "--help" | "-h" => {
                    println!("{HELP}");
                    return Ok(None);
                }
                other => return Err(fail(format!("unknown option {other:?}\n{HELP}"))),
            }
        }
        Ok(Some(options))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Option<Options>, StandaloneError> {
        Options::from_args(args.iter().map(|s| s.to_string()))
    }

    #[test]
    fn parses_flags() {
        let o = parse(&[
            "--output",
            "Speakers",
            "--buffer",
            "256",
            "--no-midi",
            "--link",
        ])
        .unwrap()
        .unwrap();
        assert_eq!(o.output_device.as_deref(), Some("Speakers"));
        assert_eq!(o.buffer_frames, Some(256));
        assert!(!o.midi);
        let o = parse(&["--record", "out.wav", "--record-format", "24"])
            .unwrap()
            .unwrap();
        assert_eq!(o.record.as_deref(), Some(std::path::Path::new("out.wav")));
        assert_eq!(o.record_format, ichos_io::SampleFormat::Int24);
        assert_eq!(parse(&[]).unwrap().unwrap(), Options::default());
        let o = parse(&["--state", "a.ichosstate", "--fresh"])
            .unwrap()
            .unwrap();
        assert_eq!(o.state, StateFile::At("a.ichosstate".into()));
        assert!(o.fresh);
        assert_eq!(
            parse(&["--no-state"]).unwrap().unwrap().state,
            StateFile::Off
        );
    }

    #[test]
    fn rejects_bad_input() {
        assert!(parse(&["--buffer", "3"]).is_err());
        assert!(parse(&["--output"]).is_err());
        assert!(parse(&["--loud"]).is_err());
        assert!(parse(&["--record-format", "8"]).is_err());
    }
}

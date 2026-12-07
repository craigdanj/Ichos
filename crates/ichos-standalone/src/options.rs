use crate::{StandaloneError, fail};

const HELP: &str = "\
Options:
  --list-devices      List audio devices and exit
  --output <name>     Audio output device (default: system default)
  --input <name>      Audio input device, for effects (default: system default)
  --buffer <frames>   Ask the device for a fixed buffer size
  --no-midi           Don't connect MIDI inputs
  --help              Show this help";

/// Settings for [`crate::run_with`]. All default to "use the system default".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Options {
    pub output_device: Option<String>,
    pub input_device: Option<String>,
    pub buffer_frames: Option<u32>,
    pub midi: bool,
    pub list_devices: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            output_device: None,
            input_device: None,
            buffer_frames: None,
            midi: true,
            list_devices: false,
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
        let o = parse(&["--output", "Speakers", "--buffer", "256", "--no-midi"])
            .unwrap()
            .unwrap();
        assert_eq!(o.output_device.as_deref(), Some("Speakers"));
        assert_eq!(o.buffer_frames, Some(256));
        assert!(!o.midi);
        assert_eq!(parse(&[]).unwrap().unwrap(), Options::default());
    }

    #[test]
    fn rejects_bad_input() {
        assert!(parse(&["--buffer", "3"]).is_err());
        assert!(parse(&["--output"]).is_err());
        assert!(parse(&["--loud"]).is_err());
    }
}

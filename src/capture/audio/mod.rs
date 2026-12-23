//! Recording sound: what the system plays, the microphone, or both. It
//! always arrives as interleaved 48 kHz stereo.

mod convert;
mod devices;
mod levels;
mod mixer;
#[cfg(unix)]
mod parec;

pub use levels::AudioLevels;

use super::Error;
use crate::config::ScytheConfig;
use crossbeam_channel::{Sender, bounded};
use std::sync::Arc;

pub const SAMPLE_RATE: u32 = 48_000;
pub const CHANNELS: u16 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    System,
    Microphone,
}

/// What to record, and how loud.
#[derive(Debug, Clone)]
pub struct AudioOptions {
    pub system: bool,
    pub microphone: bool,
    /// None for the default microphone.
    pub microphone_name: Option<String>,
    pub system_volume: f32,
    pub microphone_volume: f32,
}

impl AudioOptions {
    pub fn from_config(config: &ScytheConfig) -> Self {
        let (system, microphone) = match config.audio_mode.as_str() {
            "muted" => (false, false),
            "mic" => (false, true),
            "both" => (true, true),
            _ => (true, false),
        };
        let name = config.audio_device.trim();
        Self {
            system,
            microphone,
            microphone_name: (!name.is_empty() && name != "default").then(|| name.to_string()),
            system_volume: config.system_volume,
            microphone_volume: config.mic_volume,
        }
    }
}

/// One source being recorded. Ends when dropped.
enum Recording {
    #[cfg(unix)]
    Parec(parec::Recording),
    Device(devices::Recording),
}

impl Recording {
    fn has_ended(&self) -> bool {
        match self {
            #[cfg(unix)]
            Self::Parec(recording) => recording.has_ended(),
            Self::Device(recording) => recording.has_ended(),
        }
    }
}

/// Sound being recorded. Ends when dropped.
pub struct AudioCapture {
    recordings: Vec<Recording>,
}

impl AudioCapture {
    /// Starts recording. The samples go to `out`.
    pub fn start(options: &AudioOptions, levels: &Arc<AudioLevels>, out: Sender<Vec<f32>>) -> Result<Self, Error> {
        let start = starter();
        let record = |source, out| start(source, options, Arc::clone(levels), out);
        let recordings = match (options.system, options.microphone) {
            (false, false) => Vec::new(),
            (true, false) => vec![record(Source::System, out)?],
            (false, true) => vec![record(Source::Microphone, out)?],
            (true, true) => {
                let (system_tx, system) = bounded(100);
                let (microphone_tx, microphone) = bounded(100);
                let recordings = vec![record(Source::System, system_tx)?, record(Source::Microphone, microphone_tx)?];
                mixer::spawn(system, microphone, out);
                recordings
            }
        };
        println!(
            "Audio capture: system {}, microphone {}",
            if options.system { format!("{:.0}%", options.system_volume * 100.0) } else { "off".into() },
            if options.microphone { format!("{:.0}%", options.microphone_volume * 100.0) } else { "off".into() },
        );
        Ok(Self { recordings })
    }

    /// Whether a source ended by itself, and no more sound comes from it.
    pub fn has_ended(&self) -> bool {
        self.recordings.iter().any(Recording::has_ended)
    }
}

type Starter = fn(Source, &AudioOptions, Arc<AudioLevels>, Sender<Vec<f32>>) -> Result<Recording, Error>;

/// The way of recording that works here.
fn starter() -> Starter {
    #[cfg(unix)]
    if parec::works() {
        return start_parec;
    }
    start_device
}

#[cfg(unix)]
fn start_parec(source: Source, options: &AudioOptions, levels: Arc<AudioLevels>, out: Sender<Vec<f32>>) -> Result<Recording, Error> {
    let (device, gain) = match source {
        Source::System => (parec::SYSTEM, options.system_volume),
        Source::Microphone => (options.microphone_name.as_deref().unwrap_or(parec::DEFAULT_MICROPHONE), options.microphone_volume),
    };
    Ok(Recording::Parec(parec::start(device, source, gain, levels, out)?))
}

fn start_device(source: Source, options: &AudioOptions, levels: Arc<AudioLevels>, out: Sender<Vec<f32>>) -> Result<Recording, Error> {
    let (device, gain) = match source {
        Source::System => (devices::system()?, options.system_volume),
        Source::Microphone => (devices::microphone(options.microphone_name.as_deref())?, options.microphone_volume),
    };
    println!("Recording from {}", devices::name(&device));
    Ok(Recording::Device(devices::start(&device, source, gain, levels, out)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn test_options_follow_the_config() {
        let of = |mode: &str, device: &str| {
            let config = ScytheConfig { audio_mode: mode.into(), audio_device: device.into(), ..ScytheConfig::default() };
            let options = AudioOptions::from_config(&config);
            (options.system, options.microphone, options.microphone_name)
        };
        assert_eq!(of("system", "default"), (true, false, None));
        assert_eq!(of("mic", " "), (false, true, None));
        assert_eq!(of("both", "Yeti"), (true, true, Some("Yeti".into())));
        assert_eq!(of("muted", "default"), (false, false, None));
    }

    /// Needs a sound server, so it only runs with SCYTHE_HW_TESTS=1.
    #[test]
    fn test_sound_arrives() {
        if std::env::var("SCYTHE_HW_TESTS").is_err() {
            eprintln!("skipped: set SCYTHE_HW_TESTS=1 to run it");
            return;
        }
        for mode in ["system", "mic", "both"] {
            let config = ScytheConfig { audio_mode: mode.into(), ..ScytheConfig::default() };
            let (out, samples) = bounded(100);
            let capture = AudioCapture::start(&AudioOptions::from_config(&config), &Arc::new(AudioLevels::new()), out).unwrap();
            let arrived = samples.recv_timeout(Duration::from_secs(2));
            assert!(arrived.is_ok_and(|samples| !samples.is_empty()), "nothing arrived in mode {}", mode);
            drop(capture);
        }
    }
}

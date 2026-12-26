//! Recording sound: what the system plays, microphones, single applications
//! and devices, mixed into one or more tracks. It always arrives as
//! interleaved 48 kHz stereo.

#[cfg(target_os = "linux")]
mod apps;
mod convert;
mod devices;
mod levels;
mod list;
mod mixer;
#[cfg(unix)]
mod parec;

pub use levels::AudioLevels;
pub use list::{Device, Recordable, recordable};

use super::Error;
use crate::config::{AudioSource, ScytheConfig};
use crossbeam_channel::{Sender, TrySendError, bounded};
use std::sync::Arc;

pub const SAMPLE_RATE: u32 = 48_000;
pub const CHANNELS: u16 = 2;

/// Sound of one track.
pub struct Chunk {
    pub track: usize,
    pub samples: Vec<f32>,
}

/// Where a track's or a source's sound goes.
#[derive(Clone)]
struct Output {
    number: usize,
    to: Sender<Chunk>,
}

impl Output {
    /// Waits for room. False if nobody takes the sound any more.
    #[cfg(unix)]
    fn send(&self, samples: Vec<f32>) -> bool {
        self.to.send(Chunk { track: self.number, samples }).is_ok()
    }

    /// Drops the sound if there is no room. False if nobody takes it any more.
    fn offer(&self, samples: Vec<f32>) -> bool {
        !matches!(self.to.try_send(Chunk { track: self.number, samples }), Err(TrySendError::Disconnected(_)))
    }
}

/// Which level meter a source moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Meter {
    System,
    Microphone,
}

/// One thing to record, and how loud.
#[derive(Debug, Clone, PartialEq)]
struct Input {
    from: Origin,
    volume: f32,
    meter: Meter,
}

#[derive(Debug, Clone, PartialEq)]
enum Origin {
    System,
    /// None for the default one.
    Microphone(Option<String>),
    App(String),
    Device(String),
}

/// What to record: the sources of every track.
#[derive(Debug, Clone, PartialEq)]
pub struct AudioOptions {
    tracks: Vec<Vec<Input>>,
}

impl AudioOptions {
    pub fn from_config(config: &ScytheConfig) -> Self {
        let input = |source: &AudioSource| {
            let from = match source {
                AudioSource::System => Origin::System,
                AudioSource::Microphone => {
                    let name = config.audio_device.trim();
                    Origin::Microphone((!name.is_empty() && name != "default").then(|| name.to_string()))
                }
                AudioSource::App(name) => Origin::App(name.clone()),
                AudioSource::Device(name) => Origin::Device(name.clone()),
            };
            // Applications and outputs are part of what the system plays, so
            // muting that mutes them.
            let microphone = match &from {
                Origin::Microphone(_) => true,
                Origin::Device(name) => !name.ends_with(".monitor"),
                Origin::System | Origin::App(_) => false,
            };
            let (volume, meter) = if microphone { (config.mic_volume, Meter::Microphone) } else { (config.system_volume, Meter::System) };
            Input { from, volume, meter }
        };
        Self { tracks: config.sound_tracks().iter().map(|track| track.sources.iter().map(input).collect()).collect() }
    }
}

/// One source being recorded. Ends when dropped.
enum Recording {
    #[cfg(unix)]
    Parec(parec::Recording),
    #[cfg(target_os = "linux")]
    App(apps::Recording),
    Device(devices::Recording),
}

impl Recording {
    fn has_ended(&self) -> bool {
        match self {
            #[cfg(unix)]
            Self::Parec(recording) => recording.has_ended(),
            #[cfg(target_os = "linux")]
            Self::App(recording) => recording.has_ended(),
            Self::Device(recording) => recording.has_ended(),
        }
    }
}

/// A source, and what is needed to start it again.
struct Running {
    track: usize,
    input: Input,
    out: Output,
    /// None if it did not start.
    recording: Option<Recording>,
}

/// Sound being recorded. Ends when dropped.
pub struct AudioCapture {
    sources: Vec<Running>,
    levels: Arc<AudioLevels>,
    /// Why some of it does not record.
    problems: Vec<String>,
}

impl AudioCapture {
    /// Starts recording. The sound goes to `out`. A source that does not
    /// start leaves the others alone; see `problem`.
    pub fn start(options: &AudioOptions, levels: &Arc<AudioLevels>, out: Sender<Chunk>) -> Self {
        let mut capture = Self { sources: Vec::new(), levels: Arc::clone(levels), problems: Vec::new() };
        for (track, inputs) in options.tracks.iter().enumerate() {
            let track_out = Output { number: track, to: out.clone() };
            // One source needs no mixing.
            let mixer = (inputs.len() > 1).then(|| {
                let (to, sound) = bounded(100 * inputs.len());
                mixer::spawn(inputs.len(), sound, track_out.clone());
                to
            });
            for (number, input) in inputs.iter().enumerate() {
                let out = mixer.as_ref().map_or_else(|| track_out.clone(), |to| Output { number, to: to.clone() });
                capture.sources.push(Running { track, input: input.clone(), out, recording: None });
            }
        }
        if !capture.sources.is_empty() {
            let way = best_way();
            for source in &mut capture.sources {
                source.start(way, &capture.levels, &mut capture.problems);
            }
        }
        capture
    }

    /// Why a source does not record. None if all of them do.
    pub fn problem(&self) -> Option<String> {
        (!self.problems.is_empty()).then(|| self.problems.join("; "))
    }

    /// Whether a source ended by itself or did not start, and is worth
    /// another try.
    pub fn has_ended(&self) -> bool {
        self.sources.iter().any(Running::is_lost)
    }

    /// Starts the sources that ended, and leaves the rest running. Returns
    /// the tracks they belong to.
    pub fn revive(&mut self) -> Vec<usize> {
        self.problems.clear();
        let way = best_way();
        let mut tracks = Vec::new();
        for source in self.sources.iter_mut().filter(|source| source.is_lost()) {
            source.start(way, &self.levels, &mut self.problems);
            tracks.push(source.track);
        }
        tracks.dedup();
        tracks
    }
}

/// How sound other than that of an application is recorded.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Way {
    #[cfg(unix)]
    Parec,
    Device,
}

/// The way that works here.
fn best_way() -> Way {
    #[cfg(unix)]
    if parec::works() {
        return Way::Parec;
    }
    Way::Device
}

impl Running {
    fn is_lost(&self) -> bool {
        match &self.recording {
            Some(recording) => recording.has_ended(),
            // What stands in the way of recording an application does not go
            // away by itself.
            None => !matches!(self.input.from, Origin::App(_)),
        }
    }

    fn start(&mut self, way: Way, levels: &Arc<AudioLevels>, problems: &mut Vec<String>) {
        // A sound server that is restarting is not a reason to take the
        // devices away from it.
        #[cfg(unix)]
        let way = if matches!(self.recording, Some(Recording::Parec(_))) { Way::Parec } else { way };
        // The old one stops first, so the two do not mix.
        self.recording = None;
        let sink = Sink { volume: self.input.volume, meter: self.input.meter, levels: Arc::clone(levels), out: self.out.clone() };
        let (name, started) = match &self.input.from {
            Origin::App(name) => (name.as_str(), start_app(name, sink)),
            other => (other.name(), start_other(other, way, sink)),
        };
        match started {
            Ok(recording) => {
                println!("Recording {} at {:.0}% in track {}", name, self.input.volume * 100.0, self.track + 1);
                self.recording = Some(recording);
            }
            Err(e) => {
                eprintln!("Cannot record {}: {}", name, e);
                problems.push(format!("cannot record {}: {}", name, e));
            }
        }
    }
}

impl Origin {
    fn name(&self) -> &str {
        match self {
            Self::System => "system sound",
            Self::Microphone(name) => name.as_deref().unwrap_or("the microphone"),
            Self::App(name) | Self::Device(name) => name,
        }
    }
}

/// What a source does with its samples.
struct Sink {
    volume: f32,
    meter: Meter,
    levels: Arc<AudioLevels>,
    out: Output,
}

#[cfg(target_os = "linux")]
fn start_app(name: &str, sink: Sink) -> Result<Recording, Error> {
    if parec::server().is_some_and(|server| server == parec::Server::PulseAudio) {
        return Err("recording one application needs PipeWire, and this system uses PulseAudio".into());
    }
    Ok(Recording::App(apps::start(name, sink)))
}

#[cfg(not(target_os = "linux"))]
fn start_app(_name: &str, _sink: Sink) -> Result<Recording, Error> {
    Err("recording one application only works on Linux so far".into())
}

fn start_other(from: &Origin, way: Way, sink: Sink) -> Result<Recording, Error> {
    #[cfg(unix)]
    if way == Way::Parec {
        let device = match from {
            Origin::System => parec::SYSTEM,
            Origin::Microphone(name) => name.as_deref().unwrap_or(parec::DEFAULT_MICROPHONE),
            Origin::App(name) | Origin::Device(name) => name,
        };
        return Ok(Recording::Parec(parec::start(device, sink)?));
    }
    let _ = way;
    let device = match from {
        Origin::System => devices::system()?,
        Origin::Microphone(name) => devices::microphone(name.as_deref())?,
        Origin::App(name) | Origin::Device(name) => devices::named(name)?,
    };
    Ok(Recording::Device(devices::start(&device, sink)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::AudioTrack;
    use std::time::Duration;

    #[test]
    fn test_options_follow_the_config() {
        let of = |mode: &str, device: &str| {
            let config = ScytheConfig { audio_mode: mode.into(), audio_device: device.into(), ..ScytheConfig::default() };
            let options = AudioOptions::from_config(&config);
            assert_eq!(options.tracks.len(), 1);
            options.tracks[0].iter().map(|input| input.from.clone()).collect::<Vec<_>>()
        };
        assert_eq!(of("system", "default"), [Origin::System]);
        assert_eq!(of("mic", " "), [Origin::Microphone(None)]);
        assert_eq!(of("both", "Yeti"), [Origin::System, Origin::Microphone(Some("Yeti".into()))]);
        assert!(of("muted", "default").is_empty());
    }

    #[test]
    fn test_every_source_has_the_volume_of_its_kind() {
        let sources = [
            AudioSource::System,
            AudioSource::App("Doom".into()),
            AudioSource::Device("alsa_output.pci.monitor".into()),
            AudioSource::Microphone,
            AudioSource::Device("alsa_input.usb".into()),
        ];
        let config = ScytheConfig {
            audio_tracks: vec![AudioTrack { name: String::new(), sources: sources.into() }],
            mic_volume: 0.3,
            system_volume: 0.9,
            ..ScytheConfig::default()
        };
        let volumes: Vec<f32> = AudioOptions::from_config(&config).tracks[0].iter().map(|input| input.volume).collect();
        assert_eq!(volumes, [0.9, 0.9, 0.9, 0.3, 0.3]);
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
            let (out, sound) = bounded(100);
            let capture = AudioCapture::start(&AudioOptions::from_config(&config), &Arc::new(AudioLevels::new()), out);
            let arrived = sound.recv_timeout(Duration::from_secs(2));
            assert!(arrived.is_ok_and(|chunk| !chunk.samples.is_empty()), "nothing arrived in mode {}", mode);
            drop(capture);
        }
    }
}

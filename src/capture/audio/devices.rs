//! Recording from sound devices directly, through cpal. On Linux only used
//! without a sound server.

use super::convert::{ResampleState, convert_to_stereo_48k};
use super::levels::AudioLevels;
use super::{Error, Source};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use crossbeam_channel::Sender;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

pub(super) fn name(device: &cpal::Device) -> String {
    device.description().map(|description| description.name().to_string()).unwrap_or_else(|_| device.to_string())
}

fn inputs() -> impl Iterator<Item = cpal::Device> {
    cpal::default_host().input_devices().into_iter().flatten()
}

/// The device that records what the system plays.
pub(super) fn system() -> Result<cpal::Device, Error> {
    // Windows can record from an output.
    #[cfg(target_os = "windows")]
    let found = cpal::default_host().default_output_device();
    // Anything else here would be a microphone, and that must not end up in
    // a recording of the system's sound.
    #[cfg(not(target_os = "windows"))]
    let found = inputs().find(|device| name(device).to_lowercase().contains("monitor"));
    found.ok_or_else(|| "nothing here can record the system's sound".into())
}

/// The microphone called `wanted`, or the first one there is.
pub(super) fn microphone(wanted: Option<&str>) -> Result<cpal::Device, Error> {
    let is_microphone = |device: &cpal::Device| {
        let name = name(device).to_lowercase();
        !["discard", "null", "monitor"].iter().any(|other| name.contains(other))
    };
    wanted
        .and_then(|wanted| inputs().find(|device| name(device) == wanted))
        .or_else(|| inputs().find(is_microphone))
        .or_else(|| cpal::default_host().default_input_device())
        .ok_or_else(|| "there is no microphone".into())
}

/// A device being recorded. Ends when dropped.
pub(super) struct Recording {
    _stream: cpal::Stream,
    ended: Arc<AtomicBool>,
}

impl Recording {
    /// Whether the device went away.
    pub(super) fn has_ended(&self) -> bool {
        self.ended.load(Ordering::Relaxed)
    }
}

pub(super) fn start(device: &cpal::Device, source: Source, gain: f32, levels: Arc<AudioLevels>, out: Sender<Vec<f32>>) -> Result<Recording, Error> {
    let ended = Arc::new(AtomicBool::new(false));
    let config = device.default_input_config().or_else(|_| device.default_output_config())?;
    let stream = match config.sample_format() {
        cpal::SampleFormat::F32 => open(device, config, |sample: f32| sample, source, gain, levels, out, ended.clone())?,
        cpal::SampleFormat::I16 => open(device, config, |sample: i16| sample as f32 / 32_768.0, source, gain, levels, out, ended.clone())?,
        cpal::SampleFormat::I32 => open(device, config, |sample: i32| sample as f32 / 2_147_483_648.0, source, gain, levels, out, ended.clone())?,
        cpal::SampleFormat::U16 => open(device, config, |sample: u16| (sample as f32 - 32_768.0) / 32_768.0, source, gain, levels, out, ended.clone())?,
        other => return Err(format!("sound in {} samples is not supported", other).into()),
    };
    stream.play()?;
    Ok(Recording { _stream: stream, ended })
}

#[allow(clippy::too_many_arguments)]
fn open<T: cpal::SizedSample + 'static>(
    device: &cpal::Device,
    config: cpal::SupportedStreamConfig,
    to_f32: fn(T) -> f32,
    source: Source,
    gain: f32,
    levels: Arc<AudioLevels>,
    out: Sender<Vec<f32>>,
    ended: Arc<AtomicBool>,
) -> Result<cpal::Stream, Error> {
    let (channels, rate) = (config.channels(), config.sample_rate());
    let mut resampling = ResampleState::default();
    let stream = device.build_input_stream(
        config.into(),
        move |samples: &[T], _: &cpal::InputCallbackInfo| {
            let samples: Vec<f32> = samples.iter().map(|sample| to_f32(*sample)).collect();
            let samples = convert_to_stereo_48k(&samples, channels, rate, gain, &mut resampling);
            levels.update(source, &samples);
            let _ = out.try_send(samples);
        },
        move |e: cpal::Error| {
            eprintln!("Audio stream error: {}", e);
            if e.kind() == cpal::ErrorKind::DeviceNotAvailable {
                ended.store(true, Ordering::Relaxed);
            }
        },
        None,
    )?;
    Ok(stream)
}

//! Recording through `parec`, which works with PulseAudio and PipeWire.

use super::convert::soft_limit;
use super::levels::AudioLevels;
use super::{Error, Source};
use crossbeam_channel::Sender;
use std::io::Read;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// What the system plays.
pub(super) const SYSTEM: &str = "@DEFAULT_MONITOR@";
pub(super) const DEFAULT_MICROPHONE: &str = "@DEFAULT_SOURCE@";

/// Bytes in one pair of samples.
const PAIR: usize = 8;

/// Whether parec is installed and has a sound server to talk to.
pub(super) fn works() -> bool {
    runs("parec", "--version") && runs("pactl", "info")
}

/// Runs a program and returns whether it succeeded. The recorder waits for
/// this, so one that hangs is ended.
fn runs(program: &str, argument: &str) -> bool {
    let started = Command::new(program).arg(argument).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
    let Ok(mut child) = started else { return false };
    let deadline = Instant::now() + Duration::from_secs(1);
    while Instant::now() < deadline {
        if let Ok(Some(status)) = child.try_wait() {
            return status.success();
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    let _ = child.kill();
    let _ = child.wait();
    false
}

/// A running parec. It ends when this is dropped.
pub(super) struct Recording {
    process: Child,
    ended: Arc<AtomicBool>,
}

impl Recording {
    /// Whether parec has ended by itself, as it does with the sound server.
    pub(super) fn has_ended(&self) -> bool {
        self.ended.load(Ordering::Relaxed)
    }
}

impl Drop for Recording {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

pub(super) fn start(device: &str, source: Source, gain: f32, levels: Arc<AudioLevels>, out: Sender<Vec<f32>>) -> Result<Recording, Error> {
    let mut child = Command::new("parec")
        .args(["-d", device, "--format=float32le", "--rate=48000", "--channels=2", "--raw", "--latency-msec=20"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()?;
    let stdout = child.stdout.take();
    // From here on it is ended if anything goes wrong.
    let ended = Arc::new(AtomicBool::new(false));
    let recording = Recording { process: child, ended: ended.clone() };
    let mut stdout = stdout.ok_or("parec has no output")?;
    std::thread::spawn(move || {
        let mut pending = Vec::with_capacity(8192);
        let mut buffer = [0u8; 4096];
        while let Ok(read @ 1..) = stdout.read(&mut buffer) {
            pending.extend_from_slice(&buffer[..read]);
            let samples = take_samples(&mut pending, gain);
            if samples.is_empty() {
                continue;
            }
            levels.update(source, &samples);
            if out.send(samples).is_err() {
                break;
            }
        }
        ended.store(true, Ordering::Relaxed);
    });
    Ok(recording)
}

/// Takes the whole pairs of samples out of `bytes` and leaves the rest.
fn take_samples(bytes: &mut Vec<u8>, gain: f32) -> Vec<f32> {
    let whole = bytes.len() / PAIR * PAIR;
    bytes
        .drain(..whole)
        .as_slice()
        .chunks_exact(4)
        .map(|sample| soft_limit(f32::from_le_bytes([sample[0], sample[1], sample[2], sample[3]]) * gain))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A read can end in the middle of a sample. Losing that byte would turn
    /// everything after it into noise.
    #[test]
    fn test_samples_split_between_reads_stay_whole() {
        let sound: Vec<f32> = (0..10).map(|i| i as f32 / 20.0).collect();
        let bytes: Vec<u8> = sound.iter().flat_map(|sample| sample.to_le_bytes()).collect();
        let (mut pending, mut read) = (Vec::new(), Vec::new());
        for part in bytes.chunks(7) {
            pending.extend_from_slice(part);
            read.extend(take_samples(&mut pending, 1.0));
        }
        assert_eq!(read, sound);
        assert!(pending.is_empty());
    }
}

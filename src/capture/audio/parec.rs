//! Recording through `parec`, which works with PulseAudio and PipeWire.

use super::convert::soft_limit;
use super::{Error, Sink};
use std::io::Read;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// What the system plays.
pub(super) const SYSTEM: &str = "@DEFAULT_MONITOR@";
pub(super) const DEFAULT_MICROPHONE: &str = "@DEFAULT_SOURCE@";

/// Bytes in one pair of samples.
const PAIR: usize = 8;

/// Whether parec is installed and has a sound server to talk to.
pub(super) fn works() -> bool {
    output("parec", &["--version"]).is_some() && server().is_some()
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Server {
    PipeWire,
    PulseAudio,
}

/// The sound server that is running. None if there is none, or no way to ask.
pub(super) fn server() -> Option<Server> {
    output("pactl", &["info"]).map(|info| server_in(&info))
}

/// PipeWire answers in PulseAudio's name: "PulseAudio (on PipeWire 1.6.2)".
fn server_in(info: &str) -> Server {
    let name = info.lines().find_map(|line| line.trim().strip_prefix("Server Name:")).unwrap_or_default();
    if name.contains("PipeWire") { Server::PipeWire } else { Server::PulseAudio }
}

/// What a program prints, or None if it fails. The recorder waits for this,
/// so one that hangs is ended.
pub(super) fn output(program: &str, arguments: &[&str]) -> Option<String> {
    let mut child = Command::new(program)
        .args(arguments)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut stdout = child.stdout.take()?;
    let (done, printed) = crossbeam_channel::bounded(1);
    std::thread::spawn(move || {
        let mut text = Vec::new();
        let _ = stdout.read_to_end(&mut text);
        let _ = done.send(text);
    });
    let text = printed.recv_timeout(Duration::from_secs(1));
    if text.is_err() {
        let _ = child.kill();
    }
    let status = child.wait().ok()?;
    text.ok().filter(|_| status.success()).map(|text| String::from_utf8_lossy(&text).to_string())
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

pub(super) fn start(device: &str, sink: Sink) -> Result<Recording, Error> {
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
            let samples = take_samples(&mut pending, sink.volume);
            if samples.is_empty() {
                continue;
            }
            sink.levels.update(sink.meter, &samples);
            if !sink.out.send(samples) {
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

    #[test]
    fn test_pipewire_is_not_taken_for_pulseaudio() {
        assert_eq!(server_in("Server String: /run/user/1000/pulse/native\nServer Name: PulseAudio (on PipeWire 1.6.2)\n"), Server::PipeWire);
        assert_eq!(server_in("Server Name: pulseaudio\nServer Version: 16.1\n"), Server::PulseAudio);
    }

    #[test]
    fn test_a_program_that_hangs_is_given_up() {
        let start = std::time::Instant::now();
        assert_eq!(output("sleep", &["20"]), None);
        assert!(start.elapsed() < Duration::from_secs(5));
        assert_eq!(output("echo", &["hello"]).as_deref(), Some("hello\n"));
        assert_eq!(output("false", &[]), None);
    }
}

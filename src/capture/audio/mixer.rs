//! Adding the microphone to the system's sound.

use super::convert::soft_limit;
use crossbeam_channel::{Receiver, Sender, TrySendError, never, select};
use std::collections::VecDeque;

/// Samples handed on at once at least: 5 ms of stereo.
const MIN_CHUNK: usize = 480;
/// A source this far ahead (50 ms) goes on alone: the other is silent.
const MAX_LEAD: usize = 4800;
/// How much of it goes out at a time.
const LEAD_CHUNK: usize = 960;

#[derive(Default)]
struct Mixer {
    system: VecDeque<f32>,
    microphone: VecDeque<f32>,
}

impl Mixer {
    /// The next samples to hand on, if there are enough.
    fn mix(&mut self) -> Option<Vec<f32>> {
        // Whole left and right pairs only.
        let both = self.system.len().min(self.microphone.len()) / 2 * 2;
        if both >= MIN_CHUNK {
            let pairs = self.system.drain(..both).zip(self.microphone.drain(..both));
            return Some(pairs.map(|(system, microphone)| soft_limit(system + microphone)).collect());
        }
        let ahead = [&mut self.system, &mut self.microphone].into_iter().find(|queue| queue.len() > MAX_LEAD)?;
        Some(ahead.drain(..LEAD_CHUNK).collect())
    }
}

/// Starts mixing two sources. Ends when both have ended, or when nobody
/// takes the result.
pub(super) fn spawn(mut system: Receiver<Vec<f32>>, mut microphone: Receiver<Vec<f32>>, out: Sender<Vec<f32>>) {
    std::thread::spawn(move || {
        let mut mixer = Mixer::default();
        let mut open = 2;
        while open > 0 {
            select! {
                recv(system) -> chunk => match chunk {
                    Ok(chunk) => mixer.system.extend(chunk),
                    Err(_) => {
                        system = never();
                        open -= 1;
                    }
                },
                recv(microphone) -> chunk => match chunk {
                    Ok(chunk) => mixer.microphone.extend(chunk),
                    Err(_) => {
                        microphone = never();
                        open -= 1;
                    }
                },
            }
            while let Some(mixed) = mixer.mix() {
                if let Err(TrySendError::Disconnected(_)) = out.try_send(mixed) {
                    return;
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_two_sources_are_added_pair_by_pair() {
        let mut mixer = Mixer::default();
        mixer.system.extend([0.1, -0.1].repeat(300));
        assert!(mixer.mix().is_none(), "did not wait for the microphone");
        mixer.microphone.extend([0.2, 0.3].repeat(260));
        let mixed = mixer.mix().unwrap();
        assert_eq!(mixed.len(), 520);
        for pair in mixed.chunks(2) {
            assert!((pair[0] - 0.3).abs() < 1e-6 && (pair[1] - 0.2).abs() < 1e-6, "left and right are mixed up: {:?}", pair);
        }
        assert_eq!((mixer.system.len(), mixer.microphone.len()), (80, 0));
    }

    /// A muted microphone can stop sending altogether.
    #[test]
    fn test_one_silent_source_does_not_hold_up_the_other() {
        let mut mixer = Mixer::default();
        mixer.microphone.extend(vec![0.5; MAX_LEAD + 2]);
        assert_eq!(mixer.mix().unwrap(), vec![0.5; LEAD_CHUNK]);
        assert!(mixer.mix().is_none());
    }
}

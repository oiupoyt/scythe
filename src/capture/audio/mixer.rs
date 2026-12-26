//! Mixing the sources of a track.

use super::convert::soft_limit;
use super::{Chunk, Output};
use crossbeam_channel::Receiver;
use std::collections::VecDeque;

/// Samples handed on at once at least: 5 ms of stereo.
const MIN_CHUNK: usize = 480;
/// A source this far ahead (50 ms) goes on alone: another is silent.
const MAX_LEAD: usize = 4800;
/// How much goes out at a time then.
const LEAD_CHUNK: usize = 960;

struct Mixer {
    /// What came from each source and has not been handed on.
    queues: Vec<VecDeque<f32>>,
}

impl Mixer {
    fn new(sources: usize) -> Self {
        Self { queues: vec![VecDeque::new(); sources] }
    }

    /// The next samples to hand on, if there are enough.
    fn mix(&mut self) -> Option<Vec<f32>> {
        // Whole left and right pairs only.
        let all = self.queues.iter().map(VecDeque::len).min()? / 2 * 2;
        if all >= MIN_CHUNK {
            return Some(self.sum(all));
        }
        // Without the ones that have nothing to add.
        self.queues.iter().any(|queue| queue.len() > MAX_LEAD).then(|| self.sum(LEAD_CHUNK))
    }

    /// Takes `len` samples from every source that has as many.
    fn sum(&mut self, len: usize) -> Vec<f32> {
        let mut sum: Vec<f32> = Vec::new();
        let mut sources = 0;
        for queue in self.queues.iter_mut().filter(|queue| queue.len() >= len) {
            sources += 1;
            if sources == 1 {
                sum.extend(queue.drain(..len));
            } else {
                sum.iter_mut().zip(queue.drain(..len)).for_each(|(sum, sample)| *sum += sample);
            }
        }
        if sources > 1 {
            sum.iter_mut().for_each(|sample| *sample = soft_limit(*sample));
        }
        sum
    }
}

/// Starts mixing. The chunks' track number says which source they are from.
/// Ends when every source has, or when nobody takes the result.
pub(super) fn spawn(sources: usize, sound: Receiver<Chunk>, out: Output) {
    std::thread::spawn(move || {
        let mut mixer = Mixer::new(sources);
        for chunk in sound {
            mixer.queues[chunk.track].extend(chunk.samples);
            while let Some(mixed) = mixer.mix() {
                if !out.offer(mixed) {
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
    fn test_sources_are_added_pair_by_pair() {
        let mut mixer = Mixer::new(2);
        mixer.queues[0].extend([0.1, -0.1].repeat(300));
        assert!(mixer.mix().is_none(), "did not wait for the other source");
        mixer.queues[1].extend([0.2, 0.3].repeat(260));
        let mixed = mixer.mix().unwrap();
        assert_eq!(mixed.len(), 520);
        for pair in mixed.chunks(2) {
            assert!((pair[0] - 0.3).abs() < 1e-6 && (pair[1] - 0.2).abs() < 1e-6, "left and right are mixed up: {:?}", pair);
        }
        assert_eq!((mixer.queues[0].len(), mixer.queues[1].len()), (80, 0));
    }

    /// A muted microphone can stop sending altogether.
    #[test]
    fn test_one_silent_source_does_not_hold_up_the_other() {
        let mut mixer = Mixer::new(2);
        mixer.queues[1].extend(vec![0.5; MAX_LEAD + 2]);
        assert_eq!(mixer.mix().unwrap(), vec![0.5; LEAD_CHUNK]);
        assert!(mixer.mix().is_none());
    }

    #[test]
    fn test_the_sources_still_there_go_on_together() {
        let mut mixer = Mixer::new(3);
        mixer.queues[0].extend(vec![0.2; MAX_LEAD + 2]);
        mixer.queues[2].extend(vec![0.3; MAX_LEAD]);
        let mixed = mixer.mix().unwrap();
        assert_eq!(mixed.len(), LEAD_CHUNK);
        assert!(mixed.iter().all(|sample| (sample - 0.5).abs() < 1e-6));
    }

    #[test]
    fn test_mixing_goes_on_until_the_last_source_ends() {
        let (first, sound) = crossbeam_channel::bounded(10);
        let (to, mixed) = crossbeam_channel::bounded(10);
        spawn(2, sound, Output { number: 3, to });
        let second = first.clone();
        first.send(Chunk { track: 0, samples: vec![0.1; 480] }).unwrap();
        drop(first);
        second.send(Chunk { track: 1, samples: vec![0.1; 480] }).unwrap();
        let chunk = mixed.recv().unwrap();
        assert_eq!((chunk.track, chunk.samples.len()), (3, 480));
        drop(second);
        assert!(mixed.recv().is_err(), "the mixer never ends");
    }
}

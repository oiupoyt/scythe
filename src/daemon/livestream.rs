//! Sending the encoded video and audio to a streaming server.

use super::segment::Segment;
use crate::ipc::Reply;
use crate::muxer::{Muxer, StreamParams};
use crate::ring::Packet;
use crossbeam_channel::{Receiver, Sender, bounded};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

/// Write errors in a row after which a stream is given up.
const MAX_WRITE_ERRORS: u32 = 120;

/// A running livestream. The network side has its own thread, and its own
/// `alive` flag: a stream that is still closing must not end the next one.
pub(super) struct Livestream {
    pub(super) segment: Segment,
    packets: Sender<Packet>,
    alive: Arc<AtomicBool>,
    /// Why the connection broke, if it did.
    lost: Arc<Mutex<Option<String>>>,
}

impl Livestream {
    pub(super) fn start(url: String, params: StreamParams, start_pts: i64, reply: Option<Sender<Reply>>) -> Self {
        let (packets, queue) = bounded(120);
        let alive = Arc::new(AtomicBool::new(true));
        let lost = Arc::new(Mutex::new(None));
        let (worker_alive, worker_lost) = (Arc::clone(&alive), Arc::clone(&lost));
        let segment = Segment::new(start_pts, params.time_bases());
        // Streaming servers take one sound track.
        let params = params.with_first_track_only();
        std::thread::spawn(move || {
            *worker_lost.lock().unwrap_or_else(PoisonError::into_inner) = broadcast(&url, &params, &queue, &worker_alive, reply);
            worker_alive.store(false, Ordering::SeqCst);
        });
        Self { segment, packets, alive, lost }
    }

    /// One whose network side has ended.
    #[cfg(test)]
    pub(super) fn ended(lost: Option<&str>, time: crate::muxer::TimeBases) -> Self {
        let lost = Arc::new(Mutex::new(lost.map(str::to_string)));
        Self { segment: Segment::new(0, time), packets: bounded(1).0, alive: Arc::new(AtomicBool::new(false)), lost }
    }

    /// Queues a packet. One that does not fit is dropped: waiting for the
    /// network would stall the recorder.
    pub(super) fn send(&self, packet: Packet) {
        let _ = self.packets.try_send(packet);
    }

    pub(super) fn is_alive(&self) -> bool {
        self.alive.load(Ordering::SeqCst)
    }

    /// Why the connection broke. None if it did not, or never was: whoever
    /// asked for the stream has been told that already.
    pub(super) fn lost(&self) -> Option<String> {
        self.lost.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }
}

impl Drop for Livestream {
    fn drop(&mut self) {
        self.alive.store(false, Ordering::SeqCst);
    }
}

/// Sends until told to stop. Returns why the connection broke, if it did.
fn broadcast(url: &str, params: &StreamParams, packets: &Receiver<Packet>, alive: &AtomicBool, reply: Option<Sender<Reply>>) -> Option<String> {
    println!("Connecting to RTMP destination: {}...", mask_stream_url(url));
    let connected = Muxer::new(url, params);
    if let Some(reply) = reply {
        let _ = reply.send(connected.as_ref().map(|_| ()).map_err(|e| format!("cannot connect: {}", e)));
    }
    let mut server = match connected {
        Ok(server) => server,
        Err(e) => {
            eprintln!("Failed to connect to RTMP destination: {}", e);
            return None;
        }
    };
    println!("Connected to RTMP stream successfully.");

    let mut errors = 0;
    let mut lost = None;
    while let Ok(packet) = packets.recv() {
        if !alive.load(Ordering::Relaxed) {
            break;
        }
        let Err(e) = server.write_packet(&packet) else {
            errors = 0;
            continue;
        };
        errors += 1;
        if errors % 30 == 1 {
            eprintln!("Error writing packet to RTMP stream (errors: {}): {}", errors, e);
        }
        if errors >= MAX_WRITE_ERRORS {
            eprintln!("Too many write errors in a row on the RTMP stream; ending it.");
            lost = Some(e);
            break;
        }
    }
    let _ = server.finalize();
    println!("RTMP stream closed.");
    lost
}

/// The address without the stream key, for the log.
fn mask_stream_url(url: &str) -> String {
    if let Some((base, key)) = url.rsplit_once('/')
        && key.len() > 4 {
        let masked = format!("{}****", &key[..2]);
        return format!("{}/{}", base, masked);
    }
    url.to_string()
}

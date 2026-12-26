//! Receiving a screencast from PipeWire. The connection lives on a thread
//! of its own.

use crate::capture::{DmaBuf, Error, Frame};
use crossbeam_channel::{Receiver, RecvTimeoutError, Sender, TrySendError, bounded};
use pipewire as pw;
use pw::spa;
use spa::buffer::{ChunkFlags, DataType};
use spa::param::format::{FormatProperties, MediaSubtype, MediaType};
use spa::param::video::{VideoFormat, VideoInfoRaw};
use spa::pod::Pod;
use std::os::fd::{BorrowedFd, OwnedFd};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

/// Requests sent to the PipeWire thread, which owns the stream.
enum Control {
    Active(bool),
    Stop,
}

/// How long connecting to the screencast may take.
const CONNECT_LIMIT: Duration = Duration::from_secs(5);

/// The size of the frames once it is agreed on, or 0. Width in the upper half.
type Size = Arc<AtomicU64>;

pub struct PipeWireStream {
    frames: Receiver<Frame>,
    size: Size,
    control: pw::channel::Sender<Control>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl PipeWireStream {
    /// Connects to the screencast a portal has opened.
    pub fn new(node: u32, remote: OwnedFd) -> Result<Self, Error> {
        let (frames_tx, frames) = bounded(2);
        let (control, requests) = pw::channel::channel();
        let (connected_tx, connected) = bounded(1);
        let size = Size::default();
        let agreed = Arc::clone(&size);
        let thread = std::thread::spawn(move || {
            if let Err(e) = run(node, remote, frames_tx, agreed, requests, &connected_tx) {
                // Nobody listens any more if the error came later.
                let _ = connected_tx.try_send(Err(e.to_string()));
            }
        });
        let mut stream = Self { frames, size, control, thread: Some(thread) };
        match connected.recv_timeout(CONNECT_LIMIT) {
            Ok(Ok(())) => Ok(stream),
            Ok(Err(e)) => Err(format!("cannot connect to the screencast: {}", e).into()),
            Err(_) => {
                // Not waited for: it may never end.
                stream.thread = None;
                Err("PipeWire does not answer".into())
            }
        }
    }

    /// Pauses or resumes the screencast. Resuming first throws away the
    /// frames queued before the pause.
    pub fn set_active(&self, active: bool) {
        if active {
            while self.frames.try_recv().is_ok() {}
        }
        let _ = self.control.send(Control::Active(active));
    }

    /// Known shortly before the first frame.
    pub fn size(&self) -> Option<(u32, u32)> {
        match self.size.load(Ordering::Relaxed) {
            0 => None,
            size => Some(((size >> 32) as u32, size as u32)),
        }
    }

    pub fn receive(&self, limit: Duration) -> Result<Frame, RecvTimeoutError> {
        self.frames.recv_timeout(limit)
    }
}

impl Drop for PipeWireStream {
    /// Ends the screencast. One that is only forgotten goes on for as long as
    /// the daemon runs.
    fn drop(&mut self) {
        let _ = self.control.send(Control::Stop);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Receives frames until told to stop, or until the screencast ends.
fn run(
    node: u32,
    remote: OwnedFd,
    frames: Sender<Frame>,
    size: Size,
    requests: pw::channel::Receiver<Control>,
    connected: &Sender<Result<(), String>>,
) -> Result<(), Error> {
    pw::init();
    let mainloop = pw::main_loop::MainLoopRc::new(None)?;
    let context = pw::context::ContextRc::new(&mainloop, None)?;
    let core = context.connect_fd_rc(remote, None)?;
    let stream = pw::stream::StreamRc::new(
        core,
        "scythe-capture",
        pw::properties::properties! {
            *pw::keys::MEDIA_TYPE => "Video",
            *pw::keys::MEDIA_CATEGORY => "Capture",
            *pw::keys::MEDIA_ROLE => "Screen",
        },
    )?;

    let ended = mainloop.clone();
    let _listener = stream
        .add_local_listener_with_user_data(VideoInfoRaw::default())
        .state_changed(move |_, _, before, now| {
            use pw::stream::StreamState::{Error, Unconnected};
            match now {
                Error(e) => eprintln!("The screencast failed: {}", e),
                // PipeWire itself is gone, or the portal ended the stream.
                Unconnected if !matches!(before, Unconnected) => eprintln!("The screencast was disconnected"),
                _ => return,
            }
            ended.quit();
        })
        .param_changed(move |_, format, id, param| {
            if id == spa::param::ParamType::Format.as_raw()
                && let Some(param) = param
            {
                format_changed(format, param);
                size.store((format.size().width as u64) << 32 | format.size().height as u64, Ordering::Relaxed);
            }
        })
        .process(move |stream, format| {
            let Some(mut buffer) = stream.dequeue_buffer() else { return };
            // Copying a frame nobody has room for would be a waste.
            if frames.is_full() {
                return;
            }
            if let Some(data) = buffer.datas_mut().first_mut()
                && let Some(frame) = to_frame(data, format)
                && let Err(TrySendError::Disconnected(_)) = frames.try_send(frame)
            {
                eprintln!("Nobody takes the frames of the screencast");
            }
        })
        .register()?;

    let wanted = spa::pod::object!(
        spa::utils::SpaTypes::ObjectParamFormat,
        spa::param::ParamType::EnumFormat,
        spa::pod::property!(FormatProperties::MediaType, Id, MediaType::Video),
        spa::pod::property!(FormatProperties::MediaSubtype, Id, MediaSubtype::Raw),
        // The first is the default, the rest are the choice. `to_bgrx` has to
        // know every one of them.
        spa::pod::property!(
            FormatProperties::VideoFormat,
            Choice,
            Enum,
            Id,
            VideoFormat::BGRx,
            VideoFormat::BGRx,
            VideoFormat::BGRA,
            VideoFormat::RGBx,
            VideoFormat::RGBA,
            VideoFormat::BGR,
            VideoFormat::RGB,
            VideoFormat::xRGB_210LE,
            VideoFormat::xBGR_210LE
        ),
    );
    let wanted = spa::pod::serialize::PodSerializer::serialize(std::io::Cursor::new(Vec::new()), &spa::pod::Value::Object(wanted))
        .map_err(|e| format!("cannot describe the video format: {:?}", e))?
        .0
        .into_inner();
    let mut params = [Pod::from_bytes(&wanted).ok_or("cannot describe the video format")?];
    stream.connect(
        spa::utils::Direction::Input,
        Some(node),
        // Without the last one it would wait for ever once the portal is gone.
        pw::stream::StreamFlags::AUTOCONNECT | pw::stream::StreamFlags::MAP_BUFFERS | pw::stream::StreamFlags::DONT_RECONNECT,
        &mut params,
    )?;

    let (controlled, main) = (stream.clone(), mainloop.clone());
    let _requests = requests.attach(mainloop.loop_(), move |request| match request {
        // An inactive stream takes no buffers, so the portal stops copying
        // the screen.
        Control::Active(active) => {
            if let Err(e) = controlled.set_active(active) {
                eprintln!("Could not {} the screencast: {}", if active { "resume" } else { "pause" }, e);
            }
        }
        Control::Stop => main.quit(),
    });

    let _ = connected.send(Ok(()));
    // Returning drops the stream, core and context, which disconnects from
    // PipeWire and ends the screencast.
    mainloop.run();
    Ok(())
}

fn format_changed(format: &mut VideoInfoRaw, param: &Pod) {
    match spa::param::format_utils::parse_format(param) {
        Ok((MediaType::Video, MediaSubtype::Raw)) => {}
        _ => return,
    }
    match format.parse(param) {
        Ok(_) => println!("Wayland Stream Negotiated: {}x{}", format.size().width, format.size().height),
        Err(e) => eprintln!("Cannot read the screencast's new format: {}", e),
    }
}

/// The screen buffer PipeWire handed out, or a copy of its pixels.
fn to_frame(data: &mut spa::buffer::Data, format: &VideoInfoRaw) -> Option<Frame> {
    let (width, height) = (format.size().width, format.size().height);
    // Some compositors send a buffer without a picture when only the cursor
    // moved.
    if data.chunk().flags().contains(ChunkFlags::CORRUPTED) || (data.chunk().size() == 0 && data.type_() != DataType::DmaBuf) {
        return None;
    }
    let (stride, offset) = (data.chunk().stride() as u32, data.chunk().offset());
    // Shared memory has a file descriptor too, but no GPU can import it.
    if data.type_() == DataType::DmaBuf {
        // PipeWire closes its descriptor when the format changes, possibly
        // before the frame is encoded. This one stays open.
        let fd = unsafe { BorrowedFd::borrow_raw(data.fd()) }.try_clone_to_owned().ok()?;
        return Some(Frame::DmaBuf(DmaBuf {
            width,
            height,
            format: drm_format(format.format()),
            modifier: format.modifier(),
            fd: Arc::new(fd),
            stride,
            offset,
        }));
    }
    let pixels = data.data()?.get(offset as usize..)?;
    let len = pixels.len().min(stride as usize * height as usize);
    let (stride, pixels) = to_bgrx(format.format(), width, stride, &pixels[..len])?;
    Some(Frame::Raw { width, height, stride, data: Arc::new(pixels) })
}

/// A copy of the pixels as BGRX, and the length of its rows. None for a
/// format that was not asked for.
fn to_bgrx(format: VideoFormat, width: u32, stride: u32, pixels: &[u8]) -> Option<(u32, Vec<u8>)> {
    let ten_bits = |pixel: &[u8]| {
        let bits = u32::from_le_bytes([pixel[0], pixel[1], pixel[2], pixel[3]]);
        [(bits >> 2) as u8, (bits >> 12) as u8, (bits >> 22) as u8]
    };
    let convert = |size: usize, bgr: &dyn Fn(&[u8]) -> [u8; 3]| {
        let row = width as usize * size;
        let mut out = Vec::with_capacity(pixels.len() / stride as usize * width as usize * 4);
        for line in pixels.chunks(stride as usize).filter(|line| line.len() >= row) {
            for pixel in line[..row].chunks_exact(size) {
                let [b, g, r] = bgr(pixel);
                out.extend_from_slice(&[b, g, r, 255]);
            }
        }
        (width * 4, out)
    };
    if stride == 0 {
        return None;
    }
    Some(match format {
        VideoFormat::BGRx | VideoFormat::BGRA => (stride, pixels.to_vec()),
        VideoFormat::RGBx | VideoFormat::RGBA => convert(4, &|p| [p[2], p[1], p[0]]),
        VideoFormat::BGR => convert(3, &|p| [p[0], p[1], p[2]]),
        VideoFormat::RGB => convert(3, &|p| [p[2], p[1], p[0]]),
        VideoFormat::xRGB_210LE => convert(4, &|p| ten_bits(p)),
        VideoFormat::xBGR_210LE => convert(4, &|p| {
            let [r, g, b] = ten_bits(p);
            [b, g, r]
        }),
        _ => return None,
    })
}

/// The DRM name of a pixel format.
fn drm_format(format: VideoFormat) -> u32 {
    let name = match format {
        VideoFormat::BGRx | VideoFormat::BGRA => b"XR24",
        VideoFormat::RGBx | VideoFormat::RGBA => b"XB24",
        VideoFormat::NV12 => b"NV12",
        _ => b"AR24",
    };
    u32::from_le_bytes(*name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stream() -> (PipeWireStream, Sender<Frame>, pw::channel::Receiver<Control>) {
        let (frames_tx, frames) = bounded(2);
        let (control, requests) = pw::channel::channel();
        (PipeWireStream { frames, size: Size::default(), control, thread: None }, frames_tx, requests)
    }

    fn frame() -> Frame {
        Frame::Raw { width: 1, height: 1, stride: 4, data: Arc::new(vec![0; 4]) }
    }

    /// What reaches the PipeWire thread, as text.
    fn received(requests: pw::channel::Receiver<Control>) -> Vec<String> {
        let mainloop = pw::main_loop::MainLoopRc::new(None).unwrap();
        let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let (log, main) = (seen.clone(), mainloop.clone());
        let _requests = requests.attach(mainloop.loop_(), move |request| match request {
            Control::Active(active) => log.borrow_mut().push(format!("active {}", active)),
            Control::Stop => {
                log.borrow_mut().push("stop".to_string());
                main.quit();
            }
        });
        mainloop.run();
        seen.take()
    }

    /// Deactivating the stream is what makes the portal stop copying the
    /// screen. A stream that was replaced after a reconnect kept its loop
    /// running for the life of the daemon.
    #[test]
    fn test_pausing_and_dropping_reach_the_pipewire_thread() {
        pw::init();
        let (stream, _frames, requests) = stream();
        stream.set_active(false);
        stream.set_active(true);
        drop(stream);
        assert_eq!(received(requests), ["active false", "active true", "stop"]);
    }

    /// Frames queued before a pause would come out first after it, and open
    /// a recording on a picture from before the user pressed record.
    #[test]
    fn test_resuming_discards_frames_queued_before_the_pause() {
        pw::init();
        let (stream, frames, _requests) = stream();
        frames.send(frame()).unwrap();
        stream.set_active(false);
        stream.set_active(true);
        assert!(stream.receive(Duration::ZERO).is_err());
    }

    /// Portals that send red first gave recordings with red and blue
    /// swapped, and 24-bit ones none at all.
    #[test]
    fn test_every_format_asked_for_becomes_bgrx() {
        // One orange pixel in each of two rows, with padding after it.
        let (r, g, b) = (0xff_u8, 0x80_u8, 0x20_u8);
        let ten = |high: u8, low: u8| ((high as u32) << 22 | (g as u32) << 12 | (low as u32) << 2).to_le_bytes().to_vec();
        for (format, pixel) in [
            (VideoFormat::BGRx, vec![b, g, r, 255]),
            (VideoFormat::RGBx, vec![r, g, b, 0]),
            (VideoFormat::RGBA, vec![r, g, b, 9]),
            (VideoFormat::BGR, vec![b, g, r]),
            (VideoFormat::RGB, vec![r, g, b]),
            (VideoFormat::xRGB_210LE, ten(r, b)),
            (VideoFormat::xBGR_210LE, ten(b, r)),
        ] {
            let mut row = pixel;
            row.resize(8, 0);
            let (stride, pixels) = to_bgrx(format, 1, 8, &row.repeat(2)).unwrap();
            let second = stride as usize;
            assert_eq!(pixels[..4], [b, g, r, 255], "{:?}", format);
            assert_eq!(pixels[second..second + 4], [b, g, r, 255], "{:?}, second row", format);
        }
        assert!(to_bgrx(VideoFormat::NV12, 1, 8, &[0; 16]).is_none());
    }

    #[test]
    fn test_pixel_formats_have_their_drm_names() {
        assert_eq!(drm_format(VideoFormat::BGRx), 0x3432_5258);
        assert_eq!(drm_format(VideoFormat::RGBA), 0x3432_4258);
        assert_eq!(drm_format(VideoFormat::NV12), 0x3231_564e);
    }
}

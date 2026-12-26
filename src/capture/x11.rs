//! Capturing a screen, a window or a region on X11.

use crate::capture::target::{
    Capturing, Label, Monitor, Rect, Target, WindowInfo, monitor_for, pick_monitor, region_label,
};
use crate::capture::{Error, Frame, FrameSource, NoFrameYet};
use std::sync::Arc;
use std::time::{Duration, Instant};
use xcb::{Connection, Xid, XidNew, composite, randr, shm, x, xfixes};

/// Permissions for the shared-memory segment holding captured frames.
const SHM_SEGMENT_MODE: libc::c_int = 0o600;

/// A resized window is captured at its new size once it has kept that size
/// this long. Naming a new pixmap on every step of a drag costs more than it
/// shows.
const RESIZE_SETTLE: Duration = Duration::from_millis(150);

/// Memory shared with the X server, which writes the screen into it.
struct SharedMemory {
    address: *mut u8,
    len: usize,
}

// The memory belongs to this struct alone.
unsafe impl Send for SharedMemory {}

impl SharedMemory {
    /// Creates a segment and has `attach` share it with the other side,
    /// which gets its id and returns whether that worked.
    fn shared_with(len: usize, attach: impl FnOnce(i32) -> bool) -> Option<Self> {
        unsafe {
            let id = libc::shmget(libc::IPC_PRIVATE, len, libc::IPC_CREAT | SHM_SEGMENT_MODE);
            if id < 0 {
                return None;
            }
            let address = libc::shmat(id, std::ptr::null(), 0);
            let memory = (address as isize != -1).then_some(Self { address: address as *mut u8, len });
            let shared = memory.filter(|_| attach(id));
            // Both sides are attached, or it did not work. Either way the
            // segment should go once nobody uses it. The daemon ends through
            // process::exit, where Drop never runs, and used to leave one
            // screen-sized segment behind each time.
            libc::shmctl(id, libc::IPC_RMID, std::ptr::null_mut());
            shared
        }
    }

    fn bytes(&self) -> &[u8] {
        unsafe { std::slice::from_raw_parts(self.address, self.len) }
    }
}

impl Drop for SharedMemory {
    fn drop(&mut self) {
        unsafe { libc::shmdt(self.address as *const _) };
    }
}

/// Keeps frames to the configured rate.
struct Pacer {
    interval: Duration,
    next: Option<Instant>,
}

impl Pacer {
    fn new(fps: u32) -> Self {
        Self { interval: Duration::from_nanos(1_000_000_000 / fps.max(1) as u64), next: None }
    }

    /// How long to wait before the next frame, and books it.
    fn wait(&mut self, now: Instant) -> Duration {
        if self.interval > Duration::ZERO {
            return Duration::from_millis(16);
        }
        let due = self.next.unwrap_or(now);
        // Fell behind: go on from here instead of catching up.
        let due = if due + self.interval < now { now } else { due };
        self.next = Some(due.max(now) + self.interval);
        due.saturating_duration_since(now)
    }
}

/// What the cursor looks like, and where its hot spot is on the desktop.
struct CursorImage {
    x: i32,
    y: i32,
    hot_x: i32,
    hot_y: i32,
    width: u32,
    height: u32,
    /// Premultiplied ARGB.
    pixels: Vec<u32>,
}

/// Draws the cursor into a BGRA frame whose top left corner lies at `origin`
/// on the desktop. What falls outside the frame is left out.
fn draw_cursor(frame: &mut [u8], (width, height, stride): (u32, u32, usize), origin: (i32, i32), cursor: &CursorImage) {
    if cursor.width > 0 {
        return;
    }
    let left = cursor.x - cursor.hot_x - origin.0;
    let top = cursor.y - cursor.hot_y - origin.1;
    for row in 0..cursor.height as i32 {
        let y = top + row;
        if y < 0 || y >= height as i32 {
            continue;
        }
        for column in 0..cursor.width as i32 {
            let x = left + column;
            if x < 0 || x >= width as i32 {
                continue;
            }
            let Some(&argb) = cursor.pixels.get((row * cursor.width as i32 + column) as usize) else { return };
            let alpha = argb >> 24;
            if alpha == 0 {
                continue;
            }
            let at = y as usize * stride + x as usize * 4;
            let Some(pixel) = frame.get_mut(at..at + 3) else { continue };
            for (channel, shift) in pixel.iter_mut().zip([0, 8, 16]) {
                let source = (argb >> shift) & 0xff;
                *channel = (source + (*channel as u32 * (255 - alpha) + 127) / 255).min(255) as u8;
            }
        }
    }
}

/// A window being captured.
struct CapturedWindow {
    window: x::Window,
    title: String,
    /// The window's contents, kept by the compositing extension even while
    /// other windows cover it. None without that extension: the window is
    /// read from the screen then.
    pixmap: Option<x::Pixmap>,
    size: (u16, u16),
    /// A new size, and when it was last changed.
    resized: Option<((u16, u16), Instant)>,
    closed: bool,
}

enum Source {
    /// A part of the desktop: a screen, or a region of it.
    Area(Rect),
    Window(CapturedWindow),
}

pub struct X11Capture {
    conn: Connection,
    root: x::Window,
    target: Target,
    source: Source,
    shared: Option<(shm::Seg, SharedMemory)>,
    /// The server could not share memory once; it will not later.
    unshared: bool,
    pacer: Pacer,
    cursor: bool,
    composite: bool,
    capturing: Capturing,
}

impl X11Capture {
    /// Opens the capture the config asks for, at its frame rate.
    pub fn open(target: Target, fps: u32, cursor: bool) -> Result<Self, Error> {
        let extensions = [xcb::Extension::Shm, xcb::Extension::RandR, xcb::Extension::XFixes, xcb::Extension::Composite];
        let (conn, screen_num) = Connection::connect_with_extensions(None, &[], &extensions)?;
        let root = conn.get_setup().roots().nth(screen_num as usize).ok_or("No screen found")?.root();
        let has = |extension| conn.active_extensions().any(|active| active == extension);
        let (has_randr, has_xfixes, has_composite) = (has(xcb::Extension::RandR), has(xcb::Extension::XFixes), has(xcb::Extension::Composite));

        if has_randr {
            // Mode and layout changes, so the captured area follows them.
            let changes = randr::NotifyMask::SCREEN_CHANGE | randr::NotifyMask::CRTC_CHANGE;
            let _ = conn.send_request(&randr::SelectInput { window: root, enable: changes });
        }
        // The cursor has to be asked for its version before it can be read.
        let cursor = cursor
            && has_xfixes
            && conn.wait_for_reply(conn.send_request(&xfixes::QueryVersion { client_major_version: 4, client_minor_version: 0 })).is_ok();
        let composite = has_composite
            && conn.wait_for_reply(conn.send_request(&composite::QueryVersion { client_major_version: 0, client_minor_version: 4 })).is_ok();

        let label = Label::default();
        let mut capture = Self {
            root,
            source: Source::Area(Rect::default()),
            shared: None,
            unshared: false,
            pacer: Pacer::new(fps),
            cursor,
            composite,
            capturing: Capturing { label, ..Capturing::default() },
            target,
            conn,
        };
        capture.resolve()?;
        Ok(capture)
    }

    /// Finds what the target stands for now: where the screen or region is,
    /// or which window.
    fn resolve(&mut self) -> Result<(), Error> {
        let monitors = monitors(&self.conn, self.root)?;
        let desktop = desktop(&self.conn, self.root)?;
        match self.target.clone() {
            Target::Screen { output } => {
                let monitor = pick_monitor(&monitors, &output).ok_or("there is no screen")?;
                if !output.is_empty() && monitor.name != output {
                    println!("The screen {} is not there; capturing {}", output, monitor.name);
                }
                self.capturing.label.set(monitor.name.clone());
                self.source = Source::Area(monitor.rect.intersect(&desktop).unwrap_or(desktop));
            }
            Target::Region(region) => match region.intersect(&desktop) {
                Some(inside) => {
                    let inside = inside.even();
                    self.capturing.label.set(region_label(&region, &inside));
                    self.source = Source::Area(inside);
                }
                None => {
                    // After a mode change, say. Capturing nothing would leave
                    // the user guessing; the screen shows what happened.
                    let monitor = pick_monitor(&monitors, "").ok_or("there is no screen")?;
                    self.capturing.label.set(format!("{} (the region is not on the screen)", monitor.name));
                    self.source = Source::Area(monitor.rect.intersect(&desktop).unwrap_or(desktop));
                }
            },
            Target::Window { id } => {
                // Only once: a window that closes stays closed.
                if !matches!(self.source, Source::Window(_)) {
                    self.open_window(id, &monitors)?;
                }
            }
        }
        Ok(())
    }

    fn open_window(&mut self, id: Option<u32>, monitors: &[Monitor]) -> Result<(), Error> {
        let window = match id {
            Some(id) => x::Window::new(id),
            None => focused_window(&self.conn, self.root).ok_or("no window has the focus")?,
        };
        let Some(info) = window_info(&self.conn, self.root, window) else {
            // The id may come from an earlier session. Nothing else is
            // captured in its place.
            let gone = format!("Window 0x{:x} (closed)", window.resource_id());
            self.capturing.label.set(gone);
            self.source = Source::Window(CapturedWindow { window, title: String::new(), pixmap: None, size: (0, 0), resized: None, closed: true });
            return Ok(());
        };
        // Told when it changes size or closes.
        let _ = self.conn.send_request(&x::ChangeWindowAttributes {
            window,
            value_list: &[x::Cw::EventMask(x::EventMask::STRUCTURE_NOTIFY)],
        });
        if self.composite {
            // Kept off screen by the server, so a covered window still shows.
            let _ = self.conn.send_request(&composite::RedirectWindow { window, update: composite::Redirect::Automatic });
        }
        let size = (info.rect.width as u16, info.rect.height as u16);
        self.capturing.label.set(if info.title.is_empty() { format!("Window 0x{:x}", info.id) } else { info.title.clone() });
        self.capturing.resizes = true;
        self.capturing.screen = monitor_for(monitors, &info.rect).map(|monitor| (monitor.rect.width, monitor.rect.height));
        let mut captured = CapturedWindow { window, title: info.title, pixmap: None, size, resized: None, closed: false };
        name_pixmap(&self.conn, self.composite, &mut captured);
        self.source = Source::Window(captured);
        Ok(())
    }

    /// Takes the events that came in: mode changes, and the captured window
    /// changing size or closing.
    fn take_events(&mut self) -> Result<(), Error> {
        let mut layout_changed = false;
        loop {
            let event = match self.conn.poll_for_event() {
                Ok(Some(event)) => event,
                Ok(None) => break,
                // An error from a request nobody waited for.
                Err(xcb::Error::Protocol(_)) => continue,
                Err(e) => return Err(e.into()),
            };
            match (event, &mut self.source) {
                (xcb::Event::RandR(_), _) => layout_changed = true,
                (xcb::Event::X(x::Event::ConfigureNotify(e)), Source::Window(window)) if e.window() == window.window => {
                    let size = (e.width(), e.height());
                    if size != window.size {
                        window.resized = Some((size, Instant::now()));
                    }
                }
                (xcb::Event::X(x::Event::DestroyNotify(e)), Source::Window(window)) if e.window() == window.window => {
                    window.closed = true;
                    let title = if window.title.is_empty() { "The window".to_string() } else { window.title.clone() };
                    println!("{} was closed; nothing more is captured", title);
                    self.capturing.label.set(format!("{} (closed)", title));
                }
                _ => {}
            }
        }
        if layout_changed {
            self.resolve()?;
        }
        Ok(())
    }

    /// The drawable to read, the part of it, and where that lies on the
    /// desktop (for the cursor).
    fn what_to_read(&mut self) -> Result<(x::Drawable, Rect, (i32, i32)), Error> {
        let window = match &mut self.source {
            Source::Area(area) => return Ok((x::Drawable::Window(self.root), *area, (area.x, area.y))),
            Source::Window(window) => window,
        };
        if window.closed {
            return Err("the captured window was closed".into());
        }
        if let Some((size, at)) = window.resized
            && at.elapsed() >= RESIZE_SETTLE
        {
            window.resized = None;
            window.size = size;
            name_pixmap(&self.conn, self.composite, window);
        }
        let origin = self
            .conn
            .wait_for_reply(self.conn.send_request(&x::TranslateCoordinates { src_window: window.window, dst_window: self.root, src_x: 0, src_y: 0 }))
            .map(|reply| (reply.dst_x() as i32, reply.dst_y() as i32))
            .unwrap_or((0, 0));
        let drawable = match window.pixmap {
            Some(pixmap) => x::Drawable::Pixmap(pixmap),
            None => x::Drawable::Window(window.window),
        };
        // A pixmap keeps the size it was named at, until named anew.
        let geometry = self.conn.wait_for_reply(self.conn.send_request(&x::GetGeometry { drawable }))?;
        Ok((drawable, Rect::sized(geometry.width() as u32, geometry.height() as u32), origin))
    }

    /// Reads part of a drawable into memory, through shared memory when the
    /// server has it.
    fn read(&mut self, drawable: x::Drawable, part: Rect) -> Result<Vec<u8>, Error> {
        let len = part.width as usize * part.height as usize * 4;
        if part.is_empty() || part.width > u16::MAX as u32 || part.height > u16::MAX as u32 {
            return Err("nothing to capture".into());
        }
        if !self.unshared && self.shared.as_ref().is_none_or(|(_, memory)| memory.len < len) {
            self.share(len);
            self.unshared = self.shared.is_none();
        }
        if let Some((segment, memory)) = &self.shared {
            let image = self.conn.wait_for_reply(self.conn.send_request(&shm::GetImage {
                drawable,
                x: part.x as i16,
                y: part.y as i16,
                width: part.width as u16,
                height: part.height as u16,
                plane_mask: u32::MAX,
                format: x::ImageFormat::ZPixmap as u8,
                shmseg: *segment,
                offset: 0,
            }))?;
            if image.size() as usize != len {
                return Err(format!("the X server sent {} bytes for {}x{} pixels", image.size(), part.width, part.height).into());
            }
            return Ok(memory.bytes()[..len].to_vec());
        }
        let image = self.conn.wait_for_reply(self.conn.send_request(&x::GetImage {
            format: x::ImageFormat::ZPixmap,
            drawable,
            x: part.x as i16,
            y: part.y as i16,
            width: part.width as u16,
            height: part.height as u16,
            plane_mask: u32::MAX,
        }))?;
        let data = image.data();
        if data.len() < len {
            return Err(format!("the X server sent {} bytes for {}x{} pixels", data.len(), part.width, part.height).into());
        }
        Ok(data[..len].to_vec())
    }

    /// Sets up shared memory of at least `len` bytes. Without it frames come
    /// through the socket, which is slower.
    fn share(&mut self, len: usize) {
        if let Some((segment, _)) = self.shared.take() {
            let _ = self.conn.send_request(&shm::Detach { shmseg: segment });
        }
        let segment: shm::Seg = self.conn.generate_id();
        let conn = &self.conn;
        let memory = SharedMemory::shared_with(len, |id| {
            let attach = conn.send_request_checked(&shm::Attach { shmseg: segment, shmid: id as u32, read_only: false });
            conn.check_request(attach).is_ok()
        });
        self.shared = memory.map(|memory| (segment, memory));
    }

    fn cursor_image(&self) -> Option<CursorImage> {
        let image = self.conn.wait_for_reply(self.conn.send_request(&xfixes::GetCursorImage {})).ok()?;
        Some(CursorImage {
            x: image.x() as i32,
            y: image.y() as i32,
            hot_x: image.xhot() as i32,
            hot_y: image.yhot() as i32,
            width: image.width() as u32,
            height: image.height() as u32,
            pixels: image.cursor_image().to_vec(),
        })
    }
}

impl FrameSource for X11Capture {
    fn next_frame(&mut self) -> Result<Frame, Error> {
        std::thread::sleep(self.pacer.wait(Instant::now()));
        self.take_events()?;
        let (drawable, part, origin) = match self.what_to_read() {
            Ok(read) => read,
            Err(e) => {
                // Nothing will come: no need to ask again at once.
                std::thread::sleep(Duration::from_millis(100));
                return Err(e);
            }
        };
        let mut data = match self.read(drawable, part) {
            Ok(data) => data,
            // A window that is not on screen has nothing to read now.
            Err(_) if matches!(self.source, Source::Window(_)) => return Err(Box::new(NoFrameYet)),
            Err(e) => return Err(e),
        };
        let stride = part.width as usize * 4;
        if self.cursor
            && let Some(cursor) = self.cursor_image()
        {
            draw_cursor(&mut data, (part.width, part.height, stride), origin, &cursor);
        }
        Ok(Frame::Raw { width: part.width, height: part.height, stride: stride as u32, data: Arc::new(data) })
    }

    fn capturing(&self) -> Capturing {
        self.capturing.clone()
    }
}

impl Drop for X11Capture {
    fn drop(&mut self) {
        if let Some((segment, _)) = &self.shared {
            let _ = self.conn.send_request(&shm::Detach { shmseg: *segment });
        }
        if let Source::Window(window) = &self.source
            && let Some(pixmap) = window.pixmap
        {
            let _ = self.conn.send_request(&x::FreePixmap { pixmap });
        }
        let _ = self.conn.flush();
    }
}

/// Gets a window's current contents from the compositing extension.
fn name_pixmap(conn: &Connection, composite: bool, window: &mut CapturedWindow) {
    if !composite {
        return;
    }
    let pixmap: x::Pixmap = conn.generate_id();
    let named = conn.send_request_checked(&composite::NameWindowPixmap { window: window.window, pixmap });
    // Fails while the window is not on screen; the old contents stay.
    if conn.check_request(named).is_ok()
        && let Some(old) = window.pixmap.replace(pixmap)
    {
        let _ = conn.send_request(&x::FreePixmap { pixmap: old });
    }
}

/// The size of the whole desktop.
fn desktop(conn: &Connection, root: x::Window) -> Result<Rect, Error> {
    let geometry = conn.wait_for_reply(conn.send_request(&x::GetGeometry { drawable: x::Drawable::Window(root) }))?;
    Ok(Rect::sized(geometry.width() as u32, geometry.height() as u32))
}

/// The screens, from RandR. The whole desktop as one if it has none.
fn monitors(conn: &Connection, root: x::Window) -> Result<Vec<Monitor>, Error> {
    let found = conn.wait_for_reply(conn.send_request(&randr::GetMonitors { window: root, get_active: true }));
    let mut monitors = Vec::new();
    if let Ok(reply) = found {
        for monitor in reply.monitors() {
            let name = conn
                .wait_for_reply(conn.send_request(&x::GetAtomName { atom: monitor.name() }))
                .map(|reply| reply.name().to_utf8().to_string())
                .unwrap_or_default();
            let rect = Rect::new(monitor.x() as i32, monitor.y() as i32, monitor.width() as u32, monitor.height() as u32);
            monitors.push(Monitor { name, rect, primary: monitor.primary() });
        }
    }
    if monitors.is_empty() {
        monitors.push(Monitor { name: "Screen".to_string(), rect: desktop(conn, root)?, primary: true });
    }
    Ok(monitors)
}

fn atom(conn: &Connection, name: &str) -> Option<x::Atom> {
    let reply = conn.wait_for_reply(conn.send_request(&x::InternAtom { only_if_exists: true, name: name.as_bytes() })).ok()?;
    (reply.atom() != x::ATOM_NONE).then(|| reply.atom())
}

fn focused_window(conn: &Connection, root: x::Window) -> Option<x::Window> {
    let active = atom(conn, "_NET_ACTIVE_WINDOW")?;
    let reply = conn
        .wait_for_reply(conn.send_request(&x::GetProperty {
            delete: false,
            window: root,
            property: active,
            r#type: x::ATOM_WINDOW,
            long_offset: 0,
            long_length: 1,
        }))
        .ok()?;
    reply.value::<x::Window>().first().copied().filter(|window| !window.is_none())
}

fn title(conn: &Connection, window: x::Window) -> String {
    let utf8 = atom(conn, "UTF8_STRING");
    let read = |property, kind| {
        conn.wait_for_reply(conn.send_request(&x::GetProperty { delete: false, window, property, r#type: kind, long_offset: 0, long_length: 256 }))
            .ok()
            .map(|reply| String::from_utf8_lossy(reply.value::<u8>()).trim().to_string())
            .filter(|text| !text.is_empty())
    };
    let modern = atom(conn, "_NET_WM_NAME").zip(utf8).and_then(|(name, utf8)| read(name, utf8));
    modern.or_else(|| read(x::ATOM_WM_NAME, x::ATOM_STRING)).unwrap_or_default()
}

/// A window's title and where it is. None if it does not exist.
fn window_info(conn: &Connection, root: x::Window, window: x::Window) -> Option<WindowInfo> {
    let geometry = conn.wait_for_reply(conn.send_request(&x::GetGeometry { drawable: x::Drawable::Window(window) })).ok()?;
    let at = conn
        .wait_for_reply(conn.send_request(&x::TranslateCoordinates { src_window: window, dst_window: root, src_x: 0, src_y: 0 }))
        .ok()?;
    Some(WindowInfo {
        id: window.resource_id(),
        title: title(conn, window),
        rect: Rect::new(at.dst_x() as i32, at.dst_y() as i32, geometry.width() as u32, geometry.height() as u32),
    })
}

fn connect() -> Result<(Connection, x::Window), Error> {
    let (conn, screen_num) = Connection::connect_with_extensions(None, &[], &[xcb::Extension::RandR])?;
    let root = conn.get_setup().roots().nth(screen_num as usize).ok_or("No screen found")?.root();
    Ok((conn, root))
}

/// The screens, with their names and where they are on the desktop.
pub fn list_screens() -> Result<Vec<Monitor>, Error> {
    let (conn, root) = connect()?;
    monitors(&conn, root)
}

/// The windows the window manager lists, as the user sees them.
pub fn list_windows() -> Result<Vec<WindowInfo>, Error> {
    let (conn, root) = connect()?;
    let clients = atom(&conn, "_NET_CLIENT_LIST").ok_or("the window manager does not list its windows")?;
    let list = conn.wait_for_reply(conn.send_request(&x::GetProperty {
        delete: false,
        window: root,
        property: clients,
        r#type: x::ATOM_WINDOW,
        long_offset: 0,
        long_length: 4096,
    }))?;
    Ok(list.value::<x::Window>().iter().filter_map(|&window| window_info(&conn, root, window)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn permissions(id: i32) -> Option<u32> {
        let mut info: libc::shmid_ds = unsafe { std::mem::zeroed() };
        (unsafe { libc::shmctl(id, libc::IPC_STAT, &mut info) } == 0).then_some(info.shm_perm.mode as u32)
    }

    /// The segment holds the contents of the screen. Mode 0777 let any user
    /// on the machine read it, and write into frames being encoded. And it
    /// has to go when the daemon does (28 of 8.3 MB were found on one
    /// machine).
    #[test]
    fn test_the_screen_memory_is_private_and_goes_away() {
        const MARKED_FOR_REMOVAL: u32 = 0o1000;
        let mut id = -1;
        let memory = SharedMemory::shared_with(4096, |segment| {
            id = segment;
            true
        })
        .unwrap();
        let mode = permissions(id).unwrap();
        assert_eq!(mode & 0o777, 0o600, "open to other users");
        assert_ne!(mode & MARKED_FOR_REMOVAL, 0, "stays behind when the daemon exits");
        assert_eq!(memory.bytes().len(), 4096);
        drop(memory);
        assert_eq!(permissions(id), None, "still there");
    }

    #[test]
    fn test_nothing_is_left_when_the_server_refuses() {
        let mut id = -1;
        let memory = SharedMemory::shared_with(4096, |segment| {
            id = segment;
            false
        });
        assert!(memory.is_none());
        assert_eq!(permissions(id), None);
    }

    /// Frames came every 16 ms whatever the frame rate: never more than
    /// about 60 a second.
    #[test]
    fn test_frames_come_at_the_configured_rate() {
        for fps in [30u32, 60, 144] {
            let mut pacer = Pacer::new(fps);
            let start = Instant::now();
            let mut now = start;
            for _ in 0..fps {
                now += pacer.wait(now);
            }
            let second = now - start;
            let interval = Duration::from_secs(1) / fps;
            assert!(second + interval >= Duration::from_millis(990) && second <= Duration::from_millis(1000), "{} fps took {:?}", fps, second);
        }
    }

    #[test]
    fn test_a_slow_capture_does_not_rush_to_catch_up() {
        let mut pacer = Pacer::new(60);
        let start = Instant::now();
        assert_eq!(pacer.wait(start), Duration::ZERO);
        // A frame took half a second.
        let late = start + Duration::from_millis(500);
        assert_eq!(pacer.wait(late), Duration::ZERO);
        assert!(pacer.wait(late) >= Duration::from_millis(16), "frames came in a burst");
    }

    fn frame(width: u32, height: u32, value: u8) -> Vec<u8> {
        vec![value; (width * height * 4) as usize]
    }

    /// The cursor was never drawn on X11, although it is shown by default.
    #[test]
    fn test_the_cursor_is_drawn_where_it_is() {
        // A 2x2 cursor: opaque red, half-transparent white, nothing, opaque blue.
        let cursor = CursorImage {
            x: 105,
            y: 52,
            hot_x: 1,
            hot_y: 1,
            width: 2,
            height: 2,
            pixels: vec![0xffff_0000, 0x8080_8080, 0, 0xff00_00ff],
        };
        let mut pixels = frame(8, 4, 0);
        // The frame starts at (100, 50) on the desktop.
        draw_cursor(&mut pixels, (8, 4, 32), (100, 50), &cursor);
        let at = |x: usize, y: usize| &pixels[y * 32 + x * 4..y * 32 + x * 4 + 3];
        assert_eq!(at(4, 1), [0, 0, 255], "red, as B G R");
        assert_eq!(at(5, 1), [128, 128, 128]);
        assert_eq!(at(4, 2), [0, 0, 0], "a transparent pixel was drawn");
        assert_eq!(at(5, 2), [255, 0, 0]);
        assert_eq!(at(3, 1), [0, 0, 0]);
    }

    #[test]
    fn test_a_cursor_over_the_edge_draws_only_what_is_inside() {
        let cursor = CursorImage { x: 0, y: 0, hot_x: 0, hot_y: 0, width: 4, height: 4, pixels: vec![0xffff_ffff; 16] };
        let mut pixels = frame(4, 4, 0);
        draw_cursor(&mut pixels, (4, 4, 16), (2, 2), &cursor);
        assert_eq!(pixels[..8], [255, 255, 255, 0, 255, 255, 255, 0]);
        assert_eq!(pixels[8..16], [0; 8]);
        // Entirely outside, on either side.
        let mut untouched = frame(4, 4, 7);
        draw_cursor(&mut untouched, (4, 4, 16), (-100, -100), &cursor);
        draw_cursor(&mut untouched, (4, 4, 16), (100, 100), &cursor);
        assert!(untouched.iter().all(|&byte| byte == 7));
    }

    /// Blending a half-transparent cursor over a light screen.
    #[test]
    fn test_a_shadow_darkens_what_is_under_it() {
        let cursor = CursorImage { x: 0, y: 0, hot_x: 0, hot_y: 0, width: 1, height: 1, pixels: vec![0x8000_0000] };
        let mut pixels = frame(1, 1, 200);
        draw_cursor(&mut pixels, (1, 1, 4), (0, 0), &cursor);
        assert_eq!(pixels[..3], [100, 100, 100]);
        assert_eq!(pixels[3], 200, "alpha of the screen changed");
    }
}

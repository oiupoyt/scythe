//! The overlay as X11 windows: on an X server, and on Wayland desktops
//! without layer shell (GNOME), there through XWayland.
//!
//! The main window is override-redirect and grabs the pointer and keyboard,
//! so the window below keeps its focus and a fullscreen game does not
//! minimise itself. XWayland cannot grab while a Wayland window has the
//! focus; then the main window is a normal fullscreen window instead.

use super::canvas::{Canvas, Size};
use super::gpu::{Gpu, Platform, Target};
use super::{Part, Wake, keys};
use crate::overlay::Overlay;
use egui::{Color32, Pos2, Rect, Vec2, pos2};
use smithay_client_toolkit::reexports::calloop::channel::{Channel, Event as ChannelEvent};
use smithay_client_toolkit::reexports::calloop::generic::Generic;
use smithay_client_toolkit::reexports::calloop::timer::{TimeoutAction, Timer};
use smithay_client_toolkit::reexports::calloop::{EventLoop, Interest, LoopHandle, Mode as Trigger, PostAction, RegistrationToken};
use std::ffi::{CString, c_char, c_int, c_long, c_uint, c_ulong};
use std::os::fd::{AsFd, BorrowedFd, RawFd};
use std::ptr::{null, null_mut};
use std::rc::Rc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};
use x11_dl::{xcursor, xfixes, xinput2, xlib, xrandr, xshm};

/// Grabs are tried this often before giving up: for about a second, which
/// covers a hotkey still held down. Its key grab ends on release.
const GRAB_ATTEMPTS: u32 = 100;
const GRAB_RETRY: Duration = Duration::from_millis(10);
/// How long the overlay may stay busy while it holds the grabs. Past that,
/// SIGALRM ends the process and the X server gives the input back, so a
/// hang can never leave the session frozen.
const WATCHDOG_SECONDS: c_uint = 4;
/// The notification's distance from the top, in points, as on Wayland.
const TOAST_MARGIN: f32 = 32.0;
/// ShapeInput, from the X Shape extension.
const SHAPE_INPUT: c_int = 2;

/// Whether an X server can be reached, with libX11 loaded at run time.
pub(super) fn available() -> bool {
    std::env::var_os("DISPLAY").is_some_and(|display| !display.is_empty()) && xlib::Xlib::open().is_ok()
}

pub(super) fn run(overlay: Overlay, wakes: Channel<Wake>) -> Result<(), String> {
    let watchdog = default_signals();
    let x = Rc::new(unsafe { X::open()? });
    let argb = |id: i32| unsafe { x.visual_info(id as c_ulong) }.is_some_and(|info| info.depth == 32);
    let gpu = Rc::new(unsafe { Gpu::preferring(Platform::X11, x.display.cast(), Some(&argb))? });
    let visual = unsafe { x.visual_for(gpu.visual()) };
    let view = || Canvas::new(&gpu, crate::overlay::prepare).map(|canvas| View { canvas, window: None, stale: false, timer: None });
    let (main, toast) = (view()?, view()?);

    let mut event_loop: EventLoop<'static, Shell> = EventLoop::try_new().map_err(|e| e.to_string())?;
    let handle = event_loop.handle();
    // Events are read in settle(), which runs after every wake-up.
    let connection = XFd(unsafe { (x.xlib.XConnectionNumber)(x.display) });
    handle
        .insert_source(Generic::new(connection, Interest::READ, Trigger::Level), |_, _, shell: &mut Shell| {
            shell.busy();
            Ok(PostAction::Continue)
        })
        .map_err(|e| e.to_string())?;
    handle
        .insert_source(wakes, |event, _, shell: &mut Shell| {
            shell.busy();
            match event {
                ChannelEvent::Msg(wake) => {
                    if let Wake::Message(_, at) = &wake {
                        shell.asked_at = Some(*at);
                    }
                    shell.stop |= shell.overlay.wake(wake);
                    (shell.main.stale, shell.toast.stale) = (true, true);
                }
                ChannelEvent::Closed => shell.stop = true,
            }
        })
        .map_err(|e| e.to_string())?;

    let monitors = unsafe { x.monitors() };
    debug(format_args!(
        "x11: {}, {} visual, {}",
        if x.xwayland { "XWayland" } else { "X server" },
        if visual.argb { "32 bit" } else { "opaque" },
        if unsafe { x.composited() } { "composited" } else { "no compositor" },
    ));
    let mut shell = Shell {
        main,
        toast,
        events: handle,
        grab: Grab::default(),
        grab_due: false,
        keys: KeysDown::default(),
        cursor: egui::CursorIcon::Default,
        cursors: Vec::new(),
        monitors,
        visual,
        watchdog,
        overlay,
        asked_at: None,
        stop: false,
        gpu,
        x,
    };
    let signal = event_loop.get_signal();
    event_loop
        .run(None, &mut shell, |shell| {
            shell.settle();
            if shell.stop {
                signal.stop();
            }
        })
        .map_err(|e| format!("the connection to the X server broke: {}", e))
}

/// With SCYTHE_TIMING set, says what the X11 side found and did.
fn debug(what: std::fmt::Arguments) {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if *ON.get_or_init(|| std::env::var_os("SCYTHE_TIMING").is_some()) {
        eprintln!("{}", what);
    }
}

fn ms(since: Instant) -> f64 {
    since.elapsed().as_secs_f64() * 1000.0
}

/// With SCYTHE_DEBUG_INPUT set, says every key and button the overlay is
/// given, typed text included. For checking layouts and dead keys, and only
/// in debug builds: a stream key is typed text too.
fn input_log(what: std::fmt::Arguments) {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if cfg!(debug_assertions) && *ON.get_or_init(|| std::env::var_os("SCYTHE_DEBUG_INPUT").is_some()) {
        eprintln!("{}", what);
    }
}

/// Lets SIGTERM and SIGALRM end the process. Nothing in the overlay handles
/// them, but an ignored signal is inherited through exec, and the X server
/// only gives grabbed input back once the process is gone. Returns whether
/// SIGALRM is free to be the watchdog.
fn default_signals() -> bool {
    let mut watchdog = true;
    unsafe {
        let mut unblock: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut unblock);
        for signal in [libc::SIGTERM, libc::SIGALRM] {
            let mut old: libc::sigaction = std::mem::zeroed();
            libc::sigaction(signal, null(), &mut old);
            if old.sa_sigaction == libc::SIG_IGN {
                let mut default: libc::sigaction = std::mem::zeroed();
                default.sa_sigaction = libc::SIG_DFL;
                libc::sigaction(signal, &default, null_mut());
            } else if old.sa_sigaction != libc::SIG_DFL && signal == libc::SIGALRM {
                watchdog = false;
            }
            libc::sigaddset(&mut unblock, signal);
        }
        libc::pthread_sigmask(libc::SIG_UNBLOCK, &unblock, null_mut());
    }
    watchdog
}

/// The X connection's file descriptor, for the event loop. The display
/// outlives the loop.
struct XFd(RawFd);

impl AsFd for XFd {
    fn as_fd(&self) -> BorrowedFd<'_> {
        unsafe { BorrowedFd::borrow_raw(self.0) }
    }
}

/// How many requests the server has refused, to tell whether one went
/// through after an XSync.
static ERRORS: AtomicU32 = AtomicU32::new(0);

/// Xlib's own error handler ends the process. A request the server refuses
/// (a grab on a window just gone, a property it does not know) must not.
unsafe extern "C" fn ignore_error(_: *mut xlib::Display, event: *mut xlib::XErrorEvent) -> c_int {
    ERRORS.fetch_add(1, Ordering::Relaxed);
    if let Some(event) = unsafe { event.as_ref() } {
        debug(format_args!("x11: request {} failed with error {}", event.request_code, event.error_code));
    }
    0
}

struct Atoms {
    bypass_compositor: xlib::Atom,
    gamescope_overlay: xlib::Atom,
    wm_state: xlib::Atom,
    fullscreen: xlib::Atom,
    above: xlib::Atom,
    skip_taskbar: xlib::Atom,
    skip_pager: xlib::Atom,
    motif_hints: xlib::Atom,
    active_window: xlib::Atom,
    protocols: xlib::Atom,
    delete_window: xlib::Atom,
    name: xlib::Atom,
    utf8: xlib::Atom,
    window_type: xlib::Atom,
    notification: xlib::Atom,
    resources: xlib::Atom,
    compositor: xlib::Atom,
    supporting_wm: xlib::Atom,
    client_state: xlib::Atom,
}

/// The connection, and the libraries, all loaded at run time.
struct X {
    xlib: xlib::Xlib,
    /// With the number of its first event.
    randr: Option<(xrandr::Xrandr, c_int)>,
    fixes: Option<xfixes::Xlib>,
    themes: Option<xcursor::Xcursor>,
    /// With the extension's opcode.
    input: Option<(xinput2::XInput2, c_int)>,
    /// MIT-SHM, for copying the desktop without a compositor.
    shared: Option<xshm::Xext>,
    display: *mut xlib::Display,
    root: xlib::Window,
    screen: c_int,
    atoms: Atoms,
    xwayland: bool,
    /// Dead keys and compose sequences. Null without one.
    input_method: xlib::XIM,
}

/// The visual windows are made with: the one of the GPU's pixel format.
struct Visual {
    visual: *mut xlib::Visual,
    depth: c_int,
    /// Has an alpha channel a compositor shows.
    argb: bool,
}

impl X {
    unsafe fn open() -> Result<Self, String> {
        let xlib = xlib::Xlib::open().map_err(|e| format!("cannot load libX11: {}", e))?;
        unsafe {
            // EGL drivers may use the connection from threads of their own.
            (xlib.XInitThreads)();
            let display = (xlib.XOpenDisplay)(null());
            if display.is_null() {
                return Err("cannot reach the X server named by DISPLAY".to_string());
            }
            (xlib.XSetErrorHandler)(Some(ignore_error));
            let screen = (xlib.XDefaultScreen)(display);
            let root = (xlib.XRootWindow)(display, screen);
            let (mut opcode, mut event, mut error) = (0, 0, 0);
            let xwayland = (xlib.XQueryExtension)(display, c"XWAYLAND".as_ptr(), &mut opcode, &mut event, &mut error) != 0;

            let randr = xrandr::Xrandr::open().ok().and_then(|randr| {
                let (mut event, mut error) = (0, 0);
                if (randr.XRRQueryExtension)(display, &mut event, &mut error) == 0 {
                    return None;
                }
                // Only to know when monitors change, which is rare.
                (randr.XRRSelectInput)(display, root, xrandr::RRScreenChangeNotifyMask);
                Some((randr, event))
            });
            let fixes = xfixes::Xlib::open().ok().filter(|fixes| {
                let (mut event, mut error) = (0, 0);
                (fixes.XFixesQueryExtension)(display, &mut event, &mut error) != 0
            });
            let themes = xcursor::Xcursor::open().ok();
            let input = xinput2::XInput2::open().ok().and_then(|input| {
                let (mut opcode, mut event, mut error) = (0, 0, 0);
                if (xlib.XQueryExtension)(display, c"XInputExtension".as_ptr(), &mut opcode, &mut event, &mut error) == 0 {
                    return None;
                }
                // Device grabs are XInput 2.0; asking for 2.2 is what the
                // server answers events in.
                let (mut major, mut minor) = (2, 2);
                ((input.XIQueryVersion)(display, &mut major, &mut minor) == 0).then_some((input, opcode))
            });
            let shared = xshm::Xext::open().ok().filter(|shared| (shared.XShmQueryExtension)(display) != 0);

            // Held keys arrive as presses alone, without a release between.
            let mut supported = 0;
            (xlib.XkbSetDetectableAutoRepeat)(display, xlib::True, &mut supported);

            let names = [
                "_NET_WM_BYPASS_COMPOSITOR".to_string(),
                "GAMESCOPE_EXTERNAL_OVERLAY".to_string(),
                "_NET_WM_STATE".to_string(),
                "_NET_WM_STATE_FULLSCREEN".to_string(),
                "_NET_WM_STATE_ABOVE".to_string(),
                "_NET_WM_STATE_SKIP_TASKBAR".to_string(),
                "_NET_WM_STATE_SKIP_PAGER".to_string(),
                "_MOTIF_WM_HINTS".to_string(),
                "_NET_ACTIVE_WINDOW".to_string(),
                "WM_PROTOCOLS".to_string(),
                "WM_DELETE_WINDOW".to_string(),
                "_NET_WM_NAME".to_string(),
                "UTF8_STRING".to_string(),
                "_NET_WM_WINDOW_TYPE".to_string(),
                "_NET_WM_WINDOW_TYPE_NOTIFICATION".to_string(),
                "RESOURCE_MANAGER".to_string(),
                format!("_NET_WM_CM_S{}", screen),
                "_NET_SUPPORTING_WM_CHECK".to_string(),
                "WM_STATE".to_string(),
            ];
            let names: Vec<CString> = names.into_iter().map(|name| CString::new(name).unwrap_or_default()).collect();
            let mut pointers: Vec<*mut c_char> = names.iter().map(|name| name.as_ptr().cast_mut()).collect();
            let mut found = vec![0; names.len()];
            // One round trip for all of them.
            (xlib.XInternAtoms)(display, pointers.as_mut_ptr(), pointers.len() as c_int, xlib::False, found.as_mut_ptr());
            let atoms = Atoms {
                bypass_compositor: found[0],
                gamescope_overlay: found[1],
                wm_state: found[2],
                fullscreen: found[3],
                above: found[4],
                skip_taskbar: found[5],
                skip_pager: found[6],
                motif_hints: found[7],
                active_window: found[8],
                protocols: found[9],
                delete_window: found[10],
                name: found[11],
                utf8: found[12],
                window_type: found[13],
                notification: found[14],
                resources: found[15],
                compositor: found[16],
                supporting_wm: found[17],
                client_state: found[18],
            };
            let input_method = open_input_method(&xlib, display);
            Ok(Self { xlib, randr, fixes, themes, input, shared, display, root, screen, atoms, xwayland, input_method })
        }
    }

    unsafe fn visual_info(&self, id: c_ulong) -> Option<xlib::XVisualInfo> {
        unsafe {
            let mut template: xlib::XVisualInfo = std::mem::zeroed();
            template.visualid = id;
            let mut count = 0;
            let found = (self.xlib.XGetVisualInfo)(self.display, xlib::VisualIDMask, &mut template, &mut count);
            if found.is_null() {
                return None;
            }
            let info = (count > 0).then(|| *found);
            (self.xlib.XFree)(found.cast());
            info
        }
    }

    unsafe fn visual_for(&self, id: i32) -> Visual {
        unsafe {
            match self.visual_info(id as c_ulong) {
                Some(info) => Visual { visual: info.visual, depth: info.depth, argb: info.depth == 32 },
                // A driver that names no visual draws to the default one.
                None => Visual {
                    visual: (self.xlib.XDefaultVisual)(self.display, self.screen),
                    depth: (self.xlib.XDefaultDepth)(self.display, self.screen),
                    argb: false,
                },
            }
        }
    }

    /// Whether a compositor shows windows, and their alpha with them.
    unsafe fn composited(&self) -> bool {
        unsafe { (self.xlib.XGetSelectionOwner)(self.display, self.atoms.compositor) != 0 }
    }

    /// Where the pointer is, and the buttons and modifiers held.
    unsafe fn pointer(&self) -> (i32, i32, c_uint) {
        let (mut root, mut child) = (0, 0);
        let (mut x, mut y, mut window_x, mut window_y, mut mask) = (0, 0, 0, 0, 0);
        unsafe {
            (self.xlib.XQueryPointer)(self.display, self.root, &mut root, &mut child, &mut x, &mut y, &mut window_x, &mut window_y, &mut mask);
        }
        (x, y, mask)
    }

    /// The keys held down, one bit per keycode.
    unsafe fn keymap(&self) -> [u8; 32] {
        let mut keymap = [0u8; 32];
        unsafe { (self.xlib.XQueryKeymap)(self.display, keymap.as_mut_ptr().cast()) };
        keymap
    }

    /// Every XInput2 device: id, use, and the master it is attached to.
    unsafe fn devices(&self) -> Vec<(i32, i32, i32)> {
        let Some((input, _)) = &self.input else { return Vec::new() };
        unsafe {
            let mut count = 0;
            let list = (input.XIQueryDevice)(self.display, xinput2::XIAllDevices, &mut count);
            if list.is_null() {
                return Vec::new();
            }
            let devices = std::slice::from_raw_parts(list, count.max(0) as usize)
                .iter()
                .map(|device| (device.deviceid, device._use, device.attachment))
                .collect();
            (input.XIFreeDeviceInfo)(list);
            devices
        }
    }

    /// The first 32 bit value of a window property, of any type.
    unsafe fn property(&self, window: xlib::Window, property: xlib::Atom) -> Option<c_ulong> {
        let (mut kind, mut format, mut count, mut after) = (0, 0, 0, 0);
        let mut data: *mut u8 = null_mut();
        unsafe {
            let status = (self.xlib.XGetWindowProperty)(
                self.display,
                window,
                property,
                0,
                1,
                xlib::False,
                xlib::AnyPropertyType as xlib::Atom,
                &mut kind,
                &mut format,
                &mut count,
                &mut after,
                &mut data,
            );
            if status != 0 || data.is_null() {
                return None;
            }
            let value = (kind != 0 && format == 32 && count > 0).then(|| *(data as *const c_long) as c_ulong);
            (self.xlib.XFree)(data.cast());
            value
        }
    }

    /// Whether an X11 client window has the focus, which XWayland needs to
    /// grab.
    unsafe fn x11_focused(&self) -> bool {
        unsafe {
            let window_manager = self.property(self.root, self.atoms.supporting_wm).is_some_and(|check| check != 0);
            let active = self.property(self.root, self.atoms.active_window).unwrap_or(0);
            let active_is_client = active > 1 && self.property(active, self.atoms.client_state).is_some();
            x11_focused(window_manager, active_is_client, self.focus())
        }
    }

    /// The window with the keyboard focus, 0 for none and 1 for PointerRoot.
    unsafe fn focus(&self) -> xlib::Window {
        let (mut focus, mut revert) = (0, 0);
        unsafe { (self.xlib.XGetInputFocus)(self.display, &mut focus, &mut revert) };
        focus
    }

    /// The resources desktops publish on the root window. Read each time:
    /// Xlib's copy is from when the connection was made.
    unsafe fn resources(&self) -> String {
        let (mut kind, mut format, mut count, mut after) = (0, 0, 0, 0);
        let mut data: *mut u8 = null_mut();
        unsafe {
            let status = (self.xlib.XGetWindowProperty)(
                self.display,
                self.root,
                self.atoms.resources,
                0,
                1 << 20,
                xlib::False,
                xlib::XA_STRING,
                &mut kind,
                &mut format,
                &mut count,
                &mut after,
                &mut data,
            );
            if status != 0 || data.is_null() {
                return String::new();
            }
            let text = String::from_utf8_lossy(std::slice::from_raw_parts(data, count as usize)).into_owned();
            (self.xlib.XFree)(data.cast());
            text
        }
    }

    /// Every monitor with how long a frame lasts on it.
    unsafe fn monitors(&self) -> Vec<(Monitor, Duration)> {
        let whole = unsafe {
            let width = (self.xlib.XDisplayWidth)(self.display, self.screen);
            let height = (self.xlib.XDisplayHeight)(self.display, self.screen);
            Monitor { x: 0, y: 0, width: width.max(1) as u32, height: height.max(1) as u32, primary: true }
        };
        let fallback = vec![(whole, frame_time(0))];
        let Some((randr, _)) = &self.randr else { return fallback };
        unsafe {
            let mut count = 0;
            let list = (randr.XRRGetMonitors)(self.display, self.root, xlib::True, &mut count);
            if list.is_null() {
                return fallback;
            }
            let rates = self.rates(randr);
            let monitors: Vec<_> = std::slice::from_raw_parts(list, count.max(0) as usize)
                .iter()
                .map(|info| {
                    let monitor = Monitor {
                        x: info.x,
                        y: info.y,
                        width: info.width.max(1) as u32,
                        height: info.height.max(1) as u32,
                        primary: info.primary != 0,
                    };
                    let rate = rates.iter().find(|(x, y, _)| (*x, *y) == (info.x, info.y)).map_or(0, |(_, _, rate)| *rate);
                    (monitor, frame_time(rate))
                })
                .collect();
            (randr.XRRFreeMonitors)(list);
            if monitors.is_empty() { fallback } else { monitors }
        }
    }

    /// The refresh rate of each lit CRTC, by its top left corner.
    unsafe fn rates(&self, randr: &xrandr::Xrandr) -> Vec<(i32, i32, i32)> {
        let mut rates = Vec::new();
        unsafe {
            // The current configuration only: asking for more probes outputs,
            // which can take a long time.
            let resources = (randr.XRRGetScreenResourcesCurrent)(self.display, self.root);
            let Some(found) = resources.as_ref() else { return rates };
            let modes = std::slice::from_raw_parts(found.modes, found.nmode.max(0) as usize);
            for &crtc in std::slice::from_raw_parts(found.crtcs, found.ncrtc.max(0) as usize) {
                let info = (randr.XRRGetCrtcInfo)(self.display, resources, crtc);
                let Some(lit) = info.as_ref() else { continue };
                if let Some(mode) = modes.iter().find(|mode| lit.mode != 0 && mode.id == lit.mode) {
                    rates.push((lit.x, lit.y, mode_rate(mode.dotClock, mode.hTotal, mode.vTotal, mode.modeFlags)));
                }
                (randr.XRRFreeCrtcInfo)(info);
            }
            (randr.XRRFreeScreenResources)(resources);
        }
        rates
    }

    /// What the screen shows at `place`, for a window that cannot be
    /// transparent.
    unsafe fn capture(&self, place: Place) -> Option<egui::ColorImage> {
        let started = Instant::now();
        let (pixels, how) = match unsafe { self.capture_shared(place) } {
            Some(pixels) => (Some(pixels), "shared memory"),
            None => (unsafe { self.capture_copied(place) }, "a copy"),
        };
        debug(format_args!("x11: desktop taken through {} in {:.1} ms", how, ms(started)));
        Some(egui::ColorImage::new([place.width as usize, place.height as usize], pixels?))
    }

    /// The pixels of an image of `place`'s size, or None.
    unsafe fn read_image(image: &xlib::XImage, place: Place) -> Option<Vec<Color32>> {
        let (width, height, stride) = (image.width.max(0) as usize, image.height.max(0) as usize, image.bytes_per_line.max(0) as usize);
        if image.bits_per_pixel != 32 || image.byte_order != 0 || image.data.is_null() || (width, height) != (place.width as usize, place.height as usize) {
            return None;
        }
        let data = unsafe { std::slice::from_raw_parts(image.data as *const u8, stride * height) };
        pixels_from_ximage(data, width, height, stride, [image.red_mask, image.green_mask, image.blue_mask])
    }

    /// Through MIT-SHM: the server writes the pixels straight into memory
    /// shared with this process. Several times faster than a copy over the
    /// socket, and only possible on the same machine.
    unsafe fn capture_shared(&self, place: Place) -> Option<Vec<Color32>> {
        let shared = self.shared.as_ref()?;
        let (xlib, display) = (&self.xlib, self.display);
        unsafe {
            let visual = (xlib.XDefaultVisual)(display, self.screen);
            let depth = (xlib.XDefaultDepth)(display, self.screen) as c_uint;
            let mut segment: xshm::XShmSegmentInfo = std::mem::zeroed();
            let image = (shared.XShmCreateImage)(display, visual, depth, xlib::ZPixmap, null_mut(), &mut segment, place.width, place.height);
            if image.is_null() {
                return None;
            }
            let size = (*image).bytes_per_line.max(0) as usize * (*image).height.max(0) as usize;
            segment.shmid = libc::shmget(libc::IPC_PRIVATE, size, libc::IPC_CREAT | 0o600);
            let address = (segment.shmid >= 0).then(|| libc::shmat(segment.shmid, null(), 0)).filter(|address| *address as isize != -1);
            let mut pixels = None;
            if let Some(address) = address {
                segment.shmaddr = address.cast();
                (*image).data = address.cast();
                let errors = ERRORS.load(Ordering::Relaxed);
                (shared.XShmAttach)(display, &mut segment);
                (xlib.XSync)(display, xlib::False);
                // Freed once both sides let go, even if this process dies.
                libc::shmctl(segment.shmid, libc::IPC_RMID, null_mut());
                if ERRORS.load(Ordering::Relaxed) == errors {
                    let asked = Instant::now();
                    if (shared.XShmGetImage)(display, self.root, image, place.x, place.y, !0) != 0 {
                        let copied = ms(asked);
                        let converting = Instant::now();
                        pixels = Self::read_image(&*image, place);
                        debug(format_args!("x11: the server copied the desktop in {:.1} ms, turned into pixels in {:.1} ms", copied, ms(converting)));
                    }
                    (shared.XShmDetach)(display, &mut segment);
                    (xlib.XSync)(display, xlib::False);
                }
                libc::shmdt(address);
            }
            if segment.shmid >= 0 && address.is_none() {
                libc::shmctl(segment.shmid, libc::IPC_RMID, null_mut());
            }
            // The memory was never Xlib's to free.
            (*image).data = null_mut();
            if let Some(destroy) = (*image).funcs.destroy_image {
                destroy(image);
            }
            pixels
        }
    }

    /// Over the socket, for a server elsewhere.
    unsafe fn capture_copied(&self, place: Place) -> Option<Vec<Color32>> {
        unsafe {
            let image = (self.xlib.XGetImage)(self.display, self.root, place.x, place.y, place.width, place.height, !0, xlib::ZPixmap);
            let found = image.as_ref()?;
            let pixels = Self::read_image(found, place);
            if let Some(destroy) = found.funcs.destroy_image {
                destroy(image);
            }
            pixels
        }
    }

    unsafe fn load_cursor(&self, icon: egui::CursorIcon) -> xlib::Cursor {
        let (name, glyph) = cursor_names(icon);
        unsafe {
            if let Some(themes) = &self.themes
                && let Ok(name) = CString::new(name)
            {
                let cursor = (themes.XcursorLibraryLoadCursor)(self.display, name.as_ptr());
                if cursor != 0 {
                    return cursor;
                }
            }
            // Older themes only know the core names, which libX11 looks up in
            // the theme as well.
            (self.xlib.XCreateFontCursor)(self.display, glyph)
        }
    }

    unsafe fn set_cardinal(&self, window: xlib::Window, property: xlib::Atom, value: c_long) {
        unsafe {
            (self.xlib.XChangeProperty)(self.display, window, property, xlib::XA_CARDINAL, 32, xlib::PropModeReplace, (&value as *const c_long).cast(), 1);
        }
    }

    unsafe fn set_atoms(&self, window: xlib::Window, property: xlib::Atom, values: &[xlib::Atom]) {
        unsafe {
            (self.xlib.XChangeProperty)(
                self.display,
                window,
                property,
                xlib::XA_ATOM,
                32,
                xlib::PropModeReplace,
                values.as_ptr().cast(),
                values.len() as c_int,
            );
        }
    }

    /// Makes a window and puts it on screen.
    unsafe fn create(self: &Rc<Self>, part: Part, mode: Mode, place: Place, visual: &Visual, clear: bool) -> Window {
        let xlib = &self.xlib;
        let display = self.display;
        unsafe {
            let colormap = (xlib.XCreateColormap)(display, self.root, visual.visual, xlib::AllocNone);
            let mut attributes: xlib::XSetWindowAttributes = std::mem::zeroed();
            attributes.colormap = colormap;
            attributes.override_redirect = (mode == Mode::Over) as c_int;
            attributes.event_mask = match part {
                Part::Main => {
                    xlib::ExposureMask
                        | xlib::StructureNotifyMask
                        | xlib::FocusChangeMask
                        | xlib::KeyPressMask
                        | xlib::KeyReleaseMask
                        | xlib::ButtonPressMask
                        | xlib::ButtonReleaseMask
                        | xlib::PointerMotionMask
                        | xlib::EnterWindowMask
                        | xlib::LeaveWindowMask
                }
                Part::Toast => xlib::ExposureMask | xlib::StructureNotifyMask,
            };
            // Without a background, whatever the screen showed stays until
            // the first frame: no black flash where there is no compositor.
            let mut mask = xlib::CWColormap | xlib::CWBorderPixel | xlib::CWOverrideRedirect | xlib::CWEventMask;
            if clear {
                mask |= xlib::CWBackPixel;
            }
            let id = (xlib.XCreateWindow)(
                display,
                self.root,
                place.x,
                place.y,
                place.width,
                place.height,
                0,
                visual.depth,
                xlib::InputOutput as c_uint,
                visual.visual,
                mask,
                &mut attributes,
            );

            (xlib.XStoreName)(display, id, c"Scythe".as_ptr());
            let title = "Scythe";
            (xlib.XChangeProperty)(display, id, self.atoms.name, self.atoms.utf8, 8, xlib::PropModeReplace, title.as_ptr(), title.len() as c_int);
            let mut class = xlib::XClassHint { res_name: c"scythe".as_ptr().cast_mut(), res_class: c"Scythe".as_ptr().cast_mut() };
            (xlib.XSetClassHint)(display, id, &mut class);
            // 2: keep compositing while the overlay is up, even over a
            // fullscreen game the compositor shows directly, or the
            // transparency is lost.
            self.set_cardinal(id, self.atoms.bypass_compositor, 2);
            self.set_cardinal(id, self.atoms.gamescope_overlay, 1);

            match (part, mode) {
                (Part::Toast, _) => {
                    self.set_atoms(id, self.atoms.window_type, &[self.atoms.notification]);
                    // An empty input shape: clicks go to the window below.
                    if let Some(fixes) = &self.fixes {
                        let nothing = (fixes.XFixesCreateRegion)(display, null_mut(), 0);
                        (fixes.XFixesSetWindowShapeRegion)(display, id, SHAPE_INPUT, 0, 0, nothing);
                        (fixes.XFixesDestroyRegion)(display, nothing);
                    }
                }
                (Part::Main, Mode::Fullscreen) => {
                    let atoms = &self.atoms;
                    self.set_atoms(id, atoms.wm_state, &[atoms.fullscreen, atoms.above, atoms.skip_taskbar, atoms.skip_pager]);
                    // Flags: decorations given; decorations: none.
                    let hints: [c_long; 5] = [2, 0, 0, 0, 0];
                    (xlib.XChangeProperty)(display, id, atoms.motif_hints, atoms.motif_hints, 32, xlib::PropModeReplace, hints.as_ptr().cast(), 5);
                    let mut protocols = [atoms.delete_window];
                    (xlib.XSetWMProtocols)(display, id, protocols.as_mut_ptr(), 1);
                }
                (Part::Main, Mode::Over) => {}
            }

            let input_context = match part {
                Part::Main if !self.input_method.is_null() => {
                    let style = (xlib::XIMPreeditNothing | xlib::XIMStatusNothing) as c_long;
                    let context = (xlib.XCreateIC)(
                        self.input_method,
                        c"inputStyle".as_ptr(),
                        style,
                        c"clientWindow".as_ptr(),
                        id,
                        c"focusWindow".as_ptr(),
                        id,
                        null::<c_char>(),
                    );
                    if !context.is_null() {
                        (xlib.XSetICFocus)(context);
                    }
                    context
                }
                _ => null_mut(),
            };

            (xlib.XMapRaised)(display, id);
            (xlib.XFlush)(display);
            Window {
                target: None,
                backdrop: None,
                input_context,
                id,
                colormap,
                x: self.clone(),
                place,
                scale: 1.0,
                mode,
                frame: frame_time(0),
                focused: false,
            }
        }
    }

    /// Asks the window manager for something about a mapped window.
    unsafe fn tell_window_manager(&self, window: xlib::Window, what: xlib::Atom, data: [c_long; 5]) {
        unsafe {
            let mut event: xlib::XEvent = std::mem::zeroed();
            let message: &mut xlib::XClientMessageEvent = event.as_mut();
            message.type_ = xlib::ClientMessage;
            message.window = window;
            message.message_type = what;
            message.format = 32;
            for (index, value) in data.into_iter().enumerate() {
                message.data.set_long(index, value);
            }
            let mask = xlib::SubstructureRedirectMask | xlib::SubstructureNotifyMask;
            (self.xlib.XSendEvent)(self.display, self.root, xlib::False, mask, &mut event);
            (self.xlib.XFlush)(self.display);
        }
    }

    /// Makes a mapped window fullscreen and gives it the focus. Some window
    /// managers drop the state set before mapping.
    unsafe fn take_over(&self, window: xlib::Window) {
        let atoms = &self.atoms;
        unsafe {
            // 1: add; 2: as a pager asks, which window managers obey.
            self.tell_window_manager(window, atoms.wm_state, [1, atoms.fullscreen as c_long, atoms.above as c_long, 2, 0]);
            self.tell_window_manager(window, atoms.active_window, [2, xlib::CurrentTime as c_long, 0, 0, 0]);
        }
    }
}

impl Drop for X {
    fn drop(&mut self) {
        unsafe {
            if !self.input_method.is_null() {
                (self.xlib.XCloseIM)(self.input_method);
            }
            (self.xlib.XCloseDisplay)(self.display);
        }
    }
}

/// Opens Xlib's own input method, for dead keys and compose. Null if the
/// locale has none.
unsafe fn open_input_method(xlib: &xlib::Xlib, display: *mut xlib::Display) -> xlib::XIM {
    unsafe {
        // Rust programs start in the C locale, whose compose table has no
        // dead keys. Only character types change.
        libc::setlocale(libc::LC_CTYPE, c"".as_ptr());
        if (xlib.XSupportsLocale)() == 0 {
            return null_mut();
        }
        // No input method server: one could hold up the overlay, or open a
        // window of its own under the grab.
        (xlib.XSetLocaleModifiers)(c"@im=none".as_ptr());
        (xlib.XOpenIM)(display, null_mut(), null_mut(), null_mut())
    }
}

/// The desktop below a window that cannot be transparent.
struct Backdrop {
    pixels: Option<egui::ColorImage>,
    texture: Option<egui::TextureHandle>,
}

impl Backdrop {
    fn paint(&mut self, ui: &mut egui::Ui) {
        if let Some(pixels) = self.pixels.take() {
            self.texture = Some(ui.ctx().load_texture("desktop", pixels, egui::TextureOptions::NEAREST));
        }
        if let Some(texture) = &self.texture {
            let whole = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
            ui.painter().image(texture.id(), ui.max_rect(), whole, Color32::WHITE);
        }
    }
}

/// A window on screen. Dropping it takes it off.
struct Window {
    target: Option<Target>,
    backdrop: Option<Backdrop>,
    input_context: xlib::XIC,
    id: xlib::Window,
    colormap: xlib::Colormap,
    x: Rc<X>,
    place: Place,
    scale: f32,
    mode: Mode,
    frame: Duration,
    /// For Mode::Fullscreen: the window manager has given it the focus.
    focused: bool,
}

impl Drop for Window {
    fn drop(&mut self) {
        // The surface goes before the window it draws to.
        self.target = None;
        let (xlib, display) = (&self.x.xlib, self.x.display);
        unsafe {
            if !self.input_context.is_null() {
                (xlib.XDestroyIC)(self.input_context);
            }
            (xlib.XDestroyWindow)(display, self.id);
            (xlib.XFreeColormap)(display, self.colormap);
            (xlib.XFlush)(display);
        }
    }
}

struct View {
    canvas: Canvas,
    window: Option<Window>,
    /// Something changed that no input tells about.
    stale: bool,
    timer: Option<RegistrationToken>,
}

#[derive(Default)]
struct Grab {
    keyboard: bool,
    pointer: bool,
    attempt: u32,
    /// The next attempt, while one is due.
    timer: Option<RegistrationToken>,
    /// XInput2 slave devices held, and whether each kind is taken. A kind
    /// waits while a button or key of it is down.
    devices: Vec<i32>,
    pointers_taken: bool,
    keyboards_taken: bool,
    /// The master pointer, moved along on a real X server: its slaves are
    /// detached, so the cursor would stand still.
    master: Option<i32>,
}

impl Grab {
    fn active(&self) -> bool {
        self.keyboard || self.pointer || self.timer.is_some() || !self.devices.is_empty()
    }

    fn waits_for_devices(&self) -> bool {
        self.keyboard && self.pointer && !(self.pointers_taken && self.keyboards_taken)
    }
}

/// The fields are dropped in this order: windows, GPU, connection.
struct Shell {
    main: View,
    toast: View,
    events: LoopHandle<'static, Self>,
    grab: Grab,
    /// The main window is open and its grabs are to be taken.
    grab_due: bool,
    keys: KeysDown,
    cursor: egui::CursorIcon,
    cursors: Vec<(egui::CursorIcon, xlib::Cursor)>,
    monitors: Vec<(Monitor, Duration)>,
    visual: Visual,
    watchdog: bool,
    overlay: Overlay,
    /// When the message came that opened the window being drawn first.
    asked_at: Option<Instant>,
    stop: bool,
    gpu: Rc<Gpu>,
    x: Rc<X>,
}

impl Drop for Shell {
    fn drop(&mut self) {
        self.release();
        let (xlib, display) = (&self.x.xlib, self.x.display);
        for (_, cursor) in self.cursors.drain(..) {
            unsafe { (xlib.XFreeCursor)(display, cursor) };
        }
    }
}

impl Shell {
    fn view(&mut self, part: Part) -> &mut View {
        match part {
            Part::Main => &mut self.main,
            Part::Toast => &mut self.toast,
        }
    }

    fn part_of(&self, window: xlib::Window) -> Option<Part> {
        let is = |view: &View| view.window.as_ref().is_some_and(|open| open.id == window);
        if is(&self.main) {
            Some(Part::Main)
        } else {
            is(&self.toast).then_some(Part::Toast)
        }
    }

    /// Starts the watchdog while there is work to do and the input is held.
    fn busy(&self) {
        if self.watchdog && self.grab.active() {
            unsafe { libc::alarm(WATCHDOG_SECONDS) };
        }
    }

    /// Brings the screen in line with the overlay, once after every wake-up.
    fn settle(&mut self) {
        self.busy();
        loop {
            self.read_events();
            for part in [Part::Main, Part::Toast] {
                // Drawing can end what is drawn, so look again afterwards.
                for _ in 0..2 {
                    let wanted = self.overlay.shows(part == Part::Toast);
                    match (wanted, self.view(part).window.is_some()) {
                        (true, false) => self.open(part),
                        (false, true) => self.close(part),
                        _ => {}
                    }
                    self.draw_if_needed(part);
                }
            }
            if self.grab_due && self.main.window.is_some() {
                self.grab_due = false;
                self.grab = Grab::default();
                self.grab_or_retry();
            }
            // Drawing talks to the server, and Xlib may have read events
            // meanwhile that the socket no longer announces. This also sends
            // what is buffered.
            if unsafe { (self.x.xlib.XPending)(self.x.display) } == 0 {
                break;
            }
        }
        if self.watchdog {
            unsafe { libc::alarm(0) };
        }
    }

    fn read_events(&mut self) {
        let x = self.x.clone();
        unsafe {
            while (x.xlib.XPending)(x.display) > 0 {
                let mut event: xlib::XEvent = std::mem::zeroed();
                (x.xlib.XNextEvent)(x.display, &mut event);
                // Takes dead keys and compose sequences in.
                if (x.xlib.XFilterEvent)(&mut event, 0) != 0 {
                    continue;
                }
                self.handle(&mut event);
            }
        }
    }

    unsafe fn handle(&mut self, event: &mut xlib::XEvent) {
        let kind = event.get_type();
        let x = self.x.clone();
        if let Some((randr, first)) = &x.randr
            && kind == first + xrandr::RRScreenChangeNotify
        {
            unsafe { (randr.XRRUpdateConfiguration)(event) };
            return self.screen_changed();
        }
        let part = self.part_of(unsafe { event.any.window });
        unsafe {
            match (kind, part) {
                (xlib::MappingNotify, _) => {
                    (x.xlib.XRefreshKeyboardMapping)(&mut event.mapping);
                }
                (xlib::Expose, Some(part)) if event.expose.count == 0 => self.view(part).stale = true,
                (xlib::ConfigureNotify, Some(part)) => {
                    let configure = event.configure;
                    let view = self.view(part);
                    if let Some(window) = &mut view.window {
                        let size = (configure.width.max(1) as u32, configure.height.max(1) as u32);
                        if size != (window.place.width, window.place.height) {
                            (window.place.width, window.place.height) = size;
                            view.stale = true;
                        }
                    }
                }
                (xlib::MapNotify, Some(Part::Main)) => {
                    if let Some(window) = self.main.window.as_ref().filter(|window| window.mode == Mode::Fullscreen) {
                        x.take_over(window.id);
                    }
                }
                (xlib::FocusIn, Some(Part::Main)) => {
                    if let Some(window) = &mut self.main.window {
                        window.focused = true;
                    }
                }
                (xlib::FocusOut, Some(Part::Main)) => {
                    // A normal window that lost the focus is in the way.
                    let lost = event.focus_change.mode == xlib::NotifyNormal;
                    if lost && self.main.window.as_ref().is_some_and(|window| window.mode == Mode::Fullscreen && window.focused) {
                        self.overlay.hide();
                    }
                    self.main.canvas.set_modifiers(false, false, false);
                    self.keys = KeysDown::default();
                }
                (xlib::ClientMessage, Some(Part::Main)) => {
                    let message = event.client_message;
                    if message.message_type == x.atoms.protocols && message.data.get_long(0) as xlib::Atom == x.atoms.delete_window {
                        self.overlay.hide();
                    }
                }
                (xlib::GenericEvent, _) => self.device_event(event),
                (xlib::KeyPress | xlib::KeyRelease, Some(Part::Main)) => {
                    self.key(&mut event.key, kind == xlib::KeyPress);
                    if kind == xlib::KeyRelease && self.grab.waits_for_devices() {
                        self.take_devices();
                    }
                }
                (xlib::ButtonPress | xlib::ButtonRelease, Some(Part::Main)) => {
                    let button = event.button;
                    self.modifiers(button.state);
                    self.pointer_at(f64::from(button.x), f64::from(button.y));
                    self.button(button.button, kind == xlib::ButtonPress);
                    if kind == xlib::ButtonRelease && self.grab.waits_for_devices() {
                        self.take_devices();
                    }
                }
                (xlib::MotionNotify, Some(Part::Main)) => self.pointer_at(f64::from(event.motion.x), f64::from(event.motion.y)),
                (xlib::EnterNotify, Some(Part::Main)) => {
                    self.pointer_at(f64::from(event.crossing.x), f64::from(event.crossing.y));
                    self.show_cursor();
                }
                (xlib::LeaveNotify, Some(Part::Main)) if event.crossing.mode == xlib::NotifyNormal => {
                    self.main.canvas.push(egui::Event::PointerGone);
                }
                _ => {}
            }
        }
    }

    fn modifiers(&mut self, state: c_uint) {
        let held = |mask: c_uint| state & mask != 0;
        self.main.canvas.set_modifiers(held(xlib::ControlMask), held(xlib::Mod1Mask), held(xlib::ShiftMask));
    }

    fn pointer_at(&mut self, x: f64, y: f64) {
        let scale = self.main.window.as_ref().map_or(1.0, |window| window.scale);
        self.main.canvas.pointer_moved(Pos2::new(x as f32 / scale, y as f32 / scale));
    }

    fn button(&mut self, button: c_uint, pressed: bool) {
        let what = press(button);
        input_log(format_args!("x11: button {} {}: {:?}", button, if pressed { "down" } else { "up" }, what));
        match what {
            Some(Press::Button(which)) => self.main.canvas.pointer_button(which, pressed),
            Some(Press::Wheel(lines)) if pressed => self.main.canvas.scrolled(egui::MouseWheelUnit::Line, lines),
            _ => {}
        }
    }

    /// An XInput2 event from a grabbed slave device: read like the core
    /// event it stands for.
    unsafe fn device_event(&mut self, event: &mut xlib::XEvent) {
        let x = self.x.clone();
        let Some((_, opcode)) = &x.input else { return };
        let cookie: &mut xlib::XGenericEventCookie = event.as_mut();
        if cookie.extension != *opcode || unsafe { (x.xlib.XGetEventData)(x.display, cookie) } == 0 {
            return;
        }
        let kind = cookie.evtype;
        let device = unsafe { std::ptr::read(cookie.data as *const xinput2::XIDeviceEvent) };
        unsafe { (x.xlib.XFreeEventData)(x.display, cookie) };
        let Some(window) = self.main.window.as_ref().filter(|window| window.id == device.event) else { return };
        let window = window.id;
        let state = xi_state(device.mods.effective, device.group.effective);
        match kind {
            xinput2::XI_Motion => {
                self.pointer_at(device.event_x, device.event_y);
                // XWayland's cursor is the compositor's, and follows anyway.
                if let Some(master) = self.grab.master.filter(|_| !x.xwayland)
                    && let Some((input, _)) = &x.input
                {
                    unsafe { (input.XIWarpPointer)(x.display, master, 0, x.root, 0.0, 0.0, 0, 0, device.root_x, device.root_y) };
                }
            }
            xinput2::XI_ButtonPress | xinput2::XI_ButtonRelease => {
                self.modifiers(state);
                self.pointer_at(device.event_x, device.event_y);
                self.button(device.detail as c_uint, kind == xinput2::XI_ButtonPress);
            }
            xinput2::XI_KeyPress | xinput2::XI_KeyRelease => {
                let mut core: xlib::XEvent = unsafe { std::mem::zeroed() };
                let key: &mut xlib::XKeyEvent = core.as_mut();
                key.type_ = if kind == xinput2::XI_KeyPress { xlib::KeyPress } else { xlib::KeyRelease };
                key.serial = device.serial;
                key.display = x.display;
                key.window = window;
                key.root = device.root;
                key.time = device.time;
                key.x = device.event_x as c_int;
                key.y = device.event_y as c_int;
                key.x_root = device.root_x as c_int;
                key.y_root = device.root_y as c_int;
                key.state = state;
                key.keycode = device.detail as c_uint;
                key.same_screen = xlib::True;
                // Dead keys and compose, as for core events.
                if unsafe { (x.xlib.XFilterEvent)(&mut core, 0) } != 0 {
                    return;
                }
                unsafe { self.key(&mut core.key, kind == xinput2::XI_KeyPress) };
            }
            _ => {}
        }
    }

    unsafe fn key(&mut self, event: &mut xlib::XKeyEvent, pressed: bool) {
        self.modifiers(event.state);
        let x = self.x.clone();
        let input_context = self.main.window.as_ref().map_or(null_mut(), |window| window.input_context);
        let mut buffer = [0u8; 64];
        let mut symbol: xlib::KeySym = 0;
        let mut text = None;
        unsafe {
            if pressed && !input_context.is_null() {
                let mut status = 0;
                let length =
                    (x.xlib.Xutf8LookupString)(input_context, event, buffer.as_mut_ptr().cast(), buffer.len() as c_int, &mut symbol, &mut status);
                if matches!(status, xlib::XLookupChars | xlib::XLookupBoth) && length > 0 {
                    text = std::str::from_utf8(&buffer[..length as usize]).ok().map(str::to_owned);
                }
            } else {
                let length = (x.xlib.XLookupString)(event, buffer.as_mut_ptr().cast(), buffer.len() as c_int, &mut symbol, null_mut());
                if pressed && length > 0 {
                    // Latin-1 without an input method.
                    text = Some(buffer[..length as usize].iter().map(|&byte| byte as char).collect());
                }
            }
        }
        let code = event.keycode as u8;
        // A layout without Latin letters: shortcuts use the key's letter in
        // the first group that has one, as desktop toolkits do.
        let key = keys::from_symbol(symbol as u32).or_else(|| {
            (0..4).find_map(|group| keys::from_symbol(unsafe { (x.xlib.XkbKeycodeToKeysym)(x.display, code, group, 0) } as u32))
        });
        let repeat = if pressed {
            self.keys.press(code)
        } else {
            self.keys.release(code);
            false
        };
        input_log(format_args!(
            "x11: key {} {}{}: {:?} {:?}",
            code,
            if pressed { "down" } else { "up" },
            if repeat { ", repeat" } else { "" },
            key,
            text
        ));
        keys::deliver(&mut self.main.canvas, key, text.as_deref(), pressed, repeat);
    }

    fn screen_changed(&mut self) {
        self.monitors = unsafe { self.x.monitors() };
        let monitors: Vec<Monitor> = self.monitors.iter().map(|(monitor, _)| *monitor).collect();
        for part in [Part::Main, Part::Toast] {
            let x = self.x.clone();
            let view = self.view(part);
            let Some(window) = &mut view.window else { continue };
            if window.mode == Mode::Fullscreen {
                // The window manager moves its own windows.
                continue;
            }
            let place = window.place;
            let centre = (place.x + place.width as i32 / 2, place.y + place.height as i32 / 2);
            let Some(monitor) = pick_monitor(&monitors, centre) else { continue };
            let new = match part {
                Part::Main => Place::from(monitor),
                Part::Toast => toast_place(monitor, window.scale),
            };
            if new != place {
                unsafe { (x.xlib.XMoveResizeWindow)(x.display, window.id, new.x, new.y, new.width, new.height) };
                window.place = new;
                view.stale = true;
            }
        }
    }

    fn open(&mut self, part: Part) {
        let started = Instant::now();
        let x = self.x.clone();
        let monitors: Vec<Monitor> = self.monitors.iter().map(|(monitor, _)| *monitor).collect();
        let (pointer_x, pointer_y, _) = unsafe { x.pointer() };
        let Some(monitor) = pick_monitor(&monitors, (pointer_x, pointer_y)) else { return };
        let frame = self.monitors.iter().find(|(found, _)| *found == monitor).map_or(frame_time(0), |(_, frame)| *frame);
        let scale = xft_scale(&unsafe { x.resources() });
        let mode = mode_for(part, x.xwayland, unsafe { x.x11_focused() });
        let place = match part {
            Part::Main => Place::from(monitor),
            Part::Toast => toast_place(monitor, scale),
        };
        let composited = unsafe { x.composited() };
        let asked = ms(started);
        // Taken before the window is there, or it would show itself.
        let backdrop = needs_backdrop(self.visual.argb, composited)
            .then(|| unsafe { x.capture(place) })
            .flatten()
            .map(|pixels| Backdrop { pixels: Some(pixels), texture: None });
        let mut window = unsafe { x.create(part, mode, place, &self.visual, composited) };
        (window.scale, window.frame, window.backdrop) = (scale, frame, backdrop);
        debug(format_args!(
            "x11: {:?} window {:#x}, {:?}, {:?}, {} pixels per point; {:.1} ms asking, {:.1} ms in all",
            part,
            window.id,
            mode,
            place,
            scale,
            asked,
            ms(started)
        ));

        let view = self.view(part);
        view.canvas.clear_input();
        view.stale = true;
        view.window = Some(window);
        if part == Part::Main {
            self.keys = KeysDown::default();
            self.cursor = egui::CursorIcon::Default;
            self.show_cursor();
            // The grabs take several round trips; they follow the first frame.
            self.grab_due = mode == Mode::Over;
        }
    }

    fn close(&mut self, part: Part) {
        if part == Part::Main {
            self.grab_due = false;
            // Before the window goes: XWayland can die destroying a window
            // that still holds a grab.
            self.release();
        }
        let events = self.events.clone();
        let view = self.view(part);
        view.window = None;
        view.stale = false;
        if let Some(timer) = view.timer.take() {
            events.remove(timer);
        }
        crate::overlay::return_memory();
    }

    fn try_grab(&mut self) -> GrabStep {
        let Some(window) = self.main.window.as_ref().filter(|window| window.mode == Mode::Over) else { return GrabStep::GiveUp };
        let (xlib, display, id) = (&self.x.xlib, self.x.display, window.id);
        let mut statuses = [xlib::GrabSuccess; 2];
        unsafe {
            if !self.grab.keyboard {
                statuses[0] = (xlib.XGrabKeyboard)(display, id, xlib::True, xlib::GrabModeAsync, xlib::GrabModeAsync, xlib::CurrentTime);
                self.grab.keyboard = statuses[0] == xlib::GrabSuccess;
            }
            if !self.grab.pointer {
                let events = xlib::ButtonPressMask | xlib::ButtonReleaseMask | xlib::PointerMotionMask | xlib::EnterWindowMask | xlib::LeaveWindowMask;
                // Confined to the window: the overlay is on one monitor.
                statuses[1] =
                    (xlib.XGrabPointer)(display, id, xlib::True, events as c_uint, xlib::GrabModeAsync, xlib::GrabModeAsync, id, 0, xlib::CurrentTime);
                self.grab.pointer = statuses[1] == xlib::GrabSuccess;
            }
        }
        let step = grab_step(self.grab.attempt, statuses);
        self.grab.attempt += 1;
        step
    }

    fn grab_or_retry(&mut self) {
        match self.try_grab() {
            GrabStep::Held => self.take_devices(),
            GrabStep::GiveUp => self.give_up(),
            GrabStep::Retry => {
                let again = |_: Instant, _: &mut (), shell: &mut Shell| {
                    shell.busy();
                    match shell.try_grab() {
                        GrabStep::Retry => TimeoutAction::ToDuration(GRAB_RETRY),
                        step => {
                            shell.grab.timer = None;
                            match step {
                                GrabStep::GiveUp => shell.give_up(),
                                _ => shell.take_devices(),
                            }
                            TimeoutAction::Drop
                        }
                    }
                };
                self.grab.timer = self.events.insert_source(Timer::from_duration(GRAB_RETRY), again).ok();
            }
        }
    }

    /// Grabs the slave pointers and keyboards once no button and no key is
    /// down. Games that read XInput2 raw events from the master devices,
    /// which the core grabs do not stop, then get nothing either.
    fn take_devices(&mut self) {
        let x = self.x.clone();
        let Some((input, _)) = &x.input else { return };
        let Some(window) = self.main.window.as_ref().filter(|window| window.mode == Mode::Over) else { return };
        let id = window.id;
        let devices = unsafe { x.devices() };
        let uses: Vec<(i32, i32)> = devices.iter().map(|(device, used, _)| (*device, *used)).collect();
        let (pointers, keyboards) = slaves(&uses);
        let mut wanted = Vec::new();
        if !self.grab.pointers_taken && buttons_up(unsafe { x.pointer() }.2) {
            self.grab.pointers_taken = true;
            self.grab.master = devices.iter().find(|(device, _, _)| pointers.contains(device)).map(|(_, _, master)| *master);
            wanted.extend(pointers);
        }
        if !self.grab.keyboards_taken && keys_up(&unsafe { x.keymap() }) {
            self.grab.keyboards_taken = true;
            wanted.extend(keyboards);
        }
        let events = [xinput2::XI_KeyPress, xinput2::XI_KeyRelease, xinput2::XI_ButtonPress, xinput2::XI_ButtonRelease, xinput2::XI_Motion];
        for device in wanted {
            let mut mask = xi_mask(&events);
            let mut selection = xinput2::XIEventMask { deviceid: device, mask_len: mask.len() as c_int, mask: mask.as_mut_ptr() };
            let async_mode = xinput2::XIGrabModeAsync;
            let status = unsafe {
                (input.XIGrabDevice)(x.display, device, id, xlib::CurrentTime, 0, async_mode, async_mode, xlib::False, &mut selection)
            };
            if status == xlib::GrabSuccess {
                self.grab.devices.push(device);
            }
        }
        debug(format_args!(
            "x11: devices held {:?}{}{}",
            self.grab.devices,
            if self.grab.pointers_taken { "" } else { ", pointers once the buttons are up" },
            if self.grab.keyboards_taken { "" } else { ", keyboards once the keys are up" },
        ));
    }

    fn give_up(&mut self) {
        eprintln!("The overlay is not shown: another program holds the keyboard or the mouse.");
        self.overlay.hide();
    }

    /// Gives the keyboard and the pointer back.
    fn release(&mut self) {
        if let Some(timer) = self.grab.timer.take() {
            self.events.remove(timer);
        }
        if let Some((input, _)) = &self.x.input {
            for device in self.grab.devices.drain(..) {
                unsafe { (input.XIUngrabDevice)(self.x.display, device, xlib::CurrentTime) };
            }
        }
        // Ungrabbing what is not grabbed does nothing, so always ask.
        unsafe {
            (self.x.xlib.XUngrabKeyboard)(self.x.display, xlib::CurrentTime);
            (self.x.xlib.XUngrabPointer)(self.x.display, xlib::CurrentTime);
            (self.x.xlib.XFlush)(self.x.display);
        }
        self.grab = Grab::default();
        if self.watchdog {
            unsafe { libc::alarm(0) };
        }
    }

    fn show_cursor(&mut self) {
        let Some(window) = &self.main.window else { return };
        let (x, icon, id) = (self.x.clone(), self.cursor, window.id);
        let cursor = match self.cursors.iter().find(|(shape, _)| *shape == icon) {
            Some((_, cursor)) => *cursor,
            None => {
                let cursor = unsafe { x.load_cursor(icon) };
                self.cursors.push((icon, cursor));
                cursor
            }
        };
        unsafe {
            (x.xlib.XDefineCursor)(x.display, id, cursor);
            (x.xlib.XFlush)(x.display);
        }
    }

    fn draw_if_needed(&mut self, part: Part) {
        let view = self.view(part);
        if view.window.is_some()
            && (view.stale || view.canvas.has_input())
            && let Err(e) = self.draw(part)
        {
            eprintln!("The overlay cannot be drawn: {}", e);
            self.overlay.hide();
        }
    }

    fn draw(&mut self, part: Part) -> Result<(), String> {
        let (view, overlay) = match part {
            Part::Main => (&mut self.main, &mut self.overlay),
            Part::Toast => (&mut self.toast, &mut self.overlay),
        };
        let Some(window) = &mut view.window else { return Ok(()) };
        let started = Instant::now();
        if window.target.is_none() {
            // EGL takes a pointer to the window's id on X11.
            let mut id = window.id;
            window.target = Some(unsafe { self.gpu.target((&mut id as *mut xlib::Window).cast())? });
            debug(format_args!("x11: surface after {:.1} ms", ms(started)));
        }
        let Window { target: Some(target), backdrop, place, scale, frame, .. } = window else { return Ok(()) };
        view.stale = false;

        let size = Size { pixels: [place.width, place.height], scale: *scale };
        let shown = view.canvas.draw(target, size, |ui| {
            if let Some(backdrop) = backdrop.as_mut() {
                backdrop.paint(ui);
            }
            match part {
                Part::Main => overlay.main_ui(ui),
                Part::Toast => overlay.toast_ui(ui),
            }
        })?;
        if self.asked_at.is_some() {
            debug(format_args!("x11: {:?} drawn after {:.1} ms", part, ms(started)));
        }

        if let Some(timer) = view.timer.take() {
            self.events.remove(timer);
        }
        if let Some(delay) = pace(shown.again, *frame) {
            let due = move |_: Instant, _: &mut (), shell: &mut Shell| {
                shell.busy();
                let view = shell.view(part);
                (view.stale, view.timer) = (true, None);
                TimeoutAction::Drop
            };
            view.timer = self.events.insert_source(Timer::from_duration(delay), due).ok();
        }
        if let Some(text) = shown.copied {
            crate::overlay::clipboard::copy(text);
        }
        if part == Part::Main && shown.cursor != self.cursor {
            self.cursor = shown.cursor;
            self.show_cursor();
        }
        if let Some(asked) = self.asked_at.take() {
            crate::overlay::log_timing("first frame", asked);
        }
        Ok(())
    }
}

/// A monitor, in pixels of the X screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Monitor {
    x: i32,
    y: i32,
    width: u32,
    height: u32,
    primary: bool,
}

impl Monitor {
    fn contains(&self, (x, y): (i32, i32)) -> bool {
        (self.x..self.x + self.width as i32).contains(&x) && (self.y..self.y + self.height as i32).contains(&y)
    }
}

/// Where a window goes, in pixels of the X screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Place {
    x: i32,
    y: i32,
    width: u32,
    height: u32,
}

impl From<Monitor> for Place {
    fn from(monitor: Monitor) -> Self {
        Self { x: monitor.x, y: monitor.y, width: monitor.width, height: monitor.height }
    }
}

/// How the main window is put on screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// Override-redirect, above everything, with pointer and keyboard grabbed.
    /// The window under it keeps its focus, so a fullscreen game does not
    /// minimise itself.
    Over,
    /// A fullscreen window the window manager gives the focus to. For
    /// XWayland while a Wayland window has the focus: XWayland cannot grab
    /// then.
    Fullscreen,
}

/// What to do after trying to grab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GrabStep {
    Held,
    Retry,
    GiveUp,
}

/// A mouse button, or a turn of the wheel in lines.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Press {
    Button(egui::PointerButton),
    Wheel(Vec2),
}

/// The keys held down, to tell a repeat from a new press.
#[derive(Debug, Default)]
struct KeysDown([u64; 4]);

impl KeysDown {
    fn bit(code: u8) -> (usize, u64) {
        ((code / 64) as usize, 1 << (code % 64))
    }

    /// Returns whether the key was down already: a repeat.
    fn press(&mut self, code: u8) -> bool {
        let (word, bit) = Self::bit(code);
        let repeat = self.0[word] & bit != 0;
        self.0[word] |= bit;
        repeat
    }

    fn release(&mut self, code: u8) {
        let (word, bit) = Self::bit(code);
        self.0[word] &= !bit;
    }
}

/// The monitor the pointer is on, or else the primary one, or else any.
fn pick_monitor(monitors: &[Monitor], pointer: (i32, i32)) -> Option<Monitor> {
    monitors
        .iter()
        .find(|monitor| monitor.contains(pointer))
        .or_else(|| monitors.iter().find(|monitor| monitor.primary))
        .or(monitors.first())
        .copied()
}

/// The notification's place: the top right corner, as on Wayland.
fn toast_place(monitor: Monitor, scale: f32) -> Place {
    let size = crate::overlay::TOAST_SIZE * scale;
    let (width, height) = (size.x.round().max(1.0) as u32, size.y.round().max(1.0) as u32);
    Place {
        x: monitor.x + monitor.width as i32 - width as i32,
        y: monitor.y + (TOAST_MARGIN * scale).round() as i32,
        width,
        height,
    }
}

/// Pixels per point, from the Xft.dpi resource desktops set for HiDPI.
fn xft_scale(resources: &str) -> f32 {
    resources
        .lines()
        .find_map(|line| line.strip_prefix("Xft.dpi:"))
        .and_then(|dpi| dpi.trim().parse::<f32>().ok())
        .filter(|dpi| dpi.is_finite())
        .map_or(1.0, |dpi| (dpi / 96.0).clamp(1.0, 4.0))
}

/// What an X button number means.
fn press(button: u32) -> Option<Press> {
    use egui::PointerButton as B;
    match button {
        1 => Some(Press::Button(B::Primary)),
        2 => Some(Press::Button(B::Middle)),
        3 => Some(Press::Button(B::Secondary)),
        4 => Some(Press::Wheel(Vec2::new(0.0, 1.0))),
        5 => Some(Press::Wheel(Vec2::new(0.0, -1.0))),
        6 => Some(Press::Wheel(Vec2::new(1.0, 0.0))),
        7 => Some(Press::Wheel(Vec2::new(-1.0, 0.0))),
        8 => Some(Press::Button(B::Extra1)),
        9 => Some(Press::Button(B::Extra2)),
        _ => None,
    }
}

/// `x11_focused`: an X11 client window has the focus, see `x11_focused`.
fn mode_for(part: Part, xwayland: bool, x11_focused: bool) -> Mode {
    match part {
        Part::Main if xwayland && !x11_focused => Mode::Fullscreen,
        _ => Mode::Over,
    }
}

/// Whether an X11 client window has the focus. With a window manager, that
/// is its active window, when the window manager manages it (it has
/// WM_STATE): KWin and Mutter put the input focus, and at times the active
/// window, on a window of their own while a Wayland window is focused.
/// Without one, the input focus, 0 for none and 1 for PointerRoot.
fn x11_focused(window_manager: bool, active_is_client: bool, focus: c_ulong) -> bool {
    if window_manager { active_is_client } else { focus > 1 }
}

/// `statuses` are the latest answers for the keyboard and the pointer, 0
/// (GrabSuccess) for one held already. `attempt` counts from 0.
fn grab_step(attempt: u32, statuses: [i32; 2]) -> GrabStep {
    if statuses.iter().all(|status| *status == xlib::GrabSuccess) {
        GrabStep::Held
    } else if attempt + 1 < GRAB_ATTEMPTS {
        GrabStep::Retry
    } else {
        GrabStep::GiveUp
    }
}

/// The cursor's name in a cursor theme, and the glyph of the core X cursor
/// font for when there is no theme.
fn cursor_names(icon: egui::CursorIcon) -> (&'static str, u32) {
    use egui::CursorIcon as C;
    match icon {
        C::PointingHand => ("pointer", 60),
        C::Text | C::VerticalText => ("text", 152),
        C::Crosshair => ("crosshair", 34),
        C::Wait => ("wait", 150),
        C::Progress => ("progress", 150),
        C::NotAllowed | C::NoDrop => ("not-allowed", 0),
        C::Grab => ("grab", 58),
        C::Grabbing => ("grabbing", 52),
        C::Move | C::AllScroll => ("move", 52),
        C::ResizeHorizontal | C::ResizeColumn | C::ResizeEast | C::ResizeWest => ("ew-resize", 108),
        C::ResizeVertical | C::ResizeRow | C::ResizeNorth | C::ResizeSouth => ("ns-resize", 116),
        C::ResizeNwSe | C::ResizeNorthWest | C::ResizeSouthEast => ("nwse-resize", 14),
        C::ResizeNeSw | C::ResizeNorthEast | C::ResizeSouthWest => ("nesw-resize", 12),
        _ => ("default", 68),
    }
}

/// Whether the window has to show a picture of the desktop below it: without
/// a compositor, or a visual with alpha, transparency shows garbage.
fn needs_backdrop(argb: bool, composited: bool) -> bool {
    !argb || !composited
}

/// The XInput2 devices to grab, from (id, use) pairs: the slave pointers
/// and the slave keyboards. Grabbing them detaches them from the master
/// devices, so games that read raw events from the masters get nothing.
fn slaves(devices: &[(i32, i32)]) -> (Vec<i32>, Vec<i32>) {
    let used_as = |wanted: i32| devices.iter().filter(|(_, used)| *used == wanted).map(|(id, _)| *id).collect();
    (used_as(xinput2::XISlavePointer), used_as(xinput2::XISlaveKeyboard))
}

/// Whether no mouse button is down in a core state mask. A slave grabbed
/// with a button down never gives its master the release.
fn buttons_up(state: c_uint) -> bool {
    // Button1Mask to Button5Mask.
    state & (0x1f << 8) == 0
}

/// Whether no key is down in an XQueryKeymap bitmap. As for buttons: the
/// key that opened the overlay is usually still held.
fn keys_up(keymap: &[u8; 32]) -> bool {
    // The first byte holds keycodes 0 to 7, which no key has.
    keymap[1..].iter().all(|byte| *byte == 0)
}

/// A core event state from XInput2's effective modifiers and group.
fn xi_state(modifiers: i32, group: i32) -> c_uint {
    (modifiers as c_uint & 0xff) | ((group as c_uint & 3) << 13)
}

/// An XInput2 event mask with these event types set.
fn xi_mask(events: &[i32]) -> [u8; 4] {
    let mut mask = [0; 4];
    for event in events.iter().map(|event| *event as usize).filter(|event| *event < 32) {
        mask[event / 8] |= 1 << (event % 8);
    }
    mask
}

/// Turns a 32 bits per pixel, least significant byte first, XImage into
/// egui's pixels. `masks` are the red, green and blue masks of the visual.
fn pixels_from_ximage(data: &[u8], width: usize, height: usize, stride: usize, masks: [c_ulong; 3]) -> Option<Vec<Color32>> {
    let row = width.checked_mul(4)?;
    let needed = stride.checked_mul(height.checked_sub(1)?)?.checked_add(row)?;
    if stride < row || data.len() < needed {
        return None;
    }
    let usual = masks == [0xff0000, 0xff00, 0xff];
    let mut pixels = Vec::with_capacity(width * height);
    for line in data.chunks(stride).take(height) {
        let line = line[..row].chunks_exact(4);
        if usual {
            pixels.extend(line.map(|pixel| Color32::from_rgb(pixel[2], pixel[1], pixel[0])));
        } else {
            pixels.extend(line.map(|pixel| {
                let value = u32::from_le_bytes([pixel[0], pixel[1], pixel[2], pixel[3]]);
                Color32::from_rgb(channel(value, masks[0]), channel(value, masks[1]), channel(value, masks[2]))
            }));
        }
    }
    Some(pixels)
}

/// One channel of a pixel, scaled to 8 bits.
fn channel(pixel: u32, mask: c_ulong) -> u8 {
    let mask = mask as u32;
    if mask == 0 {
        return 0;
    }
    let shift = mask.trailing_zeros();
    let most = u64::from(mask >> shift);
    let value = u64::from((pixel & mask) >> shift);
    ((value * 255 + most / 2) / most) as u8
}

/// A mode's refresh rate in Hz, 0 if it cannot be told.
fn mode_rate(dot_clock: c_ulong, h_total: c_uint, v_total: c_uint, flags: c_ulong) -> i32 {
    let mut lines = f64::from(v_total);
    if flags & xrandr::RR_DoubleScan as c_ulong != 0 {
        lines *= 2.0;
    }
    if flags & xrandr::RR_Interlace as c_ulong != 0 {
        lines /= 2.0;
    }
    let per_frame = f64::from(h_total) * lines;
    if per_frame > 0.0 { (dot_clock as f64 / per_frame).round() as i32 } else { 0 }
}

/// How long one frame lasts at a refresh rate; 60 Hz when it is unknown.
fn frame_time(rate_hz: i32) -> Duration {
    let rate = if (1..=1000).contains(&rate_hz) { rate_hz } else { 60 };
    Duration::from_secs_f64(1.0 / f64::from(rate))
}

/// When to draw again. X11 has no frame callbacks, so "as soon as you can"
/// waits for the next frame of the monitor instead of spinning.
fn pace(again: Option<Duration>, frame: Duration) -> Option<Duration> {
    again.map(|delay| delay.max(frame))
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{CursorIcon, PointerButton};

    const LEFT: Monitor = Monitor { x: 0, y: 0, width: 1920, height: 1080, primary: false };
    const RIGHT: Monitor = Monitor { x: 1920, y: 0, width: 2560, height: 1440, primary: true };

    #[test]
    fn test_the_overlay_opens_on_the_monitor_with_the_pointer() {
        assert_eq!(pick_monitor(&[LEFT, RIGHT], (2000, 500)), Some(RIGHT));
        assert_eq!(pick_monitor(&[LEFT, RIGHT], (10, 1070)), Some(LEFT));
        assert_eq!(pick_monitor(&[LEFT, RIGHT], (1919, 0)), Some(LEFT), "the right edge belongs to the left monitor");
        // Below the shorter monitor, where no monitor is.
        assert_eq!(pick_monitor(&[LEFT, RIGHT], (100, 1300)), Some(RIGHT), "outside every monitor: the primary one");
        assert_eq!(pick_monitor(&[LEFT], (-5, -5)), Some(LEFT));
        assert_eq!(pick_monitor(&[], (0, 0)), None);
    }

    #[test]
    fn test_the_notification_sits_in_the_top_right_corner() {
        let size = crate::overlay::TOAST_SIZE;
        assert_eq!(toast_place(LEFT, 1.0), Place { x: 1920 - size.x as i32, y: 32, width: size.x as u32, height: size.y as u32 });
        let place = toast_place(RIGHT, 2.0);
        assert_eq!((place.width, place.height), ((size.x * 2.0) as u32, (size.y * 2.0) as u32));
        assert_eq!((place.x + place.width as i32, place.y), (1920 + 2560, 64), "flush right, 32 points down");
    }

    #[test]
    fn test_hidpi_comes_from_xft_dpi() {
        assert_eq!(xft_scale("Xft.antialias:\t1\nXft.dpi:\t192\nXft.hinting:\t1\n"), 2.0);
        assert_eq!(xft_scale("Xft.dpi: 144"), 1.5);
        assert_eq!(xft_scale("Xft.dpi:\t96"), 1.0);
        assert_eq!(xft_scale(""), 1.0, "unset");
        assert_eq!(xft_scale("Xft.dpi:\tlots"), 1.0, "unreadable");
        assert_eq!(xft_scale("Xft.dpi:\t72"), 1.0, "never smaller than designed");
        assert_eq!(xft_scale("Xcursor.size:\t48\n*dpi:\t192"), 1.0, "other resources are not Xft.dpi");
    }

    #[test]
    fn test_buttons_and_the_wheel() {
        assert_eq!(press(1), Some(Press::Button(PointerButton::Primary)));
        assert_eq!(press(2), Some(Press::Button(PointerButton::Middle)));
        assert_eq!(press(3), Some(Press::Button(PointerButton::Secondary)));
        assert_eq!(press(8), Some(Press::Button(PointerButton::Extra1)));
        assert_eq!(press(9), Some(Press::Button(PointerButton::Extra2)));
        // The same signs the Wayland side gives egui.
        assert_eq!(press(4), Some(Press::Wheel(Vec2::new(0.0, 1.0))), "up");
        assert_eq!(press(5), Some(Press::Wheel(Vec2::new(0.0, -1.0))), "down");
        assert_eq!(press(6), Some(Press::Wheel(Vec2::new(1.0, 0.0))), "left");
        assert_eq!(press(7), Some(Press::Wheel(Vec2::new(-1.0, 0.0))), "right");
        assert_eq!(press(12), None);
    }

    #[test]
    fn test_a_held_key_repeats_and_a_new_press_does_not() {
        let mut keys = KeysDown::default();
        assert!(!keys.press(38));
        assert!(keys.press(38), "the server sends presses without releases while a key is held");
        assert!(!keys.press(255), "the highest keycode");
        keys.release(38);
        assert!(!keys.press(38));
        assert!(!keys.press(8), "the lowest keycode, untouched by the others");
    }

    #[test]
    fn test_xwayland_without_an_x11_window_focused_takes_a_fullscreen_window() {
        assert_eq!(mode_for(Part::Main, true, false), Mode::Fullscreen);
        assert_eq!(mode_for(Part::Main, true, true), Mode::Over, "XWayland grabs while an X11 window has the focus");
        assert_eq!(mode_for(Part::Main, false, false), Mode::Over, "a real X server always grabs");
        assert_eq!(mode_for(Part::Toast, true, false), Mode::Over, "a notification never takes the focus");
    }

    #[test]
    fn test_the_window_managers_own_window_is_no_x11_focus() {
        // Seen on KWin's own Xwayland: with nothing focused the input focus is
        // KWin's window 0x200000, and after a window closes so is
        // _NET_ACTIVE_WINDOW. Neither carries WM_STATE.
        let kwin = 0x20_0000;
        assert!(!x11_focused(true, false, kwin), "the window manager's own window");
        assert!(x11_focused(true, true, 0x40_0001), "a managed X11 client is active");
        assert!(!x11_focused(true, false, 0), "a Wayland window is active");
        // A bare X server without a window manager.
        assert!(x11_focused(false, false, 0x40_0001));
        assert!(!x11_focused(false, false, 1), "PointerRoot");
        assert!(!x11_focused(false, false, 0), "nothing");
    }

    #[test]
    fn test_grabs_are_retried_briefly_then_given_up() {
        assert_eq!(grab_step(0, [0, 0]), GrabStep::Held);
        // AlreadyGrabbed: the hotkey that opened the overlay is still down.
        assert_eq!(grab_step(0, [1, 0]), GrabStep::Retry);
        assert_eq!(grab_step(3, [0, 4]), GrabStep::Retry, "frozen");
        assert_eq!(grab_step(3, [3, 3]), GrabStep::Retry, "not viewable yet");
        let mut attempt = 0;
        while grab_step(attempt, [1, 0]) == GrabStep::Retry {
            attempt += 1;
            assert!(attempt < 1000, "never gives up");
        }
        assert_eq!(grab_step(attempt, [1, 0]), GrabStep::GiveUp);
        assert!((50..=150).contains(&attempt), "tries for about a second, not {} times", attempt);
        assert_eq!(grab_step(attempt, [0, 0]), GrabStep::Held, "the last attempt can still succeed");
    }

    #[test]
    fn test_cursor_shapes_have_a_themed_and_a_core_name() {
        assert_eq!(cursor_names(CursorIcon::Default), ("default", 68));
        assert_eq!(cursor_names(CursorIcon::PointingHand), ("pointer", 60));
        assert_eq!(cursor_names(CursorIcon::Text), ("text", 152));
        assert_eq!(cursor_names(CursorIcon::ResizeHorizontal), ("ew-resize", 108));
        assert_eq!(cursor_names(CursorIcon::ResizeVertical), ("ns-resize", 116));
        assert_eq!(cursor_names(CursorIcon::Move), ("move", 52));
        assert_eq!(cursor_names(CursorIcon::ContextMenu), ("default", 68), "no shape of its own");
    }

    #[test]
    fn test_a_picture_of_the_desktop_only_without_a_compositor() {
        assert!(!needs_backdrop(true, true));
        assert!(needs_backdrop(true, false), "no compositor: alpha is ignored");
        assert!(needs_backdrop(false, true), "no visual with alpha");
    }

    #[test]
    fn test_redraws_wait_for_the_next_frame() {
        let frame = frame_time(60);
        assert!(frame > Duration::from_millis(16) && frame < Duration::from_millis(17));
        assert!(frame_time(144) < Duration::from_millis(7));
        assert_eq!(frame_time(0), frame, "unknown rate");
        assert_eq!(pace(Some(Duration::ZERO), frame), Some(frame), "an animation must not spin");
        assert_eq!(pace(Some(Duration::from_secs(2)), frame), Some(Duration::from_secs(2)));
        assert_eq!(pace(None, frame), None, "still: no redraws");
    }

    #[test]
    fn test_the_slave_pointers_and_keyboards_are_grabbed() {
        // Uses: 1 master pointer, 2 master keyboard, 3 slave pointer,
        // 4 slave keyboard, 5 floating slave.
        let devices = [(2, 1), (3, 2), (4, 3), (5, 4), (6, 3), (7, 4), (8, 5)];
        assert_eq!(slaves(&devices), (vec![4, 6], vec![5, 7]));
        assert_eq!(slaves(&[(2, 1), (3, 2)]), (vec![], vec![]));
    }

    #[test]
    fn test_devices_are_taken_only_once_nothing_is_held() {
        assert!(buttons_up(0));
        assert!(buttons_up(0x1 | 0x4 | 0x2000), "Shift, Ctrl and the second group are no buttons");
        assert!(!buttons_up(1 << 8), "button 1");
        assert!(!buttons_up(1 << 12), "button 5");
        let mut keymap = [0u8; 32];
        assert!(keys_up(&keymap));
        keymap[0] = 0xff;
        assert!(keys_up(&keymap), "there are no keycodes below 8");
        keymap[4] |= 1 << 6;
        assert!(!keys_up(&keymap), "keycode 38, A, is down");
        assert!(!keys_up(&{
            let mut high = [0u8; 32];
            high[31] = 0x80;
            high
        }), "keycode 255");
    }

    #[test]
    fn test_xinput2_events_read_like_core_events() {
        assert_eq!(xi_state(0x5, 0), 0x5, "Shift and Ctrl");
        assert_eq!(xi_state(0x1, 1), 0x2001, "the second group: a second layout");
        assert_eq!(xi_state(0x1ff, 7), 0xff | (3 << 13), "only the bits core events have");
        assert_eq!(xi_mask(&[2, 3, 4, 5, 6]), [0x7c, 0, 0, 0], "keys, buttons and motion");
        assert_eq!(xi_mask(&[]), [0; 4]);
    }

    #[test]
    fn test_desktop_pixels_become_egui_pixels() {
        let rgb = |r, g, b| Color32::from_rgb(r, g, b);
        let data = [1, 2, 3, 0, 10, 20, 30, 0, 9, 9, 9, 9];
        let usual = [0xff0000, 0xff00, 0xff];
        assert_eq!(pixels_from_ximage(&data, 2, 1, 12, usual), Some(vec![rgb(3, 2, 1), rgb(30, 20, 10)]));
        assert_eq!(pixels_from_ximage(&data, 2, 2, 12, usual), None, "too little data for two rows");
        assert_eq!(pixels_from_ximage(&data, 1, 1, 4, [0xff, 0xff00, 0xff0000]), Some(vec![rgb(1, 2, 3)]), "red in the low byte");
        let deep = 0x3ff0_0000u32.to_le_bytes();
        assert_eq!(pixels_from_ximage(&deep, 1, 1, 4, [0x3ff0_0000, 0xffc00, 0x3ff]), Some(vec![rgb(255, 0, 0)]), "10 bits");
        // A whole row in the usual format, every byte value.
        let row: Vec<u8> = (0..=255u8).flat_map(|v| [v, v.wrapping_add(1), v.wrapping_add(2), 0]).collect();
        let pixels = pixels_from_ximage(&row, 256, 1, 1024, usual).unwrap();
        assert!(pixels.iter().enumerate().all(|(v, pixel)| *pixel == rgb((v as u8).wrapping_add(2), (v as u8).wrapping_add(1), v as u8)));
    }

    #[test]
    fn test_refresh_rates_come_from_the_mode() {
        assert_eq!(mode_rate(148_500_000, 2200, 1125, 0), 60, "1080p60");
        assert_eq!(mode_rate(74_250_000, 2200, 1125, xrandr::RR_Interlace as c_ulong), 60, "1080i");
        assert_eq!(mode_rate(1, 0, 0, 0), 0, "nonsense");
    }
}

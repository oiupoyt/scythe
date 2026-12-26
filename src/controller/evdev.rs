//! Reading pads from the kernel: /dev/input/event*.
//!
//! systemd-logind lets the user at the screen read controllers, and only
//! those. Nothing here needs another permission.

use super::{Button, Input, Listener, Pad};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{ErrorKind, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::Instant;

const SYN: u16 = 0;
const KEY: u16 = 1;
const ABS: u16 = 3;
/// The kernel had to drop events: what is held down is unknown now.
const SYN_DROPPED: u16 = 3;
const HAT_X: u16 = 0x10;
const HAT_Y: u16 = 0x11;
/// The first of the buttons that make a pad.
const BTN_SOUTH: usize = 0x130;

/// How far the stick is pushed before it counts, and how far back it has to
/// come before it no longer does. Of 1, which is all the way.
const PUSHED: f32 = 0.6;
const RESTING: f32 = 0.4;

/// Ends the reading when it is dropped.
pub(super) struct Stop {
    wake: File,
}

impl Drop for Stop {
    fn drop(&mut self) {
        let _ = self.wake.write_all(&1u64.to_ne_bytes());
    }
}

/// What opening a device file led to.
pub(super) enum Opened {
    Pad(OwnedFd, Decoder),
    /// A keyboard, a mouse, or gone already.
    NotAPad,
    /// A pad with this name that may not be read.
    Refused(String),
}

/// Opens a device file if it is a pad. Its sticks move all the time while
/// someone plays, so they are only asked for when `sticks` is set.
pub(super) fn open(path: &Path, sticks: bool) -> Opened {
    let Some(name) = path.file_name().filter(|name| name.as_bytes().starts_with(b"event")) else { return Opened::NotAPad };
    // Readable by everyone, so a pad is known as one before it is opened.
    let device = Path::new("/sys/class/input").join(name).join("device");
    let about = |what: &str| std::fs::read_to_string(device.join(what)).unwrap_or_default();
    if !has_pad_buttons(&about("capabilities/key")) {
        return Opened::NotAPad;
    }
    let pad = match std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(path) {
        Ok(pad) => OwnedFd::from(pad),
        Err(e) if e.kind() == ErrorKind::PermissionDenied => return Opened::Refused(about("name").trim().to_string()),
        Err(_) => return Opened::NotAPad,
    };
    hear_only_buttons(pad.as_raw_fd(), sticks);
    let stick = if sticks { [0, 1].map(|axis| range_of(pad.as_raw_fd(), axis)) } else { [None; 2] };
    Opened::Pad(pad, Decoder { stick, ..Decoder::default() })
}

/// Has the kernel keep everything but buttons, the D-pad and maybe the stick
/// to itself. A pad sends up to a thousand events a second in play, and each
/// would wake this process.
fn hear_only_buttons(pad: RawFd, sticks: bool) {
    #[repr(C)]
    struct InputMask {
        kind: u32,
        size: u32,
        bits: u64,
    }
    // _IOW('E', 0x93, struct input_mask)
    const EVIOCSMASK: libc::c_ulong = (1 << 30) | ((size_of::<InputMask>() as libc::c_ulong) << 16) | (0x45 << 8) | 0x93;
    let axes = (1u64 << HAT_X) | (1 << HAT_Y) | if sticks { 0b11 } else { 0 };
    // Mask 0 is about the kinds of events.
    for (kind, bits) in [(SYN, (1u64 << KEY) | (1 << ABS)), (ABS, axes)] {
        let bits = bits.to_ne_bytes();
        let mask = InputMask { kind: kind.into(), size: bits.len() as u32, bits: bits.as_ptr() as u64 };
        // Before Linux 4.4 there are no masks. Then it wakes more often.
        unsafe { libc::ioctl(pad, EVIOCSMASK as _, &mask) };
    }
}

fn range_of(pad: RawFd, axis: libc::c_ulong) -> Option<(i32, i32)> {
    let mut info: libc::input_absinfo = unsafe { std::mem::zeroed() };
    // _IOR('E', 0x40 + axis, struct input_absinfo)
    let request = (2 << 30) | ((size_of::<libc::input_absinfo>() as libc::c_ulong) << 16) | (0x45 << 8) | (0x40 + axis);
    let read = unsafe { libc::ioctl(pad, request as _, &mut info) } >= 0;
    (read && info.maximum > info.minimum).then_some((info.minimum, info.maximum))
}

struct OpenPad {
    id: Pad,
    path: PathBuf,
    file: File,
    decoder: Decoder,
}

struct Watcher<L, O, H, P> {
    dir: PathBuf,
    open: O,
    listener: L,
    heard: H,
    problem: P,
    changes: File,
    wake: File,
    pads: Vec<OpenPad>,
    next_id: Pad,
    /// Pads that may not be read, by file.
    refused: BTreeMap<PathBuf, String>,
    shown: Option<String>,
}

/// Reads every pad in `dir`, also those plugged in later. `problem` hears why
/// one cannot be read, and None once all can.
pub(super) fn watch<L: Listener + Send + 'static>(
    dir: &Path,
    open: impl Fn(&Path) -> Opened + Send + 'static,
    listener: L,
    heard: impl FnMut(L::Heard) + Send + 'static,
    problem: impl FnMut(Option<String>) + Send + 'static,
) -> Result<Stop, String> {
    let failed = |what: &str| format!("Controllers cannot be read here: {}: {}", what, std::io::Error::last_os_error());
    let owned = |fd: RawFd| if fd < 0 { None } else { Some(File::from(unsafe { OwnedFd::from_raw_fd(fd) })) };
    let changes = owned(unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) }).ok_or_else(|| failed("inotify"))?;
    let name = std::ffi::CString::new(dir.as_os_str().as_bytes()).map_err(|e| e.to_string())?;
    // A new file is opened to the user after it was made, which changes its
    // attributes.
    let what = libc::IN_CREATE | libc::IN_ATTRIB | libc::IN_DELETE;
    if unsafe { libc::inotify_add_watch(changes.as_raw_fd(), name.as_ptr(), what) } < 0 {
        return Err(failed(&dir.display().to_string()));
    }
    let wake = owned(unsafe { libc::eventfd(0, libc::EFD_CLOEXEC) }).ok_or_else(|| failed("eventfd"))?;
    let stop = Stop { wake: wake.try_clone().map_err(|e| e.to_string())? };
    let watcher = Watcher {
        dir: dir.to_path_buf(),
        open,
        listener,
        heard,
        problem,
        changes,
        wake,
        pads: Vec::new(),
        next_id: 0,
        refused: BTreeMap::new(),
        shown: None,
    };
    std::thread::spawn(move || watcher.run());
    Ok(stop)
}

impl<L: Listener, O: Fn(&Path) -> Opened, H: FnMut(L::Heard), P: FnMut(Option<String>)> Watcher<L, O, H, P> {
    fn run(mut self) {
        for entry in std::fs::read_dir(&self.dir).into_iter().flatten().flatten() {
            self.look_at(entry.path());
        }
        self.show_problem();
        loop {
            let readable = |file: &File| libc::pollfd { fd: file.as_raw_fd(), events: libc::POLLIN, revents: 0 };
            let mut files = vec![readable(&self.wake), readable(&self.changes)];
            files.extend(self.pads.iter().map(|pad| readable(&pad.file)));
            // Rounded up, or it would wake just before the time and spin.
            let wait = self.listener.wake_at().map_or(-1, |at| at.saturating_duration_since(Instant::now()).as_millis() as i32 + 1);
            if unsafe { libc::poll(files.as_mut_ptr(), files.len() as libc::nfds_t, wait) } < 0
                && std::io::Error::last_os_error().kind() != ErrorKind::Interrupted
            {
                return;
            }
            if files[0].revents != 0 {
                return;
            }
            while self.listener.wake_at().is_some_and(|at| at <= Instant::now()) {
                if let Some(heard) = self.listener.tick(Instant::now()) {
                    (self.heard)(heard);
                }
            }
            // From the back, because reading one can remove it.
            for n in (0..self.pads.len()).rev() {
                if files[n + 2].revents != 0 && !self.read_pad(n) {
                    let pad = self.pads.remove(n);
                    self.listener.forget(pad.id);
                }
            }
            if files[1].revents != 0 {
                self.read_changes();
                self.show_problem();
            }
        }
    }

    fn look_at(&mut self, path: PathBuf) {
        if self.pads.iter().any(|pad| pad.path == path) {
            return;
        }
        self.refused.remove(&path);
        match (self.open)(&path) {
            Opened::Pad(file, decoder) => {
                self.next_id += 1;
                self.pads.push(OpenPad { id: self.next_id, path, file: file.into(), decoder });
            }
            Opened::Refused(name) => drop(self.refused.insert(path, name)),
            Opened::NotAPad => {}
        }
    }

    fn show_problem(&mut self) {
        let problem = self.refused.values().next().map(|name| {
            format!("Scythe may not read \"{}\". Usually the user at the screen may. If yours does not, join the group \"input\" and log in again.", name)
        });
        if problem != self.shown {
            self.shown = problem.clone();
            (self.problem)(problem);
        }
    }

    /// Takes in what one pad has sent. False once it is gone.
    fn read_pad(&mut self, n: usize) -> bool {
        const SIZE: usize = size_of::<libc::input_event>();
        let pad = &mut self.pads[n];
        let mut buffer = [0u8; SIZE * 64];
        let read = match pad.file.read(&mut buffer) {
            Ok(0) => return false,
            Ok(read) => read,
            Err(e) => return matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted),
        };
        for event in buffer[..read].chunks_exact(SIZE) {
            let event: libc::input_event = unsafe { std::ptr::read_unaligned(event.as_ptr().cast()) };
            if (event.type_, event.code) == (SYN, SYN_DROPPED) {
                self.listener.forget(pad.id);
                pad.decoder.forget();
                continue;
            }
            for input in pad.decoder.decode(event.type_, event.code, event.value) {
                if let Some(heard) = self.listener.input(pad.id, input, Instant::now()) {
                    (self.heard)(heard);
                }
            }
        }
        true
    }

    /// Follows files that came, went or were opened to the user.
    fn read_changes(&mut self) {
        const HEAD: usize = size_of::<libc::inotify_event>();
        let mut buffer = [0u8; 4096];
        while let Ok(read @ 1..) = self.changes.read(&mut buffer) {
            let mut rest = &buffer[..read];
            while rest.len() >= HEAD {
                let event: libc::inotify_event = unsafe { std::ptr::read_unaligned(rest.as_ptr().cast()) };
                let (name, next) = rest[HEAD..].split_at((event.len as usize).min(rest.len() - HEAD));
                rest = next;
                let name = name.split(|byte| *byte == 0).next().unwrap_or_default();
                let path = self.dir.join(std::ffi::OsStr::from_bytes(name));
                if event.mask & libc::IN_DELETE == 0 {
                    self.look_at(path);
                    continue;
                }
                self.refused.remove(&path);
                if let Some(n) = self.pads.iter().position(|pad| pad.path == path) {
                    let pad = self.pads.remove(n);
                    self.listener.forget(pad.id);
                }
            }
        }
    }
}

/// Turns the kernel's events into buttons.
#[derive(Default)]
pub(super) struct Decoder {
    /// Lowest and highest value of the left stick, sideways and up and down.
    stick: [Option<(i32, i32)>; 2],
    /// Which way stick and D-pad are pushed: -1, 0 or 1 on each axis.
    pushed: [i32; 2],
    hat: [i32; 2],
}

impl Decoder {
    /// Everything counts as let go.
    fn forget(&mut self) {
        (self.pushed, self.hat) = ([0; 2], [0; 2]);
    }

    fn decode(&mut self, kind: u16, code: u16, value: i32) -> Vec<Input> {
        match (kind, code) {
            // 2 is a repeat.
            (KEY, _) if value < 2 => button_of(code).map(|button| Input { button, pressed: value == 1, by_stick: false }).into_iter().collect(),
            (ABS, HAT_X | HAT_Y) => {
                let axis = usize::from(code - HAT_X);
                let before = std::mem::replace(&mut self.hat[axis], value.signum());
                turned(axis, before, value.signum(), false)
            }
            (ABS, 0 | 1) => {
                let axis = usize::from(code);
                let Some((lowest, highest)) = self.stick[axis] else { return Vec::new() };
                let position = (value as f32 - lowest as f32) / (highest as f32 - lowest as f32) * 2.0 - 1.0;
                let before = self.pushed[axis];
                let now = if position.abs() >= PUSHED {
                    position.signum() as i32
                } else if position * before as f32 >= RESTING {
                    before
                } else {
                    0
                };
                self.pushed[axis] = now;
                turned(axis, before, now, true)
            }
            _ => Vec::new(),
        }
    }
}

fn button_of(code: u16) -> Option<Button> {
    Some(match code {
        0x13c => Button::Home,
        0x130 => Button::South,
        0x131 => Button::East,
        0x220 => Button::Up,
        0x221 => Button::Down,
        0x222 => Button::Left,
        0x223 => Button::Right,
        // Everything else on a pad, joysticks and extra buttons included.
        0x120..=0x13f | 0x2c0..=0x2ff => Button::Other(code),
        _ => return None,
    })
}

/// What an axis going from one side to another means: first the old side is
/// let go, then the new one is pressed.
fn turned(axis: usize, before: i32, now: i32, by_stick: bool) -> Vec<Input> {
    let button = |side: i32| match (axis, side) {
        (0, -1) => Some(Button::Left),
        (0, 1) => Some(Button::Right),
        (1, -1) => Some(Button::Up),
        (1, 1) => Some(Button::Down),
        _ => None,
    };
    if before == now {
        return Vec::new();
    }
    let let_go = button(before).map(|button| Input { button, pressed: false, by_stick });
    let pushed = button(now).map(|button| Input { button, pressed: true, by_stick });
    let_go.into_iter().chain(pushed).collect()
}

/// Whether a set of keys, as sysfs writes it, holds one of a pad's buttons.
/// It is a row of 64-bit numbers, the highest first.
fn has_pad_buttons(capabilities: &str) -> bool {
    let word = capabilities.split_whitespace().rev().nth(BTN_SOUTH / usize::BITS as usize);
    let bits = word.and_then(|word| usize::from_str_radix(word, 16).ok()).unwrap_or(0);
    bits & (1 << (BTN_SOUTH % usize::BITS as usize)) != 0
}

#[cfg(test)]
mod tests {
    use super::super::tests_support::*;
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::mpsc::{Receiver, channel};
    use std::time::Duration;

    fn decode(decoder: &mut Decoder, events: &[(u16, u16, i32)]) -> Vec<Input> {
        events.iter().flat_map(|(kind, code, value)| decoder.decode(*kind, *code, *value)).collect()
    }

    #[test]
    fn test_buttons_are_found_by_their_kernel_numbers() {
        let mut decoder = Decoder::default();
        let events = [(KEY, 0x13c, 1), (KEY, 0x13c, 0), (KEY, 0x130, 1), (KEY, 0x131, 1), (KEY, 0x221, 1), (KEY, 0x137, 1)];
        let expected = [press(Button::Home), release(Button::Home), press(Button::South), press(Button::East), press(Button::Down), press(Button::Other(0x137))];
        assert_eq!(decode(&mut decoder, &events), expected);
        assert_eq!(decode(&mut decoder, &[(KEY, 0x130, 2)]), [], "a repeat counts as a press");
    }

    /// Most pads report the D-pad as two axes.
    #[test]
    fn test_a_d_pad_made_of_axes() {
        let mut decoder = Decoder::default();
        let events = [(ABS, 0x11, 1), (ABS, 0x11, -1), (ABS, 0x11, 0), (ABS, 0x10, -1), (ABS, 0x10, 0)];
        let expected = [press(Button::Down), release(Button::Down), press(Button::Up), release(Button::Up), press(Button::Left), release(Button::Left)];
        assert_eq!(decode(&mut decoder, &events), expected);
    }

    #[test]
    fn test_the_stick_has_to_be_pushed_and_rests_with_some_play() {
        let mut decoder = Decoder { stick: [Some((-32768, 32767)), Some((0, 255))], ..Decoder::default() };
        let stick = |button, pressed| Input { button, pressed, by_stick: true };
        // Worn sticks never rest at the middle.
        assert_eq!(decode(&mut decoder, &[(ABS, 0, 9000), (ABS, 0, -9000), (ABS, 1, 150)]), []);
        assert_eq!(decode(&mut decoder, &[(ABS, 0, 30000)]), [stick(Button::Right, true)]);
        assert_eq!(decode(&mut decoder, &[(ABS, 0, 18000), (ABS, 0, 22000)]), [], "flickers at the edge");
        assert_eq!(decode(&mut decoder, &[(ABS, 0, 2000)]), [stick(Button::Right, false)]);
        assert_eq!(decode(&mut decoder, &[(ABS, 1, 0), (ABS, 1, 255)]), [stick(Button::Up, true), stick(Button::Up, false), stick(Button::Down, true)]);
    }

    /// The first has the buttons the kernel's Xbox driver reports. The others
    /// are a laptop's keyboard, media keys and mouse.
    #[test]
    fn test_only_pads_count_as_pads() {
        assert!(has_pad_buttons("7cdb000000000000 0 0 0 0\n"));
        assert!(!has_pad_buttons("402000007 ff803078f800d001 feffffdfffcfffff fffffffffffffffe\n"));
        assert!(!has_pad_buttons("733eff 0 0 483ffff17aff32d bfd4444600000000 1 130c730b17c000 267bfad9415fed 9e168000004400 10000002\n"));
        assert!(!has_pad_buttons("30000 0 0 0 0\n"));
        assert!(!has_pad_buttons(""));
    }

    /// Passes everything on.
    struct Everything;

    #[derive(Debug, PartialEq)]
    enum Heard {
        Input(Pad, Input),
        Problem(Option<String>),
    }

    impl Listener for Everything {
        type Heard = Heard;
        fn input(&mut self, pad: Pad, input: Input, _now: Instant) -> Option<Heard> {
            Some(Heard::Input(pad, input))
        }
        fn forget(&mut self, _pad: Pad) {}
        fn tick(&mut self, _now: Instant) -> Option<Heard> {
            None
        }
        fn wake_at(&self) -> Option<Instant> {
            None
        }
    }

    /// Named pipes in place of the kernel's device files.
    struct Devices {
        dir: PathBuf,
        heard: Receiver<Heard>,
        stop: Option<Stop>,
    }

    fn open_pipe(path: &Path) -> Opened {
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        if !name.starts_with("event") {
            return Opened::NotAPad;
        }
        match std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(path) {
            Ok(file) => Opened::Pad(file.into(), Decoder::default()),
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => Opened::Refused(name),
            Err(_) => Opened::NotAPad,
        }
    }

    impl Devices {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("scythe-pads-{}-{}", name, std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self { dir, heard: channel().1, stop: None }
        }

        fn watch(&mut self) {
            let (send, heard) = channel();
            let problems = send.clone();
            let stop = watch(
                &self.dir,
                open_pipe,
                Everything,
                move |heard| drop(send.send(heard)),
                move |problem| drop(problems.send(Heard::Problem(problem))),
            );
            (self.heard, self.stop) = (heard, Some(stop.unwrap()));
        }

        /// Makes a device file. `mode` is who may read it.
        fn plug_in(&self, name: &str, mode: u32) -> PathBuf {
            let path = self.dir.join(name);
            let c_path = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
            assert_eq!(unsafe { libc::mkfifo(c_path.as_ptr(), mode) }, 0);
            path
        }

        fn next(&self) -> Option<Heard> {
            self.heard.recv_timeout(Duration::from_secs(5)).ok()
        }
    }

    impl Drop for Devices {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    /// Writes what the kernel would. Waits until the pipe is read, but not
    /// for ever.
    fn send(path: &Path, code: u16, value: i32) -> std::fs::File {
        let open = || std::fs::OpenOptions::new().write(true).custom_flags(libc::O_NONBLOCK).open(path);
        let mut pipe = (0..500).find_map(|_| open().map_err(|_| std::thread::sleep(Duration::from_millis(10))).ok()).expect("nobody reads the pad");
        let mut event: libc::input_event = unsafe { std::mem::zeroed() };
        (event.type_, event.code, event.value) = (KEY, code, value);
        let bytes = unsafe { std::slice::from_raw_parts((&raw const event).cast::<u8>(), size_of::<libc::input_event>()) };
        pipe.write_all(bytes).unwrap();
        pipe
    }

    #[test]
    fn test_pads_are_read_whenever_they_are_plugged_in() {
        let mut devices = Devices::new("plug");
        let first = devices.plug_in("event1", 0o600);
        devices.plug_in("mouse0", 0o600);
        devices.watch();
        let _first = send(&first, 0x130, 1);
        let Some(Heard::Input(first_pad, input)) = devices.next() else { panic!("nothing from a pad that was there") };
        assert_eq!(input, press(Button::South));
        let second = devices.plug_in("event2", 0o600);
        let _second = send(&second, 0x13c, 1);
        let Some(Heard::Input(second_pad, input)) = devices.next() else { panic!("nothing from a pad plugged in later") };
        assert_eq!(input, press(Button::Home));
        assert_ne!(first_pad, second_pad);
    }

    #[test]
    fn test_a_pad_can_be_unplugged_and_plugged_in_again() {
        let mut devices = Devices::new("replug");
        let path = devices.plug_in("event1", 0o600);
        devices.watch();
        let pipe = send(&path, 0x130, 1);
        assert!(devices.next().is_some());
        std::fs::remove_file(&path).unwrap();
        drop(pipe);
        std::thread::sleep(Duration::from_millis(100));
        let path = devices.plug_in("event1", 0o600);
        let _pipe = send(&path, 0x131, 1);
        assert!(matches!(devices.next(), Some(Heard::Input(_, input)) if input == press(Button::East)));
    }

    /// The device file appears first and is opened to the user a moment
    /// later.
    #[test]
    fn test_a_pad_that_may_be_read_a_moment_later_is_read() {
        let mut devices = Devices::new("late");
        devices.watch();
        let path = devices.plug_in("event1", 0o000);
        match devices.next() {
            Some(Heard::Problem(Some(problem))) => assert!(problem.contains("event1"), "{}", problem),
            other => panic!("a pad that may not be read is no problem: {:?}", other),
        }
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(devices.next(), Some(Heard::Problem(None)));
        let _pipe = send(&path, 0x130, 1);
        assert!(matches!(devices.next(), Some(Heard::Input(..))));
    }

    #[test]
    fn test_reading_ends_when_it_is_dropped() {
        let mut devices = Devices::new("stop");
        devices.watch();
        drop(devices.stop.take());
        // The thread held the only sender.
        assert!(matches!(devices.heard.recv_timeout(Duration::from_secs(5)), Err(std::sync::mpsc::RecvTimeoutError::Disconnected)));
    }

    #[test]
    fn test_a_system_without_devices_says_so() {
        let watched = watch("/nowhere/at/all".as_ref(), open_pipe, Everything, |_| {}, |_| {});
        assert!(watched.is_err());
    }
}

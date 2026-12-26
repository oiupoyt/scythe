//! Reading pads from the kernel: /dev/input/event*.
//!
//! systemd-logind lets the user at the screen read controllers, and only
//! those. Nothing here needs another permission.

use super::{Input, Listener};
use std::os::fd::OwnedFd;
use std::path::Path;

/// Ends the reading when it is dropped.
pub(super) struct Stop {
    _wake: Option<OwnedFd>,
}

/// What opening a device file led to.
pub(super) enum Opened {
    Pad(OwnedFd, Decoder),
    /// A keyboard, a mouse, or gone already.
    NotAPad,
    /// A pad with this name that may not be read.
    Refused(String),
}

pub(super) fn open(_path: &Path, _sticks: bool) -> Opened {
    Opened::NotAPad
}

/// Reads every pad in `dir`, also those plugged in later. `problem` hears why
/// one cannot be read, and None once all can.
pub(super) fn watch<L: Listener + Send + 'static>(
    _dir: &Path,
    _open: impl Fn(&Path) -> Opened + Send + 'static,
    _listener: L,
    _heard: impl FnMut(L::Heard) + Send + 'static,
    _problem: impl FnMut(Option<String>) + Send + 'static,
) -> Result<Stop, String> {
    Ok(Stop { _wake: None })
}

/// Turns the kernel's events into buttons.
#[derive(Default)]
pub(super) struct Decoder {
    /// Lowest and highest value of the left stick, sideways and up and down.
    stick: [Option<(i32, i32)>; 2],
}

impl Decoder {
    fn decode(&mut self, _kind: u16, _code: u16, _value: i32) -> Vec<Input> {
        let _ = self.stick;
        Vec::new()
    }
}

/// Whether a set of keys, as sysfs writes it, holds one of a pad's buttons.
fn has_pad_buttons(_capabilities: &str) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::super::tests_support::*;
    use super::super::{Button, Pad};
    use super::*;
    use std::io::Write;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;
    use std::sync::mpsc::{Receiver, channel};
    use std::time::{Duration, Instant};

    const KEY: u16 = 1;
    const ABS: u16 = 3;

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
        use std::os::unix::fs::OpenOptionsExt;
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
        use std::os::unix::fs::OpenOptionsExt;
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

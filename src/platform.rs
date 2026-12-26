//! Process helpers shared by the CLI, the daemon, the overlay and the updater.

use std::process::{Command, Stdio};

#[cfg(target_os = "windows")]
pub const CREATE_NO_WINDOW: u32 = 0x08000000;

/// Keeps a child process from opening a console window on Windows.
pub fn no_window(cmd: &mut Command) -> &mut Command {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

/// Where the running program is on disk.
pub fn program() -> std::path::PathBuf {
    let Ok(program) = std::env::current_exe() else { return "scythe".into() };
    replaced_by(&program).unwrap_or(program)
}

/// Linux names a program whose file was replaced, as an update does,
/// "/path/scythe (deleted)". The new file is at the old path.
fn replaced_by(program: &std::path::Path) -> Option<std::path::PathBuf> {
    let path = program.to_str()?.strip_suffix(" (deleted)")?;
    (!program.exists()).then(|| path.into())
}

/// What to start Scythe with later, from a hotkey or at login. An AppImage
/// unpacks itself to a new folder every time, so there it is the image.
pub fn installed_program() -> std::path::PathBuf {
    appimage(std::env::var_os("APPIMAGE"), std::env::var_os("APPDIR"), &program()).unwrap_or_else(program)
}

/// The variables also reach programs started from another AppImage, so this
/// one has to run from inside its folder.
fn appimage(image: Option<std::ffi::OsString>, dir: Option<std::ffi::OsString>, program: &std::path::Path) -> Option<std::path::PathBuf> {
    program.starts_with(dir.filter(|dir| !dir.is_empty())?).then_some(())?;
    image.map(Into::into)
}

/// A path as a word in the Exec line of a desktop file.
#[cfg(target_os = "linux")]
pub fn desktop_exec(program: &std::path::Path) -> String {
    // As the desktop entry specification has it: these are special inside
    // quotes, and the backslash once more in any value.
    let mut quoted = String::from("\"");
    for c in program.to_string_lossy().chars() {
        match c {
            '"' | '`' | '$' => quoted.extend(['\\', '\\', c]),
            '\\' => quoted.push_str("\\\\\\\\"),
            '%' => quoted.push_str("%%"),
            c => quoted.push(c),
        }
    }
    quoted + "\""
}

/// A command that runs this same program. Falls back to `scythe` on PATH
/// when it cannot be found.
pub fn self_command() -> Command {
    let mut cmd = Command::new(program());
    no_window(&mut cmd);
    cmd
}

/// Starts a program without its output, and without leaving a zombie behind
/// in a process that keeps running.
pub fn spawn_detached(cmd: &mut Command) {
    let child = cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
    if let Ok(mut child) = child {
        std::thread::spawn(move || child.wait());
    }
}

/// Finds the system's certificates for the OpenSSL inside this program, which
/// looks where Ubuntu has them. For the start of the program only.
#[cfg(all(target_os = "linux", feature = "bundled"))]
pub fn find_certificates() {
    const PLACES: [&str; 4] =
        ["/etc/ssl/certs/ca-certificates.crt", "/etc/pki/tls/certs/ca-bundle.crt", "/etc/ssl/ca-bundle.pem", "/etc/ssl/cert.pem"];
    if std::env::var_os("SSL_CERT_FILE").is_none()
        && let Some(found) = PLACES.iter().find(|path| std::path::Path::new(path).exists())
    {
        unsafe { std::env::set_var("SSL_CERT_FILE", found) };
    }
}

/// Fails if a library that this program can do without is not there. The
/// packages load such libraries at run time, see packaging/linux/optional.sh.
#[cfg(target_os = "linux")]
pub fn library(soname: &std::ffi::CStr) -> Result<(), String> {
    let found = unsafe { libc::dlopen(soname.as_ptr(), libc::RTLD_LAZY) };
    if found.is_null() { Err(format!("{} is not installed", soname.to_string_lossy())) } else { Ok(()) }
}

/// Names Scythe to the desktop. Portals remember what the user allowed under
/// this name.
pub const APP_ID: &str = "com.scythe.Scythe";

/// Makes sure that a desktop file named after `APP_ID` is installed. Portals
/// refuse the id without one, and an AppImage or a bare program has none.
#[cfg(target_os = "linux")]
pub fn ensure_desktop_entry() -> std::io::Result<()> {
    let home = dirs::data_dir().ok_or(std::io::ErrorKind::NotFound)?;
    let system = std::env::var("XDG_DATA_DIRS").ok().filter(|dirs| !dirs.is_empty());
    let system = system.unwrap_or_else(|| "/usr/local/share:/usr/share".to_string());
    let system: Vec<_> = std::env::split_paths(&system).collect();
    ensure_desktop_entry_in(&home, &system, &installed_program())
}

/// In a desktop file written here, and in no other.
#[cfg(target_os = "linux")]
const ENTRY_MARK: &str = "X-Scythe-Generated=true";

#[cfg(target_os = "linux")]
fn ensure_desktop_entry_in(home: &std::path::Path, system: &[std::path::PathBuf], program: &std::path::Path) -> std::io::Result<()> {
    let name = format!("applications/{}.desktop", APP_ID);
    let entry = home.join(&name);
    let present = std::fs::read_to_string(&entry).ok();
    let ours = present.as_ref().is_some_and(|text| text.contains(ENTRY_MARK));
    if present.is_some() && !ours {
        return Ok(());
    }
    if system.iter().any(|dir| dir.join(&name).exists()) {
        // The one in the home would come first, and hide it from menus.
        return if ours { std::fs::remove_file(&entry) } else { Ok(()) };
    }
    let text = format!(
        "[Desktop Entry]\nType=Application\nName=Scythe\nIcon=scythe\nExec={}\nTerminal=false\nNoDisplay=true\n{}\n",
        desktop_exec(program),
        ENTRY_MARK
    );
    if present.as_ref() == Some(&text) {
        return Ok(());
    }
    std::fs::create_dir_all(home.join("applications"))?;
    std::fs::write(&entry, text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_self_command_runs_this_executable() {
        let cmd = self_command();
        let exe = std::env::current_exe().expect("current_exe");
        assert_eq!(cmd.get_program(), exe.as_os_str());
        assert_eq!(cmd.get_args().count(), 0, "self_command adds arguments of its own");
    }

    /// After an update nothing could be started any more: no overlay, no
    /// notification, and no new daemon after a change of frame rate.
    #[test]
    fn test_a_replaced_program_is_found_at_its_old_path() {
        let updated = std::path::Path::new("/nowhere/bin/scythe (deleted)");
        assert_eq!(replaced_by(updated), Some("/nowhere/bin/scythe".into()));
        assert_eq!(replaced_by(std::path::Path::new("/nowhere/bin/scythe")), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn test_a_missing_library_is_named() {
        assert_eq!(library(c"libc.so.6"), Ok(()));
        assert_eq!(library(c"libnowhere.so.1"), Err("libnowhere.so.1 is not installed".to_string()));
    }

    /// A hotkey or login entry with the path of a mounted AppImage works
    /// until the image is closed.
    #[test]
    fn test_an_appimage_is_started_through_its_image() {
        let find = |image: &str, dir: &str, program: &str| appimage(Some(image.into()), Some(dir.into()), std::path::Path::new(program));
        assert_eq!(find("/home/me/scythe.AppImage", "/tmp/.mount_a", "/tmp/.mount_a/usr/bin/scythe"), Some("/home/me/scythe.AppImage".into()));
        assert_eq!(find("/home/me/terminal.AppImage", "/tmp/.mount_b", "/usr/bin/scythe"), None, "another program's image");
        assert_eq!(appimage(None, None, std::path::Path::new("/usr/bin/scythe")), None);
    }

    #[test]
    fn test_no_window_leaves_program_and_arguments_alone() {
        let mut cmd = Command::new("ffmpeg");
        cmd.arg("-version");
        no_window(&mut cmd);
        assert_eq!(cmd.get_program(), "ffmpeg");
        assert_eq!(cmd.get_args().collect::<Vec<_>>(), vec!["-version"]);
    }

    #[cfg(target_os = "linux")]
    mod desktop_entry {
        use super::*;
        use std::path::{Path, PathBuf};

        /// A home and a system folder, and what is in the home afterwards.
        fn with_folders(name: &str, check: impl FnOnce(&Path, &[PathBuf], &Path)) {
            let dir = std::env::temp_dir().join(format!("scythe-entry-{}-{}", name, std::process::id()));
            let (home, system) = (dir.join("home"), dir.join("system"));
            std::fs::create_dir_all(system.join("applications")).unwrap();
            let entry = home.join("applications").join("com.scythe.Scythe.desktop");
            check(&home, &[system], &entry);
            std::fs::remove_dir_all(&dir).unwrap();
        }

        #[test]
        fn test_a_missing_entry_is_written_and_hidden_from_menus() {
            with_folders("missing", |home, system, entry| {
                ensure_desktop_entry_in(home, system, Path::new("/opt/my apps/scythe")).unwrap();
                let text = std::fs::read_to_string(entry).unwrap_or_default();
                assert!(text.starts_with("[Desktop Entry]\n"), "{}", text);
                assert!(text.contains("\nNoDisplay=true\n"), "a second Scythe in the menu: {}", text);
                assert!(text.contains("\nExec=\"/opt/my apps/scythe\"\n"), "{}", text);
            });
        }

        #[test]
        fn test_an_installed_entry_is_enough() {
            with_folders("installed", |home, system, entry| {
                std::fs::write(system[0].join("applications").join("com.scythe.Scythe.desktop"), "").unwrap();
                ensure_desktop_entry_in(home, system, Path::new("/usr/bin/scythe")).unwrap();
                assert!(!entry.exists(), "the installed entry was hidden by another");
            });
        }

        /// An entry whose program is gone counts as none.
        #[test]
        fn test_an_entry_follows_a_program_that_moved() {
            with_folders("moved", |home, system, entry| {
                ensure_desktop_entry_in(home, system, Path::new("/old/scythe")).unwrap();
                ensure_desktop_entry_in(home, system, Path::new("/new/scythe")).unwrap();
                let text = std::fs::read_to_string(entry).unwrap_or_default();
                assert!(text.contains("/new/scythe") && !text.contains("/old/"), "{}", text);
            });
        }

        /// The one in the home comes first and is hidden, so Scythe would
        /// vanish from the menu once the package is installed.
        #[test]
        fn test_an_installed_entry_replaces_the_hidden_one() {
            with_folders("later", |home, system, entry| {
                ensure_desktop_entry_in(home, system, Path::new("/home/me/scythe")).unwrap();
                std::fs::write(system[0].join("applications").join("com.scythe.Scythe.desktop"), "").unwrap();
                ensure_desktop_entry_in(home, system, Path::new("/usr/bin/scythe")).unwrap();
                assert!(!entry.exists(), "the hidden entry still covers the installed one");
            });
        }

        #[test]
        fn test_an_entry_the_user_wrote_stays() {
            with_folders("own", |home, system, entry| {
                std::fs::create_dir_all(entry.parent().unwrap()).unwrap();
                std::fs::write(entry, "[Desktop Entry]\nName=Mine\n").unwrap();
                ensure_desktop_entry_in(home, system, Path::new("/usr/bin/scythe")).unwrap();
                assert_eq!(std::fs::read_to_string(entry).unwrap(), "[Desktop Entry]\nName=Mine\n");
            });
        }
    }
}

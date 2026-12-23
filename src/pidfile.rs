//! Files that name the process showing the overlay or a notification, so the
//! next one can find it and close it.

use std::path::Path;
use std::time::Duration;

/// Writes this process into `path`.
pub fn claim(path: &Path) {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let pid = std::process::id();
    let _ = std::fs::write(path, format!("{} {}", pid, start_time(pid).unwrap_or(0)));
}

/// The process that wrote `path`, if it still runs and is not this one.
///
/// The system hands out process ids again. A file left behind by a crash can
/// name any program, and closing the overlay would then kill that program.
/// The start time in the file tells them apart.
pub fn other_owner(path: &Path) -> Option<u32> {
    let text = std::fs::read_to_string(path).ok()?;
    let (pid, started) = text.trim().split_once(' ')?;
    let (pid, started) = (pid.parse::<u32>().ok()?, started.parse::<u64>().ok()?);
    (pid != std::process::id() && start_time(pid) == Some(started)).then_some(pid)
}

/// When a process started, in the system's own units. None if it is gone.
#[cfg(target_os = "linux")]
fn start_time(pid: u32) -> Option<u64> {
    let stat = std::fs::read_to_string(format!("/proc/{}/stat", pid)).ok()?;
    // The program name, in brackets, may hold spaces and brackets itself.
    let (_, fields) = stat.rsplit_once(')')?;
    let mut fields = fields.split_whitespace();
    // A zombie has ended; only its parent has not noticed.
    if fields.next()? == "Z" {
        return None;
    }
    fields.nth(18)?.parse().ok()
}

#[cfg(target_os = "windows")]
fn start_time(pid: u32) -> Option<u64> {
    use windows::Win32::Foundation::{CloseHandle, FILETIME, STILL_ACTIVE};
    use windows::Win32::System::Threading::{GetExitCodeProcess, GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut code = 0u32;
        let (mut created, mut exited) = (FILETIME::default(), FILETIME::default());
        let (mut kernel, mut user) = (FILETIME::default(), FILETIME::default());
        let running = GetExitCodeProcess(process, &mut code).is_ok() && code == STILL_ACTIVE.0 as u32;
        let known = GetProcessTimes(process, &mut created, &mut exited, &mut kernel, &mut user).is_ok();
        let _ = CloseHandle(process);
        (running && known).then_some(((created.dwHighDateTime as u64) << 32) | created.dwLowDateTime as u64)
    }
}

#[cfg(not(any(target_os = "linux", target_os = "windows")))]
fn start_time(_pid: u32) -> Option<u64> {
    None
}

/// Asks a process to close, and ends it if it has not after `patience`.
#[cfg(unix)]
pub fn end(pid: u32, patience: Duration) {
    let Some(started) = start_time(pid) else { return };
    unsafe { libc::kill(pid as i32, libc::SIGTERM) };
    let deadline = std::time::Instant::now() + patience;
    while start_time(pid) == Some(started) {
        if std::time::Instant::now() >= deadline {
            unsafe { libc::kill(pid as i32, libc::SIGKILL) };
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Asks a process to close, and ends it if it has not after `patience`.
#[cfg(windows)]
pub fn end(pid: u32, patience: Duration) {
    use windows::Win32::Foundation::{BOOL, CloseHandle, HWND, LPARAM, WAIT_OBJECT_0};
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE, TerminateProcess, WaitForSingleObject};
    use windows::Win32::UI::WindowsAndMessaging::{EnumWindows, GetWindowThreadProcessId, PostMessageW, WM_CLOSE};

    unsafe extern "system" fn close_window(window: HWND, target: LPARAM) -> BOOL {
        unsafe {
            let mut owner = 0u32;
            GetWindowThreadProcessId(window, Some(&mut owner));
            if owner == target.0 as u32 {
                let _ = PostMessageW(window, WM_CLOSE, None, None);
            }
        }
        BOOL(1)
    }

    unsafe {
        let Ok(process) = OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_TERMINATE, false, pid) else { return };
        let _ = EnumWindows(Some(close_window), LPARAM(pid as isize));
        if WaitForSingleObject(process, patience.as_millis() as u32) != WAIT_OBJECT_0 {
            let _ = TerminateProcess(process, 0);
        }
        let _ = CloseHandle(process);
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    fn file_with(name: &str, text: String) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!("scythe-pid-{}-{}", name, std::process::id()));
        std::fs::write(&path, text).unwrap();
        path
    }

    /// A program that got the pid of an overlay that crashed must not be
    /// taken for the overlay: pressing the menu key would kill it.
    #[test]
    fn test_a_reused_pid_is_not_the_owner() {
        let mut other = std::process::Command::new("sleep").arg("30").spawn().unwrap();
        let started = start_time(other.id()).unwrap();
        let mine = file_with("mine", format!("{} {}", other.id(), started));
        let reused = file_with("reused", format!("{} {}", other.id(), started - 1));
        let old_format = file_with("old", other.id().to_string());
        let found = [&mine, &reused, &old_format].map(|path| other_owner(path));
        let pid = other.id();
        end(pid, Duration::from_secs(5));
        let after_end = other_owner(&mine);
        let _ = other.wait();
        for path in [mine, reused, old_format] {
            let _ = std::fs::remove_file(path);
        }
        assert_eq!(found, [Some(pid), None, None]);
        assert_eq!(after_end, None, "an ended process still counts as running");
    }

    #[test]
    fn test_a_process_does_not_find_itself() {
        let path = file_with("self", String::new());
        claim(&path);
        let found = other_owner(&path);
        let _ = std::fs::remove_file(&path);
        assert_eq!(found, None);
    }
}

//! The desktop session this process belongs to. A daemon started by systemd
//! may be there before the desktop, and outlive it.

use std::collections::BTreeMap;
use std::os::linux::net::SocketAddrExt;
use std::os::unix::net::{SocketAddr, UnixStream};
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Session {
    Wayland,
    X11,
}

pub type Env = BTreeMap<String, String>;

/// What tells a program which session it is in.
const NAMES: [&str; 12] = [
    "WAYLAND_DISPLAY",
    "DISPLAY",
    "XAUTHORITY",
    "XDG_SESSION_TYPE",
    "XDG_SESSION_ID",
    "XDG_SESSION_DESKTOP",
    "XDG_CURRENT_DESKTOP",
    "DESKTOP_SESSION",
    "HYPRLAND_INSTANCE_SIGNATURE",
    "SWAYSOCK",
    "I3SOCK",
    "NIRI_SOCKET",
];

/// This process's session. None if there is none, or none that is running.
pub fn current() -> Option<Session> {
    running(&own_env())
}

fn own_env() -> Env {
    NAMES.iter().filter_map(|name| Some((name.to_string(), std::env::var(name).ok()?))).collect()
}

fn running(env: &Env) -> Option<Session> {
    let session = kind(env)?;
    is_alive(session, env, &crate::ipc::runtime_dir()).then_some(session)
}

/// The display decides, not XDG_SESSION_TYPE: that is "tty" for a compositor
/// started from a console, and missing in many services. X11 would then be a
/// Wayland desktop's Xwayland, whose screen is black.
fn kind(env: &Env) -> Option<Session> {
    let is_set = |name: &str| env.get(name).is_some_and(|value| !value.is_empty());
    let says_wayland = env.get("XDG_SESSION_TYPE").is_some_and(|session| session.eq_ignore_ascii_case("wayland"));
    if is_set("WAYLAND_DISPLAY") || says_wayland {
        Some(Session::Wayland)
    } else if is_set("DISPLAY") {
        Some(Session::X11)
    } else {
        None
    }
}

fn is_alive(session: Session, env: &Env, runtime_dir: &Path) -> bool {
    let value = |name: &str| env.get(name).map(String::as_str).filter(|value| !value.is_empty());
    match session {
        // Only the portal's D-Bus is needed, so no display is no obstacle.
        Session::Wayland => value("WAYLAND_DISPLAY").is_none_or(|display| UnixStream::connect(runtime_dir.join(display)).is_ok()),
        Session::X11 => value("DISPLAY").is_some_and(x_server_answers),
    }
}

/// `display` is ":1" or ":1.0" here, and "host:1" for another machine.
fn x_server_answers(display: &str) -> bool {
    let Some((host, number)) = display.rsplit_once(':') else { return false };
    if !host.is_empty() && host != "unix" {
        return true;
    }
    let path = format!("/tmp/.X11-unix/X{}", number.split('.').next().unwrap_or(number));
    let hidden = SocketAddr::from_abstract_name(&path).and_then(|address| UnixStream::connect_addr(&address));
    hidden.is_ok() || UnixStream::connect(path).is_ok()
}

/// A running session of this user, and the environment programs in it have.
fn find(announced: &Option<Env>) -> Option<Env> {
    if let Some(env) = announced.as_ref().filter(|env| running(env).is_some()) {
        return Some(env.clone());
    }
    let runtime_dir = crate::ipc::runtime_dir();
    let mut sockets = wayland_sockets(&runtime_dir);
    sockets.retain(|socket| UnixStream::connect(socket).is_ok());
    let display = sockets.first()?.file_name()?.to_str()?.to_string();
    let mut env = Env::from([("WAYLAND_DISPLAY".to_string(), display), ("XDG_SESSION_TYPE".to_string(), "wayland".to_string())]);
    if let Some(signature) = hyprland_signature(&runtime_dir) {
        env.insert("HYPRLAND_INSTANCE_SIGNATURE".to_string(), signature);
        env.insert("XDG_CURRENT_DESKTOP".to_string(), "Hyprland".to_string());
    }
    Some(env)
}

fn entries(dir: &Path) -> Vec<PathBuf> {
    let mut entries: Vec<_> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|entry| entry.path()).collect();
    entries.sort();
    entries
}

fn wayland_sockets(runtime_dir: &Path) -> Vec<PathBuf> {
    let is_socket = |path: &PathBuf| {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        name.strip_prefix("wayland-").is_some_and(|number| number.parse::<u32>().is_ok())
    };
    entries(runtime_dir).into_iter().filter(is_socket).collect()
}

fn hyprland_signature(runtime_dir: &Path) -> Option<String> {
    let instance = entries(&runtime_dir.join("hypr")).into_iter().find(|dir| UnixStream::connect(dir.join(".socket.sock")).is_ok())?;
    Some(instance.file_name()?.to_str()?.to_string())
}

/// Desktops tell systemd about their session, for the services in it.
fn systemd_env() -> Option<Env> {
    let answer = Command::new("systemctl").args(["--user", "show-environment"]).stderr(std::process::Stdio::null()).output().ok()?;
    answer.status.success().then(|| parse(&String::from_utf8_lossy(&answer.stdout)))
}

fn parse(text: &str) -> Env {
    text.lines()
        .filter_map(|line| line.split_once('='))
        // Values with unusual characters come as $'...'. None of these are.
        .filter(|(name, value)| NAMES.contains(name) && !value.is_empty() && !value.starts_with("$'"))
        .map(|(name, value)| (name.to_string(), value.to_string()))
        .collect()
}

/// Whether this process has a session that runs, and knows its display.
fn is_complete(own: &Env) -> bool {
    match running(own) {
        Some(Session::Wayland) => own.contains_key("WAYLAND_DISPLAY"),
        Some(Session::X11) => true,
        None => false,
    }
}

/// Whether anything looks like a desktop, before systemd is asked.
fn is_there_any() -> bool {
    Path::new("/tmp/.X11-unix").exists() || !wayland_sockets(&crate::ipc::runtime_dir()).is_empty()
}

/// The session a daemon should change to, if it has none that runs.
///
/// Where there is systemd, only one that it knows. A compositor has its
/// socket a moment before it tells systemd, and a portal that is started in
/// between has no display and stays useless until the user logs out.
pub fn better_env() -> Option<Env> {
    let own = own_env();
    if is_complete(&own) || !is_there_any() {
        return None;
    }
    let announced = systemd_env();
    let found = if announced.is_some() { announced.filter(|env| running(env).is_some()) } else { find(&None) };
    found.filter(|found| *found != own)
}

/// What to tell the user if `is_unannounced`.
pub const UNANNOUNCED: &str = "the desktop has not told systemd that it runs, so the screen cannot be shared. \
     Have it run at its start: dbus-update-activation-environment --systemd WAYLAND_DISPLAY XDG_CURRENT_DESKTOP";

/// Whether there is a Wayland desktop that systemd does not know. Portals
/// start through systemd, so they do not find it either.
pub fn is_unannounced() -> bool {
    let runs = wayland_sockets(&crate::ipc::runtime_dir()).iter().any(|socket| UnixStream::connect(socket).is_ok());
    runs && systemd_env().is_some_and(|env| running(&env).is_none())
}

/// Every name of a session, with its value or None to unset it.
pub fn changes(env: &Env) -> impl Iterator<Item = (&'static str, Option<&String>)> {
    NAMES.into_iter().map(|name| (name, env.get(name)))
}

/// Fills in the session for a program started without it. For the start of
/// the program only, before there are threads.
pub fn complete_env() {
    let own = own_env();
    if is_complete(&own) || !is_there_any() {
        return;
    }
    let Some(found) = find(&systemd_env()) else { return };
    for (name, value) in changes(&found) {
        match value {
            Some(value) => unsafe { std::env::set_var(name, value) },
            None => unsafe { std::env::remove_var(name) },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(values: &[(&str, &str)]) -> Env {
        values.iter().map(|(name, value)| (name.to_string(), value.to_string())).collect()
    }

    /// Sway started from a console: Xwayland's black screen was recorded.
    #[test]
    fn test_the_display_decides_what_the_session_is() {
        let tty = [("XDG_SESSION_TYPE", "tty"), ("WAYLAND_DISPLAY", "wayland-1"), ("DISPLAY", ":0")];
        assert_eq!(kind(&env(&tty)), Some(Session::Wayland));
        assert_eq!(kind(&env(&tty[1..])), Some(Session::Wayland), "no session type");
        assert_eq!(kind(&env(&[("XDG_SESSION_TYPE", "wayland")])), Some(Session::Wayland), "only the portal is needed");
        assert_eq!(kind(&env(&[("XDG_SESSION_TYPE", "x11"), ("DISPLAY", ":0")])), Some(Session::X11));
        assert_eq!(kind(&env(&[("DISPLAY", ":0"), ("WAYLAND_DISPLAY", "")])), Some(Session::X11));
        assert_eq!(kind(&env(&[("XDG_SESSION_TYPE", "tty")])), None);
    }

    /// The socket's file outlives a compositor that crashed.
    #[test]
    fn test_a_session_that_ended_does_not_count() {
        let dir = std::env::temp_dir().join(format!("scythe-session-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let wayland = env(&[("WAYLAND_DISPLAY", "wayland-7")]);
        let listener = std::os::unix::net::UnixListener::bind(dir.join("wayland-7")).unwrap();
        std::fs::write(dir.join("wayland-7.lock"), "").unwrap();
        let (found, before) = (wayland_sockets(&dir), is_alive(Session::Wayland, &wayland, &dir));
        drop(listener);
        let after = is_alive(Session::Wayland, &wayland, &dir);
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(found, [dir.join("wayland-7")]);
        assert!(before);
        assert!(!after, "a dead compositor counts as running");
        assert!(!x_server_answers(":98765"));
    }

    #[test]
    fn test_only_the_session_is_taken_from_systemd() {
        let text = "HOME=/home/me\nWAYLAND_DISPLAY=wayland-1\nXDG_CURRENT_DESKTOP=ubuntu:GNOME\nI3SOCK=$'a b'\nPATH=/bin\n";
        assert_eq!(parse(text), env(&[("WAYLAND_DISPLAY", "wayland-1"), ("XDG_CURRENT_DESKTOP", "ubuntu:GNOME")]));
    }
}

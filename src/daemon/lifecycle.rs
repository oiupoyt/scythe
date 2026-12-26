//! Stopping, restarting, and noticing that the power cable was pulled.

use super::ipc_server::Request;
use super::state::{DaemonState, Phase};
use crate::config::ScytheConfig;
use crate::ipc::Command;
use crossbeam_channel::{Receiver, Sender, bounded};
use std::sync::Arc;
use std::time::Duration;

/// Carries the sender on which the recorder reports that every file is
/// finished.
pub(super) type ShutdownSender = Sender<Sender<()>>;

/// Upper bound on how long shutdown waits for the recorder. The faststart
/// rewrite of a multi-gigabyte recording can take tens of seconds.
const SHUTDOWN_FINALIZE_LIMIT: Duration = Duration::from_secs(60);

/// Waits for the recorder thread to confirm that recordings are finalized.
/// Returns false if it did not answer within `limit`.
fn wait_for_shutdown_ack(ack: &Receiver<()>, limit: Duration) -> bool {
    ack.recv_timeout(limit).is_ok()
}

/// Asks the recorder to finalize everything, waits for it, then exits.
/// Used by StopDaemon, SIGINT and SIGTERM.
pub(super) fn shut_down(state: &DaemonState, recorder: &ShutdownSender, reason: &str) -> ! {
    println!("{}: finalizing recordings before exit...", reason);
    #[cfg(target_os = "linux")]
    crate::hotkey_binding::stop();
    finish_files(state, recorder);
    #[cfg(unix)]
    let _ = std::fs::remove_file(crate::ipc::get_socket_path());
    #[cfg(windows)]
    let _ = std::fs::remove_file(crate::ipc::get_ipc_port_path());
    std::process::exit(0);
}

/// Has the recorder finish every file, if there is a recorder yet.
fn finish_files(state: &DaemonState, recorder: &ShutdownSender) {
    if matches!(state.phase(), Phase::Starting | Phase::Failed) {
        return;
    }
    let (ack_tx, ack_rx) = bounded(1);
    if recorder.send(ack_tx).is_err() || !wait_for_shutdown_ack(&ack_rx, SHUTDOWN_FINALIZE_LIMIT) {
        eprintln!("Recorder did not confirm finalize within {:?}; exiting anyway.", SHUTDOWN_FINALIZE_LIMIT);
    }
}

/// The desktop is gone. Finishes the files and starts over, to wait for the
/// next one.
#[cfg(target_os = "linux")]
pub(super) fn start_over(state: &DaemonState, recorder: &ShutdownSender) -> ! {
    println!("The desktop session ended.");
    finish_files(state, recorder);
    run_in_session(&crate::session::Env::new())
}

/// Runs this daemon again as a part of a session.
#[cfg(target_os = "linux")]
pub(super) fn run_in_session(env: &crate::session::Env) -> ! {
    run_again(|cmd| {
        for (name, value) in crate::session::changes(env) {
            match value {
                Some(value) => cmd.env(name, value),
                None => cmd.env_remove(name),
            };
        }
    })
}

/// Puts a new daemon in the place of this one, in the same process: systemd
/// notices nothing, and there is no moment with two of them.
#[cfg(unix)]
fn run_again(prepare: impl FnOnce(&mut std::process::Command)) -> ! {
    use std::os::unix::process::CommandExt;
    let mut cmd = crate::platform::self_command();
    cmd.args(daemon_restart_args(std::env::args().skip(1)));
    prepare(&mut cmd);
    eprintln!("Could not start again: {}", cmd.exec());
    std::process::exit(1);
}

/// Shuts down on Ctrl+C, and on the SIGTERM that `systemctl --user stop`,
/// logout and install.sh send.
pub(super) async fn shut_down_on_signal(state: Arc<DaemonState>, recorder: ShutdownSender) {
    #[cfg(unix)]
    let reason = {
        use tokio::signal::unix::{SignalKind, signal};
        match signal(SignalKind::terminate()) {
            Ok(mut term) => tokio::select! {
                _ = tokio::signal::ctrl_c() => "Received SIGINT",
                _ = term.recv() => "Received SIGTERM",
            },
            Err(_) => {
                let _ = tokio::signal::ctrl_c().await;
                "Received SIGINT"
            }
        }
    };
    #[cfg(not(unix))]
    let reason = {
        let _ = tokio::signal::ctrl_c().await;
        "Received Ctrl+C"
    };
    // The wait blocks, so it runs off the async runtime.
    let _ = tokio::task::spawn_blocking(move || shut_down(&state, &recorder, reason)).await;
}

/// Arguments for re-launching this daemon after a capture-settings change.
///
/// current_exe() resolves the scythe-daemon symlink to the plain `scythe`
/// binary, so the invocation name no longer selects daemon mode and the
/// `daemon` subcommand has to be passed explicitly. Mock mode is carried
/// over; nothing else from the original command line is.
fn daemon_restart_args(current: impl Iterator<Item = String>) -> Vec<String> {
    let mut out = vec!["daemon".to_string()];
    if current.into_iter().any(|a| a == "--mock") {
        out.push("--mock".to_string());
    }
    out
}

/// Starts a new daemon in place of this one.
#[cfg(unix)]
pub(super) fn restart() -> ! {
    println!("Restarting the daemon for a new capture session...");
    run_again(|_| {})
}

/// Starts a new daemon in place of this one.
#[cfg(not(unix))]
pub(super) fn restart() -> ! {
    println!("Restarting the daemon for a new capture session...");
    let mut cmd = crate::platform::self_command();
    crate::platform::spawn_detached(cmd.args(daemon_restart_args(std::env::args().skip(1))));
    std::thread::sleep(Duration::from_millis(150));
    std::process::exit(0);
}

/// Has systemd restart the daemon, if it runs as a service. For other
/// programs only: the daemon itself uses `restart`.
#[cfg(unix)]
pub(super) fn restart_service() -> bool {
    let systemctl = |args: &[&str]| {
        let mut cmd = std::process::Command::new("systemctl");
        cmd.arg("--user").args(args);
        cmd
    };
    let ours = systemctl(&["is-active", "--quiet", "scythe-daemon.service"]).status().is_ok_and(|status| status.success());
    if ours {
        let _ = systemctl(&["restart", "scythe-daemon.service"]).spawn();
        std::thread::sleep(Duration::from_millis(100));
    }
    ours
}

#[cfg(not(unix))]
pub(super) fn restart_service() -> bool {
    false
}

/// Tells the recorder when the power cable is plugged in or pulled.
pub(super) fn spawn_power_watcher(requests: Sender<Request>) {
    std::thread::spawn(move || {
        let mut connected = ScytheConfig::is_ac_power_connected();
        loop {
            std::thread::sleep(Duration::from_secs(1));
            let now = ScytheConfig::is_ac_power_connected();
            if now != connected {
                connected = now;
                let _ = requests.send(Request::from(Command::PowerStateChanged(now)));
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Shutdown must wait for the recorder to report that the recording
    /// file is finalized, however long the faststart rewrite takes. A fixed
    /// 350 ms sleep cut long recordings off mid-rewrite.
    #[test]
    fn test_shutdown_waits_for_finalize_ack() {
        let (ack_tx, ack_rx) = crossbeam_channel::bounded::<()>(1);
        std::thread::spawn(move || {
            // A long recording: the moov rewrite takes over a second.
            std::thread::sleep(std::time::Duration::from_millis(1200));
            let _ = ack_tx.send(());
        });
        let started = std::time::Instant::now();
        let finalized = wait_for_shutdown_ack(&ack_rx, std::time::Duration::from_secs(30));
        assert!(finalized, "shutdown gave up before the recorder finished");
        assert!(started.elapsed() >= std::time::Duration::from_millis(1100), "returned before the ack");
    }

    /// A recorder that never answers (wedged encoder) must not keep the
    /// daemon alive forever: the wait has an upper bound.
    #[test]
    fn test_shutdown_wait_is_bounded() {
        let (_ack_tx, ack_rx) = crossbeam_channel::bounded::<()>(1);
        let started = std::time::Instant::now();
        let finalized = wait_for_shutdown_ack(&ack_rx, std::time::Duration::from_millis(300));
        assert!(!finalized);
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
    }

    fn args(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    /// current_exe() resolves the scythe-daemon symlink to the plain
    /// `scythe` binary, and multicall dispatch only runs the daemon when told
    /// to. Relaunching it with no arguments started the UI client instead,
    /// so a capture-settings change killed the daemon outside systemd.
    #[test]
    fn test_restart_relaunches_as_daemon() {
        let a = daemon_restart_args(args(&[]).into_iter());
        assert_eq!(a.first().map(String::as_str), Some("daemon"), "restart args: {:?}", a);
    }

    /// A daemon started in mock mode must come back in mock mode.
    #[test]
    fn test_restart_keeps_mock_mode() {
        let a = daemon_restart_args(args(&["daemon", "--mock"]).into_iter());
        assert!(a.iter().any(|x| x == "--mock"), "restart args: {:?}", a);
        assert_eq!(a.iter().filter(|x| x.as_str() == "daemon").count(), 1);
    }

    /// Nothing else from the original command line is forwarded.
    #[test]
    fn test_restart_drops_unrelated_args() {
        let a = daemon_restart_args(args(&["--daemon", "--something-else"]).into_iter());
        assert_eq!(a, args(&["daemon"]));
    }
}

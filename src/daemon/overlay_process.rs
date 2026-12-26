//! Keeps the overlay loaded. It waits hidden, so a hotkey shows it at once.

use std::time::{Duration, Instant};

/// An overlay that ran this long did start properly.
const SETTLED: Duration = Duration::from_secs(60);
/// Crashes in a row before it is left alone.
const MOST_CRASHES: u32 = 4;

/// Starts the overlay once, however often this is called, and again when it
/// crashes.
pub(super) fn keep_running() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        std::thread::spawn(|| {
            let mut crashes = 0;
            loop {
                let started = Instant::now();
                let status = crate::platform::self_command().arg("overlay").stdin(std::process::Stdio::null()).status();
                let ended_well = status.as_ref().is_ok_and(|status| status.success());
                let Some(wait) = wait_before_next(&mut crashes, started.elapsed(), ended_well) else {
                    if !ended_well {
                        eprintln!("The overlay does not stay up ({:?}); it is started again when it is opened", status);
                    }
                    return;
                };
                std::thread::sleep(wait);
            }
        });
    });
}

/// How long to wait before the overlay is started again. None leaves it: it
/// was closed, or another one is running, or it never works here.
fn wait_before_next(crashes: &mut u32, ran: Duration, ended_well: bool) -> Option<Duration> {
    if ended_well {
        return None;
    }
    *crashes = if ran >= SETTLED { 1 } else { *crashes + 1 };
    (*crashes < MOST_CRASHES).then(|| Duration::from_secs(1 << (*crashes - 1)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_a_crash_is_repaired_but_not_for_ever() {
        let mut crashes = 0;
        let quick = Duration::from_millis(100);
        let waits: Vec<_> = (0..4).map(|_| wait_before_next(&mut crashes, quick, false).map(|wait| wait.as_secs())).collect();
        assert_eq!(waits, [Some(1), Some(2), Some(4), None]);
        // One that ran for an hour in between works after all.
        assert_eq!(wait_before_next(&mut crashes, Duration::from_secs(3600), false), Some(Duration::from_secs(1)));
    }

    #[test]
    fn test_an_overlay_that_was_closed_stays_closed() {
        assert_eq!(wait_before_next(&mut 0, Duration::from_secs(5), true), None);
    }
}

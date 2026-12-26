//! Keeps the hotkeys of the config bound, whatever happens to the desktop.

use super::{Answer, Binder, by_hand, problem, wanted};
use crate::config::ScytheConfig;
use crate::hotkey::HotkeyAction;
use crate::ipc::HotkeyProblem;
use crossbeam_channel::{Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

pub(super) enum Message {
    Settings(Box<ScytheConfig>),
    /// The compositor read its config again, which drops every bind.
    Dropped,
    /// The other side is gone.
    Lost,
    /// What the user said about the hotkeys, or what the desktop did.
    Refused(Vec<super::Refusal>),
    Stop(Sender<()>),
}

pub(super) type Open = Box<dyn FnMut() -> Result<Box<dyn Binder>, String> + Send>;

/// How long to wait before looking for a way again. A session that has just
/// begun may not be complete, and a compositor can be restarted. After the
/// last one only a changed setting leads to another try.
const RETRIES: [Duration; 6] = [
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(4),
    Duration::from_secs(8),
    Duration::from_secs(15),
    Duration::from_secs(30),
];

pub(super) struct Service {
    config: ScytheConfig,
    open: Open,
    binder: Option<Box<dyn Binder>>,
    problems: Arc<Mutex<Vec<HotkeyProblem>>>,
    retries: &'static [Duration],
}

impl Service {
    pub(super) fn new(config: ScytheConfig, open: Open, problems: Arc<Mutex<Vec<HotkeyProblem>>>) -> Self {
        Self { config, open, binder: None, problems, retries: &RETRIES }
    }

    pub(super) fn run(self, _inbox: &Receiver<Message>) {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossbeam_channel::{bounded, unbounded};

    type Log = Arc<Mutex<Vec<String>>>;

    /// Writes down what it is asked to do.
    struct FakeBinder {
        log: Log,
        refuses: Vec<HotkeyAction>,
        asks_the_user: bool,
    }

    impl Binder for FakeBinder {
        fn bind(&mut self, hotkeys: &[super::super::Hotkey]) -> Answer {
            let keys: Vec<_> = hotkeys.iter().map(|hotkey| hotkey.text.as_str()).collect();
            self.log.lock().unwrap().push(format!("bind {}", keys.join(" ")));
            if self.asks_the_user {
                return Answer::Later;
            }
            Answer::Done(self.refuses.iter().map(|action| (*action, "taken".to_string())).collect())
        }

        fn unbind(&mut self) {
            self.log.lock().unwrap().push("unbind".to_string());
        }

        fn forget(&mut self) {
            self.log.lock().unwrap().push("forget".to_string());
        }
    }

    struct Bench {
        log: Log,
        problems: Arc<Mutex<Vec<HotkeyProblem>>>,
        messages: Sender<Message>,
    }

    impl Bench {
        /// A running service whose `n`th try to find a way fails if
        /// `fails(n)`.
        fn new(refuses: Vec<HotkeyAction>, asks_the_user: bool, fails: impl Fn(usize) -> bool + Send + 'static) -> Self {
            let (log, problems) = (Log::default(), Arc::<Mutex<Vec<HotkeyProblem>>>::default());
            let (messages, inbox) = unbounded();
            let opened = Arc::clone(&log);
            let mut tries = 0;
            let open: Open = Box::new(move || {
                tries += 1;
                opened.lock().unwrap().push("open".to_string());
                if fails(tries) {
                    return Err("nothing here".to_string());
                }
                Ok(Box::new(FakeBinder { log: Arc::clone(&opened), refuses: refuses.clone(), asks_the_user }))
            });
            let mut service = Service::new(menu_on("Alt+Z"), open, Arc::clone(&problems));
            service.retries = &[Duration::from_millis(10), Duration::from_millis(10)];
            std::thread::spawn(move || service.run(&inbox));
            Self { log, problems, messages }
        }

        /// Sends a message, stops the service and returns what it did.
        fn after(self, messages: impl IntoIterator<Item = Message>) -> (Vec<String>, Vec<HotkeyProblem>) {
            for message in messages {
                let _ = self.messages.send(message);
            }
            let problems = self.problems_once_settled();
            let (done, stopped) = bounded(1);
            let _ = self.messages.send(Message::Stop(done));
            assert!(stopped.recv_timeout(Duration::from_secs(5)).is_ok(), "stopping was not confirmed");
            let log = self.log.lock().unwrap().clone();
            (log, problems)
        }

        fn problems_once_settled(&self) -> Vec<HotkeyProblem> {
            std::thread::sleep(Duration::from_millis(150));
            self.problems.lock().unwrap().clone()
        }
    }

    fn menu_on(hotkey: &str) -> ScytheConfig {
        let mut config = ScytheConfig::default();
        for action in HotkeyAction::ALL {
            action.hotkey(&mut config).clear();
        }
        config.menu_hotkey = hotkey.into();
        config
    }

    #[test]
    fn test_hotkeys_are_bound_at_start_and_given_back_at_the_end() {
        let (log, problems) = Bench::new(vec![], false, |_| false).after([]);
        assert_eq!(log, ["open", "bind Alt+Z", "unbind"]);
        assert!(problems.is_empty());
    }

    #[test]
    fn test_a_changed_setting_binds_the_new_key() {
        let (log, _) = Bench::new(vec![], false, |_| false).after([Message::Settings(Box::new(menu_on("Alt+X")))]);
        assert_eq!(log, ["open", "bind Alt+Z", "bind Alt+X", "unbind"]);
    }

    #[test]
    fn test_binds_come_back_after_the_compositor_dropped_them() {
        let (log, _) = Bench::new(vec![], false, |_| false).after([Message::Dropped]);
        assert_eq!(log, ["open", "bind Alt+Z", "forget", "bind Alt+Z", "unbind"]);
    }

    #[test]
    fn test_a_refused_hotkey_is_a_problem_with_a_reason() {
        let (_, problems) = Bench::new(vec![HotkeyAction::Menu], false, |_| false).after([]);
        assert_eq!(problems, [problem(HotkeyAction::Menu, "Alt+Z", "taken".into())]);
    }

    /// The portal's dialog can stay open for minutes.
    #[test]
    fn test_an_answer_that_comes_later_counts() {
        let refused = Message::Refused(vec![(HotkeyAction::Menu, "not allowed".to_string())]);
        let (log, problems) = Bench::new(vec![], true, |_| false).after([refused]);
        assert_eq!(problems, [problem(HotkeyAction::Menu, "Alt+Z", "not allowed".into())]);
        assert_eq!(log, ["open", "bind Alt+Z", "unbind"]);
    }

    /// At login the daemon can be faster than the desktop.
    #[test]
    fn test_a_desktop_that_is_not_ready_is_tried_again() {
        let (log, problems) = Bench::new(vec![], false, |n| n < 3).after([]);
        assert_eq!(log, ["open", "open", "open", "bind Alt+Z", "unbind"]);
        assert!(problems.is_empty(), "{:?}", problems);
    }

    #[test]
    fn test_a_restarted_compositor_gets_the_hotkeys_again() {
        let (log, _) = Bench::new(vec![], false, |n| n == 2).after([Message::Lost]);
        assert_eq!(log, ["open", "bind Alt+Z", "open", "open", "bind Alt+Z", "unbind"]);
    }

    /// A desktop without any way must not be asked for ever, and the user
    /// has to learn what to do.
    #[test]
    fn test_a_desktop_without_hotkeys_says_what_to_bind_by_hand() {
        let (log, problems) = Bench::new(vec![], false, |_| true).after([]);
        assert_eq!(log, ["open", "open", "open"]);
        assert_eq!(problems.len(), 1);
        assert!(problems[0].reason.contains("scythe --menu"), "{}", problems[0].reason);
    }

    /// A config with nothing set must not open a permission dialog.
    #[test]
    fn test_no_hotkeys_need_no_permission() {
        let (log, _) = Bench::new(vec![], false, |_| false).after([Message::Settings(Box::new(menu_on("")))]);
        assert_eq!(log, ["open", "bind Alt+Z", "unbind", "unbind"]);
    }
}

//! Copy and paste. Connected on first use: most sessions never need it.

use arboard::Clipboard;
use std::cell::RefCell;

thread_local! {
    static CLIPBOARD: RefCell<Option<Clipboard>> = const { RefCell::new(None) };
}

fn with<T>(act: impl FnOnce(&mut Clipboard) -> Result<T, arboard::Error>) -> Option<T> {
    CLIPBOARD.with_borrow_mut(|clipboard| {
        if clipboard.is_none() {
            *clipboard = Clipboard::new().ok();
        }
        act(clipboard.as_mut()?).ok()
    })
}

pub(super) fn copy(text: String) {
    with(|clipboard| clipboard.set_text(text));
}

pub(super) fn paste() -> Option<String> {
    with(Clipboard::get_text)
}

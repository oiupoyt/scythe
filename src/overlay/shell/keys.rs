//! Key symbols as egui keys. Wayland and X11 use the same numbers.

use super::canvas::Canvas;
use egui::Key;

/// Hands a key to egui. Copy, cut and paste become what egui wants for them,
/// with the clipboard read here because egui cannot.
pub(super) fn deliver(canvas: &mut Canvas, key: Option<Key>, text: Option<&str>, pressed: bool, repeat: bool) {
    if pressed && canvas.modifiers().ctrl {
        match key {
            Some(Key::C) => return canvas.push(egui::Event::Copy),
            Some(Key::X) => return canvas.push(egui::Event::Cut),
            Some(Key::V) => {
                if let Some(text) = crate::overlay::clipboard::paste() {
                    canvas.push(egui::Event::Paste(text));
                }
                return;
            }
            _ => {}
        }
    }
    canvas.key(key, text, pressed, repeat);
}

const LETTERS: [Key; 26] = [
    Key::A, Key::B, Key::C, Key::D, Key::E, Key::F, Key::G, Key::H, Key::I, Key::J, Key::K, Key::L, Key::M, Key::N, Key::O,
    Key::P, Key::Q, Key::R, Key::S, Key::T, Key::U, Key::V, Key::W, Key::X, Key::Y, Key::Z,
];
const DIGITS: [Key; 10] =
    [Key::Num0, Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5, Key::Num6, Key::Num7, Key::Num8, Key::Num9];
const FUNCTION: [Key; 24] = [
    Key::F1, Key::F2, Key::F3, Key::F4, Key::F5, Key::F6, Key::F7, Key::F8, Key::F9, Key::F10, Key::F11, Key::F12, Key::F13,
    Key::F14, Key::F15, Key::F16, Key::F17, Key::F18, Key::F19, Key::F20, Key::F21, Key::F22, Key::F23, Key::F24,
];

pub(super) fn from_symbol(symbol: u32) -> Option<Key> {
    let nth = |keys: &[Key], first: u32| keys.get((symbol - first) as usize).copied();
    match symbol {
        0x61..=0x7a => nth(&LETTERS, 0x61),
        0x41..=0x5a => nth(&LETTERS, 0x41),
        0x30..=0x39 => nth(&DIGITS, 0x30),
        0xffb0..=0xffb9 => nth(&DIGITS, 0xffb0),
        0xffbe..=0xffd5 => nth(&FUNCTION, 0xffbe),
        0xff08 => Some(Key::Backspace),
        // Shift and Tab give a symbol of their own.
        0xff09 | 0xfe20 => Some(Key::Tab),
        0xff0d | 0xff8d => Some(Key::Enter),
        0xff1b => Some(Key::Escape),
        0xff50 | 0xff95 => Some(Key::Home),
        0xff51 | 0xff96 => Some(Key::ArrowLeft),
        0xff52 | 0xff97 => Some(Key::ArrowUp),
        0xff53 | 0xff98 => Some(Key::ArrowRight),
        0xff54 | 0xff99 => Some(Key::ArrowDown),
        0xff55 | 0xff9a => Some(Key::PageUp),
        0xff56 | 0xff9b => Some(Key::PageDown),
        0xff57 | 0xff9c => Some(Key::End),
        0xff63 | 0xff9e => Some(Key::Insert),
        0xffff | 0xff9f => Some(Key::Delete),
        0x20 => Some(Key::Space),
        0x2b | 0xffab => Some(Key::Plus),
        0x2c => Some(Key::Comma),
        0x2d | 0xffad => Some(Key::Minus),
        0x2e | 0xffae => Some(Key::Period),
        0x2f | 0xffaf => Some(Key::Slash),
        0x3a => Some(Key::Colon),
        0x3b => Some(Key::Semicolon),
        0x3d => Some(Key::Equals),
        0x27 => Some(Key::Quote),
        0x5b => Some(Key::OpenBracket),
        0x5c => Some(Key::Backslash),
        0x5d => Some(Key::CloseBracket),
        0x60 => Some(Key::Backtick),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_symbols_become_the_keys_they_name() {
        for (symbol, key) in [(0x61, Key::A), (0x5a, Key::Z), (0x39, Key::Num9), (0xffc9, Key::F12), (0xfe20, Key::Tab), (0xff8d, Key::Enter)] {
            assert_eq!(from_symbol(symbol), Some(key), "{:#x}", symbol);
        }
        // Shift alone, and an e with an accent.
        assert_eq!((from_symbol(0xffe1), from_symbol(0xe9)), (None, None));
    }
}

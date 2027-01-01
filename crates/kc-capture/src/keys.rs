//! Key names and the privacy rule: plain typing is never named.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Mods { pub ctrl: bool, pub alt: bool, pub shift: bool, pub win: bool, /// Right Alt, which is AltGr on many layouts.
    pub ralt: bool }

#[derive(Clone, Debug, PartialEq)]
pub enum Key { /// Say only that typing happened.
    Text, Named(Vec<String>), Ignore }

/// `oem` is the character the current layout prints on a punctuation key.
pub fn classify(vk: u32, m: Mods, oem: Option<char>) -> Key {
    if is_modifier(vk) { return Key::Ignore; }
    let typing = is_typing(vk);
    // AltGr (reported as Ctrl+Right Alt) and Alt+numpad codes both type characters.
    let types_char = typing && ((m.ctrl && m.ralt) || (m.alt && !m.ctrl && !m.win && (0x60..=0x69).contains(&vk)));
    if typing && (types_char || !(m.ctrl || m.alt || m.win)) { return Key::Text; }
    let Some(name) = name(vk, oem) else { return if typing { Key::Text } else { Key::Ignore } };
    let mut k: Vec<String> = [(m.ctrl, "Ctrl"), (m.win, "Win"), (m.alt, "Alt"), (m.shift, "Shift")].iter().filter(|x| x.0).map(|x| x.1.to_string()).collect();
    k.push(name);
    Key::Named(k)
}
pub fn is_modifier(vk: u32) -> bool { matches!(vk, 0x10 | 0x11 | 0x12 | 0x14 | 0x5B | 0x5C | 0x90 | 0x91 | 0xA0..=0xA5) }
pub fn is_oem(vk: u32) -> bool { matches!(vk, 0xBA..=0xC0 | 0xDB..=0xDF | 0xE2) }
/// Keys that put a character into text, plus injected Unicode and input-method keys.
fn is_typing(vk: u32) -> bool { matches!(vk, 0x20 | 0x30..=0x39 | 0x41..=0x5A | 0x60..=0x6F | 0xE5 | 0xE7) || is_oem(vk) }

fn name(vk: u32, oem: Option<char>) -> Option<String> {
    let s = match vk {
        0x08 => "Backspace", 0x09 => "Tab", 0x0D => "Enter", 0x1B => "Esc", 0x20 => "Space", 0x21 => "PageUp", 0x22 => "PageDown", 0x23 => "End", 0x24 => "Home",
        0x25 => "Left", 0x26 => "Up", 0x27 => "Right", 0x28 => "Down", 0x2C => "PrintScreen", 0x2D => "Insert", 0x2E => "Delete", 0x5D => "Menu", 0x13 => "Pause",
        0x6A => "*", 0x6B => "+", 0x6D => "-", 0x6E => ".", 0x6F => "/",
        0xAD => "Mute", 0xAE => "VolumeDown", 0xAF => "VolumeUp", 0xB0 => "NextTrack", 0xB1 => "PreviousTrack", 0xB3 => "PlayPause",
        0x30..=0x39 | 0x41..=0x5A => return char::from_u32(vk).map(String::from),
        0x60..=0x69 => return Some((vk - 0x60).to_string()),
        0x70..=0x87 => return Some(format!("F{}", vk - 0x6F)),
        _ if is_oem(vk) => return oem.filter(|c| !c.is_control()).map(|c| c.to_uppercase().collect()),
        _ => return None,
    };
    Some(s.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn n(k: &[&str]) -> Key { Key::Named(k.iter().map(|s| s.to_string()).collect()) }
    const NONE: Mods = Mods { ctrl: false, alt: false, shift: false, win: false, ralt: false };
    #[test]
    fn typing_is_never_named() {
        for vk in (0x30..=0x39).chain(0x41..=0x5A).chain(0x60..=0x6F).chain(0xBA..=0xC0).chain([0x20, 0xE5, 0xE7, 0xE2]) {
            assert_eq!(classify(vk, NONE, Some('x')), Key::Text, "{vk:x}");
            assert_eq!(classify(vk, Mods { shift: true, ..NONE }, Some('x')), Key::Text, "{vk:x}");
            assert_eq!(classify(vk, Mods { ctrl: true, alt: true, ralt: true, ..NONE }, Some('x')), Key::Text, "AltGr {vk:x}");
        }
        assert_eq!(classify(0x64, Mods { alt: true, ..NONE }, None), Key::Text);
    }
    #[test]
    fn shortcuts_are_named() {
        assert_eq!(classify(0x50, Mods { ctrl: true, shift: true, ..NONE }, None), n(&["Ctrl", "Shift", "P"]));
        assert_eq!(classify(0xBC, Mods { ctrl: true, ..NONE }, Some(',')), n(&["Ctrl", ","]));
        assert_eq!(classify(0x09, Mods { alt: true, ralt: true, ..NONE }, None), n(&["Alt", "Tab"]));
        assert_eq!(classify(0x20, Mods { ctrl: true, ..NONE }, None), n(&["Ctrl", "Space"]));
        assert_eq!(classify(0x74, NONE, None), n(&["F5"]));
        assert_eq!(classify(0x0D, NONE, None), n(&["Enter"]));
        assert_eq!(classify(0x27, Mods { shift: true, ..NONE }, None), n(&["Shift", "Right"]));
        assert_eq!(classify(0xA2, NONE, None), Key::Ignore);
    }
}

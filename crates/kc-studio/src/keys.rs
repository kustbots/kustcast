//! Key names ("Ctrl", "S", "Enter", "F5") to what Windows and the DevTools protocol want.
use anyhow::{bail, Result};

#[derive(Clone, Debug, PartialEq)]
pub struct Key {
    /// Name used in telemetry and the key overlay.
    pub label: String,
    /// DOM `KeyboardEvent.key` / `.code`.
    pub dom_key: String,
    pub code: String,
    pub vk: u16,
}
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Mods { pub ctrl: bool, pub alt: bool, pub shift: bool, pub win: bool }
impl Mods {
    pub fn cdp(&self) -> u32 { self.alt as u32 | (self.ctrl as u32) << 1 | (self.win as u32) << 2 | (self.shift as u32) << 3 }
    /// Ctrl, Alt or Win is down, so this is a shortcut and not typing.
    pub fn command(&self) -> bool { self.ctrl || self.alt || self.win }
}
#[derive(Clone, Debug, PartialEq)]
pub struct Chord { pub mods: Mods, pub keys: Vec<Key> }
impl Chord {
    /// Names in press order.
    pub fn labels(&self) -> Vec<String> {
        let m = self.mods;
        [(m.ctrl, "Ctrl"), (m.win, "Win"), (m.alt, "Alt"), (m.shift, "Shift")].into_iter().filter(|p| p.0).map(|p| p.1.to_string())
            .chain(self.keys.iter().map(|k| k.label.clone())).collect()
    }
    /// A printable key without Ctrl/Alt/Win: must never be logged by name.
    pub fn is_typing(&self) -> bool { !self.mods.command() && self.keys.iter().any(|k| k.dom_key.chars().count() == 1) }
}

const NAMED: [(&str, &str, &str, &str, u16); 21] = [
    ("enter", "Enter", "Enter", "Enter", 0x0D), ("return", "Enter", "Enter", "Enter", 0x0D), ("tab", "Tab", "Tab", "Tab", 0x09),
    ("esc", "Esc", "Escape", "Escape", 0x1B), ("escape", "Esc", "Escape", "Escape", 0x1B), ("backspace", "Backspace", "Backspace", "Backspace", 0x08),
    ("delete", "Delete", "Delete", "Delete", 0x2E), ("del", "Delete", "Delete", "Delete", 0x2E), ("insert", "Insert", "Insert", "Insert", 0x2D),
    ("home", "Home", "Home", "Home", 0x24), ("end", "End", "End", "End", 0x23), ("pageup", "PageUp", "PageUp", "PageUp", 0x21),
    ("pagedown", "PageDown", "PageDown", "PageDown", 0x22), ("left", "Left", "ArrowLeft", "ArrowLeft", 0x25), ("right", "Right", "ArrowRight", "ArrowRight", 0x27),
    ("up", "Up", "ArrowUp", "ArrowUp", 0x26), ("down", "Down", "ArrowDown", "ArrowDown", 0x28), ("space", "Space", " ", "Space", 0x20),
    ("plus", "+", "+", "Equal", 0xBB), ("minus", "-", "-", "Minus", 0xBD), ("menu", "Menu", "ContextMenu", "ContextMenu", 0x5D)];
const PUNCT: [(char, char, &str, u16); 11] = [(';', ':', "Semicolon", 0xBA), ('=', '+', "Equal", 0xBB), (',', '<', "Comma", 0xBC), ('-', '_', "Minus", 0xBD),
    ('.', '>', "Period", 0xBE), ('/', '?', "Slash", 0xBF), ('`', '~', "Backquote", 0xC0), ('[', '{', "BracketLeft", 0xDB), ('\\', '|', "Backslash", 0xDC),
    (']', '}', "BracketRight", 0xDD), ('\'', '"', "Quote", 0xDE)];

/// Key that produces this character on a US layout, and whether Shift is needed. None for anything else.
pub fn for_char(c: char) -> Option<(Key, bool)> {
    let key = |code: String, vk: u16| Key { label: c.to_uppercase().to_string(), dom_key: c.to_string(), code, vk };
    if c == '\n' { return Some((named("enter").unwrap(), false)); }
    if c == '\t' { return Some((named("tab").unwrap(), false)); }
    if c == ' ' { return Some((named("space").unwrap(), false)); }
    if c.is_ascii_alphabetic() { let u = c.to_ascii_uppercase(); return Some((key(format!("Key{u}"), u as u16), c.is_ascii_uppercase())); }
    if c.is_ascii_digit() { return Some((key(format!("Digit{c}"), c as u16), false)); }
    if let Some(i) = ")!@#$%^&*(".find(c) { return Some((key(format!("Digit{i}"), 0x30 + i as u16), true)); }
    PUNCT.iter().find(|p| p.0 == c || p.1 == c).map(|p| (key(p.2.into(), p.3), p.1 == c))
}
fn named(s: &str) -> Option<Key> {
    NAMED.iter().find(|n| n.0 == s).map(|n| Key { label: n.1.into(), dom_key: n.2.into(), code: n.3.into(), vk: n.4 })
}

/// Accepts ["Ctrl","S"] and also ["Ctrl+S"].
pub fn parse(names: &[String]) -> Result<Chord> {
    let mut mods = Mods::default();
    let mut keys = vec![];
    for n in names.iter().flat_map(|n| if n.chars().count() > 1 && n.contains('+') { n.split('+').collect() } else { vec![n.as_str()] }) {
        let low = n.trim().to_lowercase();
        match low.as_str() {
            "ctrl" | "control" => mods.ctrl = true,
            "alt" | "option" => mods.alt = true,
            "shift" => mods.shift = true,
            "win" | "meta" | "cmd" | "super" => mods.win = true,
            _ => {
                let f = low.strip_prefix('f').and_then(|d| d.parse::<u16>().ok()).filter(|d| (1..=24).contains(d));
                let low = low.trim_start_matches("arrow").replace(['_', ' '], "");
                let one = { let mut c = n.trim().chars(); c.next().filter(|_| c.next().is_none()) };
                if let Some(f) = f { keys.push(Key { label: format!("F{f}"), dom_key: format!("F{f}"), code: format!("F{f}"), vk: 0x6F + f }); }
                else if let Some(k) = named(&low) { keys.push(k); }
                else if let Some((k, shift)) = one.map(|c| c.to_ascii_lowercase()).and_then(for_char) { mods.shift |= shift; keys.push(k); }
                else { bail!("Unknown key \"{n}\". Use names such as Ctrl, Shift, Alt, Win, Enter, Tab, Esc, Left, F5 or a single character"); }
            }
        }
    }
    if keys.is_empty() && mods == Mods::default() { bail!("No keys given"); }
    Ok(Chord { mods, keys })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn p(s: &[&str]) -> Chord { parse(&s.iter().map(|s| s.to_string()).collect::<Vec<_>>()).unwrap() }
    #[test]
    fn chords() {
        let c = p(&["Ctrl", "Shift", "P"]);
        assert_eq!(c.mods.cdp(), 10);
        assert_eq!((c.keys[0].vk, c.keys[0].code.as_str()), (0x50, "KeyP"));
        assert_eq!(c.labels(), ["Ctrl", "Shift", "P"]);
        assert_eq!(p(&["ctrl+s"]), p(&["Ctrl", "S"]));
        assert_eq!(p(&["ArrowDown"]).keys[0].vk, 0x28);
        assert_eq!(p(&["F12"]).keys[0].vk, 0x7B);
        assert_eq!(p(&["Page Down"]).keys[0].vk, 0x22);
    }
    #[test]
    fn plain_letters_count_as_typing() {
        assert!(p(&["a"]).is_typing() && p(&["Shift", "a"]).is_typing());
        assert!(!p(&["Ctrl", "a"]).is_typing() && !p(&["Enter"]).is_typing());
    }
    #[test]
    fn characters() {
        assert_eq!(for_char('A').unwrap().1, true);
        assert_eq!(for_char('?').unwrap().0.code, "Slash");
        assert_eq!(for_char('@').unwrap().0.vk, 0x32);
        assert!(for_char('é').is_none());
    }
}

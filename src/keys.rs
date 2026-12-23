//! Fra pc-taster og tekst til HID-taster. iPhonen oversætter selv tasterne efter sit eget layout,
//! så tasterne sendes efter PLADS på tastaturet, ikke efter bogstav.

use serde::{Deserialize, Serialize};

pub const CTRL: u8 = 1;
pub const SHIFT: u8 = 2;
pub const ALT: u8 = 4;
pub const CMD: u8 = 8;

/// Layoutet, som iPhonen bruger til hardware-tastaturet (følger normalt telefonens sprog).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Layout {
    #[default]
    Dansk,
    Us,
}

pub type Stroke = (u8, u8);

/// Windows' scancode (sæt 1) til HID-tast. `ext` er bit 24 i lParam.
pub fn from_scancode(scan: u8, ext: bool) -> Option<u8> {
    Some(match (scan, ext) {
        (0x1C, true) => 0x58,
        (0x35, true) => 0x54,
        (0x47, true) => 0x4A,
        (0x48, true) => 0x52,
        (0x49, true) => 0x4B,
        (0x4B, true) => 0x50,
        (0x4D, true) => 0x4F,
        (0x4F, true) => 0x4D,
        (0x50, true) => 0x51,
        (0x51, true) => 0x4E,
        (0x53, true) => 0x4C,
        (_, true) => return None,
        (0x01, _) => 0x29,
        (0x02..=0x0B, _) => 0x1E + (scan - 0x02),
        (0x0C, _) => 0x2D,
        (0x0D, _) => 0x2E,
        (0x0E, _) => 0x2A,
        (0x0F, _) => 0x2B,
        (0x10..=0x19, _) => letter(b"qwertyuiop"[(scan - 0x10) as usize]),
        (0x1A, _) => 0x2F,
        (0x1B, _) => 0x30,
        (0x1C, _) => 0x28,
        (0x1E..=0x26, _) => letter(b"asdfghjkl"[(scan - 0x1E) as usize]),
        (0x27, _) => 0x33,
        (0x28, _) => 0x34,
        (0x29, _) => 0x35,
        (0x2B, _) => 0x32,
        (0x2C..=0x32, _) => letter(b"zxcvbnm"[(scan - 0x2C) as usize]),
        (0x33, _) => 0x36,
        (0x34, _) => 0x37,
        (0x35, _) => 0x38,
        (0x39, _) => 0x2C,
        (0x3A, _) => 0x39,
        (0x3B..=0x44, _) => 0x3A + (scan - 0x3B),
        (0x57, _) => 0x44,
        (0x58, _) => 0x45,
        (0x37, _) => 0x55,
        (0x4A, _) => 0x56,
        (0x4E, _) => 0x57,
        (0x47, _) => 0x5F,
        (0x48, _) => 0x60,
        (0x49, _) => 0x61,
        (0x4B, _) => 0x5C,
        (0x4C, _) => 0x5D,
        (0x4D, _) => 0x5E,
        (0x4F, _) => 0x59,
        (0x50, _) => 0x5A,
        (0x51, _) => 0x5B,
        (0x52, _) => 0x62,
        (0x53, _) => 0x63,
        (0x56, _) => 0x64,
        _ => return None,
    })
}

const fn letter(c: u8) -> u8 {
    0x04 + (c - b'a')
}

fn digit(c: char) -> u8 {
    match c {
        '0' => 0x27,
        _ => 0x1E + (c as u8 - b'1'),
    }
}

/// Tasterne, der skriver tegnet. Tomt svar = tegnet findes ikke på layoutet.
pub fn for_char(c: char, layout: Layout) -> Vec<Stroke> {
    let one = |m, k| vec![(m, k)];
    match c {
        'a'..='z' => return one(0, letter(c as u8)),
        'A'..='Z' => return one(SHIFT, letter(c.to_ascii_lowercase() as u8)),
        '0'..='9' => return one(0, digit(c)),
        ' ' | '\u{a0}' => return one(0, 0x2C),
        '\n' => return one(0, 0x28),
        '\t' => return one(0, 0x2B),
        '’' | '‘' => return for_char('\'', layout),
        '“' | '”' => return for_char('"', layout),
        _ => {}
    }
    match layout {
        Layout::Dansk => danish(c),
        Layout::Us => us(c),
    }
}

fn danish(c: char) -> Vec<Stroke> {
    // Døde taster: accenten først, så bogstavet.
    let dead = |m: u8, k: u8, base: char| {
        let mut v = vec![(m, k)];
        v.extend(for_char(base, Layout::Dansk));
        v
    };
    let (m, k) = match c {
        'æ' => (0, 0x33),
        'Æ' => (SHIFT, 0x33),
        'ø' => (0, 0x34),
        'Ø' => (SHIFT, 0x34),
        'å' => (0, 0x2F),
        'Å' => (SHIFT, 0x2F),
        '!' => (SHIFT, 0x1E),
        '"' => (SHIFT, 0x1F),
        '#' => (SHIFT, 0x20),
        '€' => (SHIFT, 0x21),
        '%' => (SHIFT, 0x22),
        '&' => (SHIFT, 0x23),
        '/' => (SHIFT, 0x24),
        '(' => (SHIFT, 0x25),
        ')' => (SHIFT, 0x26),
        '=' => (SHIFT, 0x27),
        '+' => (0, 0x2D),
        '?' => (SHIFT, 0x2D),
        '\'' => (0, 0x32),
        '*' => (SHIFT, 0x32),
        ',' => (0, 0x36),
        ';' => (SHIFT, 0x36),
        '.' => (0, 0x37),
        ':' => (SHIFT, 0x37),
        '-' => (0, 0x38),
        '_' => (SHIFT, 0x38),
        '<' => (0, 0x64),
        '>' => (SHIFT, 0x64),
        '$' => (0, 0x35),
        '§' => (SHIFT, 0x35),
        '@' => (ALT, 0x32),
        '[' => (ALT, 0x25),
        ']' => (ALT, 0x26),
        '{' => (ALT | SHIFT, 0x25),
        '}' => (ALT | SHIFT, 0x26),
        '\\' => (ALT | SHIFT, 0x24),
        '|' => (ALT, letter(b'i')),
        '~' => return dead(ALT, 0x30, ' '),
        '^' => return dead(SHIFT, 0x30, ' '),
        '´' => return dead(0, 0x2E, ' '),
        '`' => return dead(SHIFT, 0x2E, ' '),
        '¨' => return dead(0, 0x30, ' '),
        'é' => return dead(0, 0x2E, 'e'),
        'É' => return dead(0, 0x2E, 'E'),
        'á' => return dead(0, 0x2E, 'a'),
        'ó' => return dead(0, 0x2E, 'o'),
        'è' => return dead(SHIFT, 0x2E, 'e'),
        'à' => return dead(SHIFT, 0x2E, 'a'),
        'ü' => return dead(0, 0x30, 'u'),
        'ö' => return dead(0, 0x30, 'o'),
        'ä' => return dead(0, 0x30, 'a'),
        'Ü' => return dead(0, 0x30, 'U'),
        'Ö' => return dead(0, 0x30, 'O'),
        'Ä' => return dead(0, 0x30, 'A'),
        _ => return vec![],
    };
    vec![(m, k)]
}

fn us(c: char) -> Vec<Stroke> {
    let (m, k) = match c {
        '!' => (SHIFT, 0x1E),
        '@' => (SHIFT, 0x1F),
        '#' => (SHIFT, 0x20),
        '$' => (SHIFT, 0x21),
        '%' => (SHIFT, 0x22),
        '^' => (SHIFT, 0x23),
        '&' => (SHIFT, 0x24),
        '*' => (SHIFT, 0x25),
        '(' => (SHIFT, 0x26),
        ')' => (SHIFT, 0x27),
        '-' => (0, 0x2D),
        '_' => (SHIFT, 0x2D),
        '=' => (0, 0x2E),
        '+' => (SHIFT, 0x2E),
        '[' => (0, 0x2F),
        '{' => (SHIFT, 0x2F),
        ']' => (0, 0x30),
        '}' => (SHIFT, 0x30),
        '\\' => (0, 0x31),
        '|' => (SHIFT, 0x31),
        ';' => (0, 0x33),
        ':' => (SHIFT, 0x33),
        '\'' => (0, 0x34),
        '"' => (SHIFT, 0x34),
        '`' => (0, 0x35),
        '~' => (SHIFT, 0x35),
        ',' => (0, 0x36),
        '<' => (SHIFT, 0x36),
        '.' => (0, 0x37),
        '>' => (SHIFT, 0x37),
        '/' => (0, 0x38),
        '?' => (SHIFT, 0x38),
        _ => return vec![],
    };
    vec![(m, k)]
}

/// Tekst til tastetryk, og de tegn der ikke kunne skrives.
pub fn for_text(text: &str, layout: Layout) -> (Vec<Stroke>, String) {
    let mut out = Vec::new();
    let mut skipped = String::new();
    for c in text.replace("\r\n", "\n").chars() {
        let strokes = for_char(c, layout);
        if strokes.is_empty() {
            skipped.push(c);
        }
        out.extend(strokes);
    }
    (out, skipped)
}

/// Navngiven tast eller kombination: "return", "cmd+space", "shift+tab", "cmd+a".
pub fn for_name(name: &str, layout: Layout) -> Option<Stroke> {
    let mut mods = 0;
    let mut key = None;
    for part in name.to_lowercase().split('+').map(str::trim) {
        match part {
            "cmd" | "command" | "win" | "gui" => mods |= CMD,
            "ctrl" | "control" => mods |= CTRL,
            "alt" | "option" | "opt" => mods |= ALT,
            "shift" => mods |= SHIFT,
            other => {
                let named = match other {
                    "return" | "enter" => 0x28,
                    "escape" | "esc" => 0x29,
                    "backspace" => 0x2A,
                    "tab" => 0x2B,
                    "space" => 0x2C,
                    "delete" | "del" => 0x4C,
                    "right" => 0x4F,
                    "left" => 0x50,
                    "down" => 0x51,
                    "up" => 0x52,
                    "home" => 0x4A,
                    "end" => 0x4D,
                    "pageup" => 0x4B,
                    "pagedown" => 0x4E,
                    _ => {
                        let mut chars = other.chars();
                        let (c, None) = (chars.next()?, chars.next()) else { return None };
                        let [(m, k)] = for_char(c, layout)[..] else { return None };
                        mods |= m;
                        k
                    }
                };
                if key.replace(named).is_some() {
                    return None;
                }
            }
        }
    }
    key.map(|k| (mods, k))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn physical_keys_follow_position() {
        assert_eq!(from_scancode(0x1E, false), Some(0x04)); // A
        assert_eq!(from_scancode(0x27, false), Some(0x33)); // Æ på dansk tastatur
        assert_eq!(from_scancode(0x1A, false), Some(0x2F)); // Å
        assert_eq!(from_scancode(0x0B, false), Some(0x27)); // 0
        assert_eq!(from_scancode(0x48, true), Some(0x52)); // pil op
        assert_eq!(from_scancode(0x48, false), Some(0x60)); // 8 på taltastaturet
        assert_eq!(from_scancode(0x32, false), Some(letter(b'm')));
    }

    #[test]
    fn danish_text() {
        let (keys, skipped) = for_text("Æbler, é 😀", Layout::Dansk);
        assert_eq!(keys[0], (SHIFT, 0x33));
        assert_eq!(&keys[keys.len() - 3..], &[(0, 0x2E), (0, letter(b'e')), (0, 0x2C)]);
        assert_eq!(skipped, "😀");
    }

    #[test]
    fn named_keys() {
        assert_eq!(for_name("cmd+space", Layout::Us), Some((CMD, 0x2C)));
        assert_eq!(for_name("Return", Layout::Us), Some((0, 0x28)));
        assert_eq!(for_name("cmd+a", Layout::Dansk), Some((CMD, 0x04)));
        assert_eq!(for_name("cmd", Layout::Dansk), None);
        assert_eq!(for_name("hest", Layout::Dansk), None);
    }
}

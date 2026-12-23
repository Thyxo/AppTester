//! HID-rapporter: mus, 2-finger touch, medietaster og tastatur.
//! Rapportbeskrivelsen er fra IceScreen Touch (MIT, Copyright (c) 2026 Shin-plaster),
//! se licenses/IceScreenTouch-MIT.txt.
//!
//! iPhonen husker beskrivelsen. Ændres den, skal pc'en glemmes og parres igen på telefonen.

pub const AXIS_MAX: u16 = 10_000;
pub const ID_MOUSE: u8 = 1;
pub const ID_TOUCH: u8 = 2;
pub const ID_CONSUMER: u8 = 3;
pub const ID_KEYBOARD: u8 = 4;

pub const HID_INFORMATION: [u8; 4] = [0x11, 0x01, 0x00, 0x02];

/// Medietaster (Consumer-siden).
pub mod consumer {
    /// Virker som hjem-knappen: 1 tryk = hjem, 2 tryk = appskifter, hold = Siri.
    pub const MENU: u16 = 0x0040;
    pub const POWER: u16 = 0x0030;
    pub const VOLUME_UP: u16 = 0x00E9;
    pub const VOLUME_DOWN: u16 = 0x00EA;
    /// Viser eller skjuler skærmtastaturet, når et Bluetooth-tastatur er forbundet.
    pub const EJECT: u16 = 0x00B8;
}

const MOUSE: &[u8] = &[
    0x05, 0x01, 0x09, 0x02, 0xA1, 0x01, 0x85, ID_MOUSE, 0x09, 0x01, 0xA1, 0x00, 0x05, 0x09, 0x19, 0x01, 0x29, 0x03, 0x15, 0x00,
    0x25, 0x01, 0x95, 0x03, 0x75, 0x01, 0x81, 0x02, 0x95, 0x01, 0x75, 0x05, 0x81, 0x03, 0x05, 0x01, 0x09, 0x30, 0x09, 0x31,
    0x09, 0x38, 0x15, 0x81, 0x25, 0x7F, 0x75, 0x08, 0x95, 0x03, 0x81, 0x06, 0xC0, 0xC0,
];
const TOUCH_HEADER: &[u8] = &[0x05, 0x0D, 0x09, 0x04, 0xA1, 0x01, 0x85, ID_TOUCH];
const FINGER: &[u8] = &[
    0x05, 0x0D, 0x09, 0x22, 0xA1, 0x02, 0x09, 0x42, 0x15, 0x00, 0x25, 0x01, 0x75, 0x01, 0x95, 0x01, 0x81, 0x02, 0x75, 0x07,
    0x95, 0x01, 0x81, 0x03, 0x09, 0x51, 0x75, 0x08, 0x95, 0x01, 0x15, 0x00, 0x26, 0xFF, 0x00, 0x81, 0x02, 0x05, 0x01, 0x09,
    0x30, 0x15, 0x00, 0x26, (AXIS_MAX & 0xFF) as u8, (AXIS_MAX >> 8) as u8, 0x75, 0x10, 0x95, 0x01, 0x81, 0x02, 0x09, 0x31,
    0x81, 0x02, 0xC0,
];
const TOUCH_FOOTER: &[u8] = &[0x05, 0x0D, 0x09, 0x54, 0x15, 0x00, 0x25, 0x02, 0x75, 0x08, 0x95, 0x01, 0x81, 0x02, 0xC0];
const CONSUMER: &[u8] = &[
    0x05, 0x0C, 0x09, 0x01, 0xA1, 0x01, 0x85, ID_CONSUMER, 0x15, 0x00, 0x26, 0xFF, 0x03, 0x19, 0x00, 0x2A, 0xFF, 0x03, 0x75,
    0x10, 0x95, 0x01, 0x81, 0x00, 0xC0,
];
const KEYBOARD: &[u8] = &[
    0x05, 0x01, 0x09, 0x06, 0xA1, 0x01, 0x85, ID_KEYBOARD, 0x05, 0x07, 0x19, 0xE0, 0x29, 0xE7, 0x15, 0x00, 0x25, 0x01, 0x75,
    0x01, 0x95, 0x08, 0x81, 0x02, 0x75, 0x08, 0x95, 0x01, 0x81, 0x01, 0x15, 0x00, 0x26, 0xFF, 0x00, 0x19, 0x00, 0x2A, 0xFF,
    0x00, 0x75, 0x08, 0x95, 0x06, 0x81, 0x00, 0xC0,
];

/// Uden tastatur ser telefonen kun en touchskærm og en mus, så dens eget skærmtastatur altid bliver vist.
pub fn report_map(keyboard: bool) -> Vec<u8> {
    let mut map = [MOUSE, TOUCH_HEADER, FINGER, FINGER, TOUCH_FOOTER, CONSUMER].concat();
    if keyboard {
        map.extend_from_slice(KEYBOARD);
    }
    map
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Contact {
    pub x: u16,
    pub y: u16,
    pub tip: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Report {
    Mouse([u8; 4]),
    Touch([u8; 13]),
    Consumer([u8; 2]),
    Keyboard([u8; 8]),
}

impl Report {
    /// Et løft skal sendes på fingerens SIDSTE plads. (0,0) får iOS til at se et hop op i hjørnet.
    pub fn touch(contacts: &[Contact]) -> Self {
        let mut r = [0u8; 13];
        for (i, c) in contacts.iter().take(2).enumerate() {
            let o = i * 6;
            r[o] = c.tip as u8;
            r[o + 1] = i as u8;
            r[o + 2..o + 4].copy_from_slice(&c.x.min(AXIS_MAX).to_le_bytes());
            r[o + 4..o + 6].copy_from_slice(&c.y.min(AXIS_MAX).to_le_bytes());
        }
        r[12] = contacts.len().min(2) as u8;
        Self::Touch(r)
    }
    pub fn mouse(buttons: u8, dx: i32, dy: i32, wheel: i32) -> Self {
        let s = |v: i32| v.clamp(-127, 127) as i8 as u8;
        Self::Mouse([buttons & 7, s(dx), s(dy), s(wheel)])
    }
    pub fn consumer(usage: u16) -> Self {
        Self::Consumer(usage.to_le_bytes())
    }
    pub fn keyboard(mods: u8, keys: &[u8]) -> Self {
        let mut r = [0u8; 8];
        r[0] = mods;
        for (slot, key) in r[2..].iter_mut().zip(keys) {
            *slot = *key;
        }
        Self::Keyboard(r)
    }
    pub fn id(&self) -> u8 {
        match self {
            Self::Mouse(_) => ID_MOUSE,
            Self::Touch(_) => ID_TOUCH,
            Self::Consumer(_) => ID_CONSUMER,
            Self::Keyboard(_) => ID_KEYBOARD,
        }
    }
    pub fn bytes(&self) -> &[u8] {
        match self {
            Self::Mouse(b) => b,
            Self::Touch(b) => b,
            Self::Consumer(b) => b,
            Self::Keyboard(b) => b,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn map_has_the_published_size() {
        // 216 og 263 byte er de størrelser, IceScreen Touch har afprøvet på rigtige telefoner.
        assert_eq!(report_map(false).len(), 216);
        assert_eq!(report_map(true).len(), 263);
    }

    #[test]
    fn touch_report_layout() {
        let r = Report::touch(&[Contact { x: 0x1234, y: 9999, tip: true }, Contact { x: 20_000, y: 0, tip: false }]);
        assert_eq!(r.bytes(), &[1, 0, 0x34, 0x12, 0x0F, 0x27, 0, 1, 0x10, 0x27, 0, 0, 2]);
        assert_eq!(r.id(), ID_TOUCH);
    }

    #[test]
    fn mouse_and_keyboard_layout() {
        assert_eq!(Report::mouse(1, -300, 5, 1).bytes(), &[1, 0x81, 5, 1]);
        assert_eq!(Report::keyboard(8, &[4]).bytes(), &[8, 0, 4, 0, 0, 0, 0, 0]);
        assert_eq!(Report::consumer(0x223).bytes(), &[0x23, 0x02]);
    }
}

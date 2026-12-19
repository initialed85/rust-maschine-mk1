//! Pure decoding functions for Maschine MK1 input messages.
//!
//! This module contains decoding logic for buttons, dials, and pads.
//! All functions are pure and testable without hardware.

/// Decode a button message (8 bytes, each byte is a bitmask).
///
/// Returns a 42-element array of button states (true = pressed).
/// Indices 0-7 of the raw message are framing bytes and are skipped,
/// as are indices 50+ (bit 6 of byte 6 and all of byte 7); the device
/// ignores them. Keepalive reports are all-zero and decode to an
/// all-false bitmap, which the edge computation downstream drops.
///
/// Returns `None` only if the message is the wrong length. (An earlier
/// version also rejected reports whose last byte was zero, on the theory
/// that meant "empty"; in reality byte 7 is zero on ordinary reports and
/// that guard dropped every real press but the occasional 0x07-ending one.)
pub fn decode_buttons(raw: &[u8]) -> Option<[bool; 42]> {
    if raw.len() != 8 {
        return None;
    }

    let mut buttons = [false; 42];

    for (i, byte) in raw.iter().enumerate() {
        for j in 0..8 {
            let mut b = j + (i * 8);

            let pressed = ((byte >> j) & 1) > 0;

            // Skip framing bytes (0-7) and reserved area (50+)
            if b <= 7 || b >= 50 {
                continue;
            }

            b -= 8;
            buttons[b] = pressed;
        }
    }

    Some(buttons)
}

/// Compute press/release edges between the current and previous button states.
///
/// Returns `(index, new_state)` for every button whose state changed, where
/// `new_state` is `true` for a press (released -> pressed) and `false` for a
/// release (pressed -> released). Buttons that did not change are omitted, so
/// this is edge-triggered rather than level-triggered.
///
/// Panics if the two slices differ in length.
pub fn button_edges(current: &[bool], previous: &[bool]) -> Vec<(usize, bool)> {
    assert_eq!(
        current.len(),
        previous.len(),
        "button state length mismatch: {} vs {}",
        current.len(),
        previous.len()
    );

    let mut edges = Vec::new();
    for (i, &cur) in current.iter().enumerate() {
        if cur != previous[i] {
            edges.push((i, cur));
        }
    }
    edges
}

/// State for dial angle tracking and accumulation.
#[derive(Debug, Clone)]
pub struct DialState {
    pub angles: Vec<f64>,
    pub last_angles: Vec<f64>,
    pub values: Vec<u8>,
    pub last_raw: Vec<u8>,
}

impl DialState {
    pub fn new() -> Self {
        Self {
            angles: vec![0.0; 11],
            last_angles: vec![0.0; 11],
            values: vec![0; 11],
            last_raw: vec![0; 22],
        }
    }

    /// Decode a dial message (33 bytes).
    ///
    /// Returns true if any dial values changed.
    pub fn decode(&mut self, raw: &[u8]) -> bool {
        if raw.len() != 33 {
            return false;
        }

        let raw_dials = &raw[1..23];

        if raw_dials == &self.last_raw[..] {
            return false;
        }

        let mut changed = false;

        for (i, x) in raw_dials.chunks(2).enumerate() {
            assert!(
                x.len() == 2,
                "got length {} for raw_dials[{i}] instead of length 2",
                x.len()
            );

            let x0 = (x[0] as f64 / 127.0) - 1.0; // normalize
            let x1 = (x[1] as f64 / 127.0) - 1.0; // normalize

            let a = x0.atan2(x1) / core::f64::consts::PI;
            let last_a = self.last_angles[i];
            let d = a - last_a;

            self.last_angles[i] = a;

            //
            // this confusing block is all about the overflow
            //

            let mut b = a;
            let mut last_b = last_a;
            let mut e = d;

            if d >= 1.0 {
                last_b = -last_b;
                e = b - last_b;
                if e >= 0.0 {
                    e = -e;
                }
            } else if d < -1.0 {
                b = -b;
                e = b - last_b;
                if e < 0.0 {
                    e = -e;
                }
            }

            let f = ((-e / 2.0) * 255.0) as i8; // re-scale to midi range (0 -> 127 in this case)

            let mut g = self.values[i] as i8;
            g = g.saturating_add(f);
            if g < 0 {
                g = 0;
            }

            let new_value = g as u8;
            if new_value != self.values[i] {
                changed = true;
            }
            self.values[i] = new_value;
        }

        self.last_raw.copy_from_slice(raw_dials);
        changed
    }
}

/// State for pad tracking.
#[derive(Debug, Clone)]
pub struct PadState {
    pub values: Vec<u8>,
}

impl PadState {
    pub fn new() -> Self {
        Self {
            values: vec![0; 16],
        }
    }

    /// Decode a pad message.
    ///
    /// Each 2-byte chunk represents a pad:
    /// - Top 4 bits: pad number (0-15)
    /// - Bottom 12 bits: velocity value (0-4095)
    ///
    /// Returns the updated values for any pads that changed.
    pub fn decode(&mut self, raw: &[u8]) -> Vec<(usize, u8)> {
        let mut changed = Vec::new();

        for x in raw.chunks(2) {
            assert!(x.len() == 2);

            let raw_n = u16::from_le_bytes([x[0], x[1]]);

            // the top 4 bits is the pad number
            let i = (raw_n >> 12) as usize;

            if i > 15 {
                continue; // Invalid pad number
            }

            // the bottom 12 bits is the value
            let mut n = (raw_n & (4096 - 1)) as f64;
            n /= 4095.0; // normalize
            n *= 255.0 / 2.0; // re-scale to midi range (0 -> 127 in this case)

            let new_value = n as u8;
            if new_value != self.values[i] {
                changed.push((i, new_value));
            }
            self.values[i] = new_value;
        }

        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_decode_buttons_empty() {
        // Keepalive / no-button reports are all-zero and decode to an
        // all-false bitmap rather than None; edges drop them downstream.
        let raw = [0u8; 8];
        let buttons = decode_buttons(&raw).unwrap();
        assert!(!buttons.iter().any(|&b| b));
    }

    #[test]
    fn test_decode_buttons_reserved_bits_ignored() {
        // Byte 6 carries a reserved bit (0x40) on ordinary reports; it must
        // not surface as a button, and must not make the report invalid.
        let raw = [4, 0, 0, 0, 0, 0, 0x40, 0];
        let buttons = decode_buttons(&raw).unwrap();
        assert!(!buttons.iter().any(|&b| b));
    }

    #[test]
    fn test_decode_buttons_wrong_length() {
        let raw = [1u8; 7];
        assert!(decode_buttons(&raw).is_none());
    }

    #[test]
    fn test_decode_buttons_single_button() {
        // Byte 1, bit 0 -> button index 0
        let mut raw = [0u8; 8];
        raw[1] = 0x01;
        raw[7] = 0x01; // Ensure last byte is non-zero

        let result = decode_buttons(&raw);
        assert!(result.is_some());

        let buttons = result.unwrap();
        assert!(buttons[0], "button 0 should be pressed");
        assert!(!buttons[1], "button 1 should not be pressed");
    }

    #[test]
    fn test_decode_buttons_multiple() {
        let mut raw = [0u8; 8];
        raw[1] = 0x03; // bits 0 and 1 -> buttons 0 and 1
        raw[7] = 0x01;

        let buttons = decode_buttons(&raw).unwrap();
        assert!(buttons[0]);
        assert!(buttons[1]);
        assert!(!buttons[2]);
    }

    #[test]
    fn test_button_edges_no_change() {
        let state = [false; 42];
        assert!(button_edges(&state, &state).is_empty());

        let mut pressed = [false; 42];
        pressed[7] = true;
        assert!(button_edges(&pressed, &pressed).is_empty());
    }

    #[test]
    fn test_button_edges_press_and_release() {
        let previous = [false; 42];
        let mut current = [false; 42];

        // press buttons 5 and 41
        current[5] = true;
        current[41] = true;
        let edges = button_edges(&current, &previous);
        assert_eq!(edges, vec![(5, true), (41, true)]);

        // now release button 5 (keep 41 pressed)
        let previous = current;
        let mut current = previous;
        current[5] = false;
        let edges = button_edges(&current, &previous);
        assert_eq!(edges, vec![(5, false)]);
    }

    #[test]
    #[should_panic(expected = "button state length mismatch")]
    fn test_button_edges_length_mismatch_panics() {
        let current = [false; 42];
        let previous = [false; 41];
        button_edges(&current, &previous);
    }

    #[test]
    fn test_dial_state_initial() {
        let state = DialState::new();
        assert_eq!(state.values.len(), 11);
        assert_eq!(state.angles.len(), 11);
        assert!(state.values.iter().all(|&v| v == 0));
    }

    #[test]
    fn test_dial_state_wrong_length() {
        let mut state = DialState::new();
        let raw = [0u8; 32];
        assert!(!state.decode(&raw));
    }

    #[test]
    fn test_pad_state_initial() {
        let state = PadState::new();
        assert_eq!(state.values.len(), 16);
        assert!(state.values.iter().all(|&v| v == 0));
    }

    #[test]
    fn test_pad_decode_single() {
        let mut state = PadState::new();

        // Pad 0, velocity 2048 (middle value)
        // Top 4 bits = 0 (pad 0), bottom 12 bits = 2048
        let raw = [0x00, 0x08]; // 0x0800 = 2048

        let changed = state.decode(&raw);
        assert_eq!(changed.len(), 1);
        assert_eq!(changed[0].0, 0);
        assert!(changed[0].1 > 0);
    }

    #[test]
    fn test_pad_decode_multiple() {
        let mut state = PadState::new();

        // Pad 0, velocity 1000 (non-zero so it changes from initial 0)
        // 0x03E8 = 1000, top 4 bits = 0 (pad 0), bottom 12 bits = 1000
        // Pad 1, velocity 4095 (max)
        // 0x1FFF = 8191, top 4 bits = 1 (pad 1), bottom 12 bits = 4095
        let raw = [0xE8, 0x03, 0xFF, 0x1F];

        let changed = state.decode(&raw);
        assert_eq!(changed.len(), 2);
        assert_eq!(changed[0].0, 0);
        assert_eq!(changed[1].0, 1);
    }
}

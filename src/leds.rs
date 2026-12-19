//! Pad / button / backlight LED control for the Maschine MK1.
//!
//! Ported from shaduzlabs/cabl (`src/devices/ni/MaschineMK1.cpp`, MIT
//! license): the 62-slot LED buffer (`kMASMK1_ledsDataSize`), the zigzag
//! pad→slot map (`MaschineMK1::led`), the name-based button→slot map (the
//! `Led` enum order differs from the `Button` enum order), and the two
//! 31-byte blocks `sendLeds()` writes to the control endpoint (0x01), each
//! prefixed with a `{0x0C, offset}` header.
//!
//! Slot values are plain mono brightness: 0 = off, 255 = max. (Unlike the
//! displays, which are inverted — see `crate::display`.)

use std::io::Write;

/// Total number of LED slots (cabl `kMASMK1_ledsDataSize`).
pub const LEDS_DATA_SIZE: usize = 62;

/// Default display backlight value (cabl `kMASMK1_defaultDisplaysBacklight`).
pub const DEFAULT_DISPLAY_BACKLIGHT: u8 = 0x5C;

/// Slot of the display backlight LED (cabl `Led::DisplayBacklight`).
pub const DISPLAY_BACKLIGHT_SLOT: usize = 58;

/// First slot of the second 31-byte block. cabl splits dirty groups at
/// `Led::Unused1` (slot 30): slots 0–30 go out in the first block, slots
/// 31–61 in the second.
const GROUP1_FIRST_SLOT: usize = 31;

/// cabl's `MaschineMK1::Button`: the physical button indices shared with the
/// input decoder and the README mapping table (index 8 is a reserved gap in
/// cabl's enum and never fires).
///
/// Note the enum *order* is not the LED slot order — e.g. the group buttons
/// run GroupE..GroupA here but GroupH..GroupA in the LED buffer, and Rec/Play
/// sit between TransportRight and TransportLeft. Use [`button_slot`] for the
/// name-based mapping.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
#[allow(dead_code)] // mirrors cabl's full Button enum; the demo lights a subset
pub enum Button {
    Mute = 0,
    Solo = 1,
    Select = 2,
    Duplicate = 3,
    Navigate = 4,
    Keyboard = 5,
    Pattern = 6,
    Scene = 7,
    Rec = 9,
    Erase = 10,
    Shift = 11,
    Grid = 12,
    TransportRight = 13,
    TransportLeft = 14,
    Loop = 15,
    GroupE = 16,
    GroupF = 17,
    GroupG = 18,
    GroupH = 19,
    GroupD = 20,
    GroupC = 21,
    GroupB = 22,
    GroupA = 23,
    Control = 24,
    Browse = 25,
    BrowseLeft = 26,
    Snap = 27,
    AutoWrite = 28,
    BrowseRight = 29,
    Sampling = 30,
    Step = 31,
    DisplayButton8 = 32,
    DisplayButton7 = 33,
    DisplayButton6 = 34,
    DisplayButton5 = 35,
    DisplayButton4 = 36,
    DisplayButton3 = 37,
    DisplayButton2 = 38,
    DisplayButton1 = 39,
    NoteRepeat = 40,
    Play = 41,
}

/// Map a button to its LED slot, following cabl's `Led` enum (name-based —
/// see [`Button`] for why the orders differ).
pub fn button_slot(button: Button) -> usize {
    match button {
        Button::Mute => 16,
        Button::Solo => 17,
        Button::Select => 18,
        Button::Duplicate => 19,
        Button::Navigate => 20,
        Button::Keyboard => 21,
        Button::Pattern => 22,
        Button::Scene => 23,
        Button::Shift => 24,
        Button::Erase => 25,
        Button::Grid => 26,
        Button::TransportRight => 27,
        Button::Rec => 28,
        Button::Play => 29,
        Button::TransportLeft => 31,
        Button::Loop => 32,
        Button::GroupH => 33,
        Button::GroupG => 34,
        Button::GroupD => 35,
        Button::GroupC => 36,
        Button::GroupF => 37,
        Button::GroupE => 38,
        Button::GroupB => 39,
        Button::GroupA => 40,
        Button::AutoWrite => 41,
        Button::Snap => 42,
        Button::BrowseRight => 43,
        Button::BrowseLeft => 44,
        Button::Sampling => 45,
        Button::Browse => 46,
        Button::Step => 47,
        Button::Control => 48,
        Button::DisplayButton8 => 49,
        Button::DisplayButton7 => 50,
        Button::DisplayButton6 => 51,
        Button::DisplayButton5 => 52,
        Button::DisplayButton4 => 53,
        Button::DisplayButton3 => 54,
        Button::DisplayButton2 => 55,
        Button::DisplayButton1 => 56,
        Button::NoteRepeat => 57,
    }
}

/// Map a pad index (0–15, physical order matching the README pad table and
/// `pad_notes` in `main.rs`) to its LED slot.
///
/// cabl's `MaschineMK1::led()` zigzags: pad 0 (top-left, "pad 13") is slot
/// 15 and pad 15 (bottom-right, "pad 4") is slot 0, i.e. `slot = 15 - pad`.
/// Returns `None` for indices above 15.
pub fn pad_slot(pad: u8) -> Option<usize> {
    if pad > 15 {
        None
    } else {
        Some((15 - pad) as usize)
    }
}

/// cabl's `MaschineMK1::Button` names in decoded-index order (0–41), as
/// transcribed from the README mapping table (which is itself 1:1 with
/// cabl's reverse-engineered enum). Index 8 is a gap in cabl's mapping:
/// no named button, and it should never fire.
pub const BUTTON_BY_INDEX: [Option<Button>; 42] = [
    Some(Button::Mute),
    Some(Button::Solo),
    Some(Button::Select),
    Some(Button::Duplicate),
    Some(Button::Navigate),
    Some(Button::Keyboard),
    Some(Button::Pattern),
    Some(Button::Scene),
    None,
    Some(Button::Rec),
    Some(Button::Erase),
    Some(Button::Shift),
    Some(Button::Grid),
    Some(Button::TransportRight),
    Some(Button::TransportLeft),
    Some(Button::Loop),
    Some(Button::GroupE),
    Some(Button::GroupF),
    Some(Button::GroupG),
    Some(Button::GroupH),
    Some(Button::GroupD),
    Some(Button::GroupC),
    Some(Button::GroupB),
    Some(Button::GroupA),
    Some(Button::Control),
    Some(Button::Browse),
    Some(Button::BrowseLeft),
    Some(Button::Snap),
    Some(Button::AutoWrite),
    Some(Button::BrowseRight),
    Some(Button::Sampling),
    Some(Button::Step),
    Some(Button::DisplayButton8),
    Some(Button::DisplayButton7),
    Some(Button::DisplayButton6),
    Some(Button::DisplayButton5),
    Some(Button::DisplayButton4),
    Some(Button::DisplayButton3),
    Some(Button::DisplayButton2),
    Some(Button::DisplayButton1),
    Some(Button::NoteRepeat),
    Some(Button::Play),
];

/// The named button for a decoded index, or `None` for gaps (index 8)
/// and out-of-range indices.
pub fn button_by_index(index: usize) -> Option<Button> {
    BUTTON_BY_INDEX.get(index).copied().flatten()
}

/// MVP state mirroring: light every mapped button whose bit is set and
/// extinguish the rest. Under the momentary assumption the bitmap level
/// *is* "pressed", so this is correct for momentary buttons by
/// construction; a firmware-latched toggle would simply stay lit while
/// latched, which is acceptable until host-sync lands.
pub fn mirror_buttons(leds: &mut LedController, buttons: &[bool; 42]) {
    for (index, &pressed) in buttons.iter().enumerate() {
        if let Some(button) = button_by_index(index) {
            leds.set_button(button, if pressed { 255 } else { 0 });
        }
    }
}

/// MVP state mirroring for pads: brightness tracks pressure; 0 = released =
/// dark. `PadState::decode` yields MIDI velocity (0-127); LED bytes are
/// 0-255, so scale up rather than capping pads at half brightness.
pub fn mirror_pads(leds: &mut LedController, changed: &[(usize, u8)]) {
    for &(pad, midi_velocity) in changed {
        let brightness = ((midi_velocity as u32 * 255 + 63) / 127).min(255) as u8;
        leds.set_pad(pad as u8, brightness);
    }
}

/// LED state: cabl's 62-byte slot buffer plus its two dirty-group flags.
///
/// Only changed slots are re-sent (cabl's `m_isDirtyLedGroup0/1`), so a
/// quiescent board costs nothing on the control endpoint.
#[derive(Debug)]
pub struct LedController {
    slots: [u8; LEDS_DATA_SIZE],
    dirty_group0: bool,
    dirty_group1: bool,
}

impl LedController {
    /// New controller in cabl's post-init state: all slots zero, display
    /// backlight at its default (0x5C), both groups dirty so the first flush
    /// pushes everything.
    pub fn new() -> Self {
        let mut slots = [0u8; LEDS_DATA_SIZE];
        slots[DISPLAY_BACKLIGHT_SLOT] = DEFAULT_DISPLAY_BACKLIGHT;
        Self {
            slots,
            dirty_group0: true,
            dirty_group1: true,
        }
    }

    /// Set a pad's brightness (0–255). `pad` is the physical index 0–15;
    /// out-of-range indices are ignored.
    pub fn set_pad(&mut self, pad: u8, brightness: u8) {
        if let Some(slot) = pad_slot(pad) {
            self.set_slot(slot, brightness);
        }
    }

    /// Set a button's LED brightness (0–255).
    pub fn set_button(&mut self, button: Button, brightness: u8) {
        self.set_slot(button_slot(button), brightness);
    }

    /// Set the two display backlights' brightness (0–255).
    pub fn set_display_backlight(&mut self, brightness: u8) {
        self.set_slot(DISPLAY_BACKLIGHT_SLOT, brightness);
    }

    /// Current brightness of a pad's LED, for tests/debug.
    #[allow(dead_code)] // exercised by the tests
    pub fn pad_brightness(&self, pad: u8) -> Option<u8> {
        pad_slot(pad).map(|slot| self.slots[slot])
    }

    /// Current brightness of a button's LED, for tests/debug.
    #[allow(dead_code)] // exercised by the tests
    pub fn button_brightness(&self, button: Button) -> u8 {
        self.slots[button_slot(button)]
    }

    fn set_slot(&mut self, slot: usize, brightness: u8) {
        debug_assert!(slot < LEDS_DATA_SIZE);
        if self.slots[slot] != brightness {
            self.slots[slot] = brightness;
            if slot >= GROUP1_FIRST_SLOT {
                self.dirty_group1 = true;
            } else {
                self.dirty_group0 = true;
            }
        }
    }

    /// cabl's `sendLeds()`: push whichever 31-byte block is dirty to the
    /// control endpoint (0x01). Each block is a `{0x0C, offset}` header
    /// followed by 31 slot bytes.
    ///
    /// Two details are deliberate ports of cabl quirks:
    /// - the second block's header offset is `0x1E` (30) while its data is
    ///   slots 31–61, so the blocks nominally overlap by one byte; cabl does
    ///   exactly this and the hardware accepts it.
    /// - each block is flushed separately: nusb buffers small writes, and the
    ///   two blocks must reach the device as two distinct transfers.
    pub fn flush(&mut self, writer: &mut impl Write) -> std::io::Result<()> {
        if self.dirty_group0 {
            let mut block = [0u8; 33];
            block[0] = 0x0C;
            block[1] = 0x00;
            block[2..].copy_from_slice(&self.slots[0..31]);
            writer.write_all(&block)?;
            writer.flush()?;
            self.dirty_group0 = false;
        }
        if self.dirty_group1 {
            let mut block = [0u8; 33];
            block[0] = 0x0C;
            block[1] = 0x1E;
            block[2..].copy_from_slice(&self.slots[GROUP1_FIRST_SLOT..LEDS_DATA_SIZE]);
            writer.write_all(&block)?;
            writer.flush()?;
            self.dirty_group1 = false;
        }
        Ok(())
    }
}

impl Default for LedController {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// cabl's `MaschineMK1::led()` table: hardware pad index → `Led` slot.
    const CABL_PAD_TO_SLOT: [usize; 16] = [
        15, // 0 -> Pad13
        14, // 1 -> Pad14
        13, // 2 -> Pad15
        12, // 3 -> Pad16
        11, // 4 -> Pad9
        10, // 5 -> Pad10
        9,  // 6 -> Pad11
        8,  // 7 -> Pad12
        7,  // 8 -> Pad5
        6,  // 9 -> Pad6
        5,  // 10 -> Pad7
        4,  // 11 -> Pad8
        3,  // 12 -> Pad1
        2,  // 13 -> Pad2
        1,  // 14 -> Pad3
        0,  // 15 -> Pad4
    ];

    /// cabl's `Led` enum order for the buttons, transcribed from
    /// MaschineMK1.cpp: (Button, slot) pairs in slot order.
    const CABL_BUTTON_SLOTS: &[(Button, usize)] = &[
        (Button::Mute, 16),
        (Button::Solo, 17),
        (Button::Select, 18),
        (Button::Duplicate, 19),
        (Button::Navigate, 20),
        (Button::Keyboard, 21),
        (Button::Pattern, 22),
        (Button::Scene, 23),
        (Button::Shift, 24),
        (Button::Erase, 25),
        (Button::Grid, 26),
        (Button::TransportRight, 27),
        (Button::Rec, 28),
        (Button::Play, 29),
        // slot 30 is cabl's Led::Unused1
        (Button::TransportLeft, 31),
        (Button::Loop, 32),
        (Button::GroupH, 33),
        (Button::GroupG, 34),
        (Button::GroupD, 35),
        (Button::GroupC, 36),
        (Button::GroupF, 37),
        (Button::GroupE, 38),
        (Button::GroupB, 39),
        (Button::GroupA, 40),
        (Button::AutoWrite, 41),
        (Button::Snap, 42),
        (Button::BrowseRight, 43),
        (Button::BrowseLeft, 44),
        (Button::Sampling, 45),
        (Button::Browse, 46),
        (Button::Step, 47),
        (Button::Control, 48),
        (Button::DisplayButton8, 49),
        (Button::DisplayButton7, 50),
        (Button::DisplayButton6, 51),
        (Button::DisplayButton5, 52),
        (Button::DisplayButton4, 53),
        (Button::DisplayButton3, 54),
        (Button::DisplayButton2, 55),
        (Button::DisplayButton1, 56),
        (Button::NoteRepeat, 57),
    ];

    #[test]
    fn pad_slots_match_cabl() {
        for pad in 0..=15u8 {
            assert_eq!(pad_slot(pad), Some(CABL_PAD_TO_SLOT[pad as usize]));
        }
        assert_eq!(pad_slot(16), None);
        assert_eq!(pad_slot(255), None);
    }

    #[test]
    fn button_slots_match_cabl() {
        let mut seen = [false; LEDS_DATA_SIZE];
        for &(button, slot) in CABL_BUTTON_SLOTS {
            assert_eq!(button_slot(button), slot, "{:?} slot mismatch", button);
            assert!(!seen[slot], "slot {} used twice", slot);
            seen[slot] = true;
        }
        // All 41 cabl buttons are covered, and the reserved slots
        // (Unused1=30, backlight=58) are never targeted by a button.
        assert_eq!(CABL_BUTTON_SLOTS.len(), 41);
        assert!(!seen[30] && !seen[58]);
        assert_eq!(seen.iter().filter(|&&used| used).count(), 41);
    }

    #[test]
    fn new_controller_has_default_backlight_and_is_dirty() {
        let mut leds = LedController::new();
        let mut out: Vec<u8> = Vec::new();
        leds.flush(&mut out).unwrap();

        // Both groups were dirty, so both blocks went out.
        assert_eq!(out.len(), 66);
        assert_eq!(out[0], 0x0C);
        assert_eq!(out[1], 0x00);
        assert_eq!(out[33], 0x0C);
        assert_eq!(out[34], 0x1E);
        // Everything zero except the backlight default.
        for (i, byte) in out.iter().enumerate() {
            let slot = match i {
                0..=1 => continue,   // header of block 0
                2..=32 => i - 2,     // slots 0-30
                33..=34 => continue, // header of block 1
                _ => 31 + (i - 35),  // slots 31-61
            };
            let expected = if slot == DISPLAY_BACKLIGHT_SLOT {
                DEFAULT_DISPLAY_BACKLIGHT
            } else {
                0
            };
            assert_eq!(*byte, expected, "slot {} byte mismatch", slot);
        }
    }

    #[test]
    fn set_pad_targets_zigzag_slot_and_marks_group0() {
        let mut leds = LedController::new();
        leds.set_pad(3, 200); // slot 12 → group 0
        assert_eq!(leds.pad_brightness(3), Some(200));

        let mut out: Vec<u8> = Vec::new();
        leds.flush(&mut out).unwrap();
        assert_eq!(out.len(), 66);
        assert_eq!(out[2 + 12], 200); // slot 12 in block 0

        // Only group 0 changed since the first flush, so nothing goes out now.
        let mut out2: Vec<u8> = Vec::new();
        leds.flush(&mut out2).unwrap();
        assert!(out2.is_empty());
    }

    #[test]
    fn group1_slots_only_flush_second_block() {
        let mut leds = LedController::new();
        // Drain the initial both-dirty flush.
        let mut sink: Vec<u8> = Vec::new();
        leds.flush(&mut sink).unwrap();
        assert_eq!(sink.len(), 66);

        // Group A lives at slot 40 → group 1 only.
        leds.set_button(Button::GroupA, 255);
        let mut out: Vec<u8> = Vec::new();
        leds.flush(&mut out).unwrap();
        assert_eq!(out.len(), 33); // only the second block
        assert_eq!(out[0], 0x0C);
        assert_eq!(out[1], 0x1E);
        assert_eq!(out[2 + (40 - GROUP1_FIRST_SLOT)], 255);
        assert_eq!(
            out[2 + (DISPLAY_BACKLIGHT_SLOT - GROUP1_FIRST_SLOT)],
            DEFAULT_DISPLAY_BACKLIGHT
        );
    }

    #[test]
    fn backlight_setter_marks_group1() {
        let mut leds = LedController::new();
        let mut sink: Vec<u8> = Vec::new();
        leds.flush(&mut sink).unwrap();

        leds.set_display_backlight(0x10);
        let mut out: Vec<u8> = Vec::new();
        leds.flush(&mut out).unwrap();
        assert_eq!(out.len(), 33);
        assert_eq!(out[2 + (DISPLAY_BACKLIGHT_SLOT - GROUP1_FIRST_SLOT)], 0x10);
    }

    #[test]
    fn setting_same_value_does_not_dirty() {
        let mut leds = LedController::new();
        let mut sink: Vec<u8> = Vec::new();
        leds.flush(&mut sink).unwrap();

        leds.set_pad(0, 0); // already 0
        leds.set_button(Button::Rec, 0); // already 0
        let mut out: Vec<u8> = Vec::new();
        leds.flush(&mut out).unwrap();
        assert!(out.is_empty());
    }

    #[test]
    fn button_by_index_matches_readme_table() {
        // 41 of the 42 decoded indices are named; index 8 is cabl's gap.
        assert_eq!(BUTTON_BY_INDEX.iter().filter(|b| b.is_some()).count(), 41);
        assert_eq!(button_by_index(8), None);
        assert_eq!(button_by_index(0), Some(Button::Mute));
        assert_eq!(button_by_index(9), Some(Button::Rec));
        assert_eq!(button_by_index(23), Some(Button::GroupA));
        assert_eq!(button_by_index(26), Some(Button::BrowseLeft));
        assert_eq!(button_by_index(41), Some(Button::Play));
        assert_eq!(button_by_index(42), None);
    }

    #[test]
    fn mirror_buttons_lights_set_bits_and_ignores_gaps() {
        let mut leds = LedController::new();
        let mut buttons = [false; 42];
        buttons[41] = true; // Play
        buttons[11] = true; // Shift
        buttons[8] = true; // reserved gap: must not panic or light anything
        mirror_buttons(&mut leds, &buttons);
        assert_eq!(leds.button_brightness(Button::Play), 255);
        assert_eq!(leds.button_brightness(Button::Shift), 255);
        assert_eq!(leds.button_brightness(Button::Rec), 0);

        // Release everything: all mapped buttons dark again.
        buttons[41] = false;
        buttons[11] = false;
        buttons[8] = false;
        mirror_buttons(&mut leds, &buttons);
        assert_eq!(leds.button_brightness(Button::Play), 0);
        assert_eq!(leds.button_brightness(Button::Shift), 0);
    }

    #[test]
    fn mirror_pads_tracks_pressure() {
        let mut leds = LedController::new();
        // MIDI velocity 0-127 scaled to LED 0-255.
        mirror_pads(&mut leds, &[(0, 127), (15, 64)]);
        assert_eq!(leds.pad_brightness(0), Some(255));
        assert_eq!(leds.pad_brightness(15), Some(129));

        // Release: pressure 0 darkens the pad.
        mirror_pads(&mut leds, &[(0, 0)]);
        assert_eq!(leds.pad_brightness(0), Some(0));
        assert_eq!(leds.pad_brightness(15), Some(129));
    }
}

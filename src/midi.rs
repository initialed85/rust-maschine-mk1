//! MIDI output handling for Maschine MK1.
//!
//! This module handles virtual MIDI port creation and sending MIDI messages
//! for pads and dials.

use anyhow::{Context, Result};
use chrono::Local;
use midir::{MidiOutput, MidiOutputConnection, os::unix::VirtualOutput};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

pub const CHAN_1_NOTE_ON: u8 = 0x90;
pub const CHAN_1_NOTE_OFF: u8 = 0x80;
pub const CHAN_1_POLYPHONIC_AFTERTOUCH: u8 = 0xA0;

pub const CC_PREFIX: u8 = 0xB0;
pub const CC_CHANNEL: u8 = 1;

// Buttons are emitted on MIDI channel 3 (status nibble 2) as note on/off so they
// don't collide with pads (channel 1 notes 33-59 + poly aftertouch) or dials
// (channel 2 CC 7 and 70-79). Each decoded button index maps to a unique note:
// note = BUTTON_NOTE_BASE + index. See README for the physical-button mapping.
pub const BUTTON_NOTE_ON: u8 = 0x92;
pub const BUTTON_NOTE_OFF: u8 = 0x82;
pub const BUTTON_NOTE_BASE: u8 = 60;

/// CC mapping for dials (index = dial number, value = CC number).
pub const CC_MAPPING: [u8; 11] = [
    77, // 0 = right display, dial 4
    73, // 1 = left display, dial 4
    79, // 2 = swing
    76, // 3 = right display, dial 3
    72, // 4 = left display, dial 3
    78, // 5 = tempo
    75, // 6 = right display, dial 2
    71, // 7 = left display, dial 2
    7,  // 8 = volume
    74, // 9 = right display, dial 1
    70, // 10 = left display, dial 1
];

/// MIDI output manager for sending pad and dial messages.
pub struct MidiManager {
    output_conn: Arc<Mutex<MidiOutputConnection>>,
    value_by_cc: Arc<Mutex<HashMap<u8, u8>>>,
    pad_is_on_by_note: Arc<Mutex<HashMap<u8, bool>>>,
    velocity_by_note: Arc<Mutex<HashMap<u8, u8>>>,
}

impl MidiManager {
    /// Create a new MIDI manager with a virtual output port.
    pub fn new() -> Result<Self> {
        let midi_out = MidiOutput::new("rust-maschine-mk1-midi-out")?;

        let output_conn = Arc::new(Mutex::new(
            midi_out
                .create_virtual("rust-maschine-mk1-midi-out-virtual")
                .map_err(|e| anyhow::anyhow!("failed to create virtual midi port: {:?}", e))?,
        ));

        Ok(Self {
            output_conn,
            value_by_cc: Arc::new(Mutex::new(HashMap::new())),
            pad_is_on_by_note: Arc::new(Mutex::new(HashMap::new())),
            velocity_by_note: Arc::new(Mutex::new(HashMap::new())),
        })
    }

    /// Send a dial value as a MIDI CC message.
    pub fn send_dial(&self, dial: usize, value: u8) -> Result<()> {
        let now = Local::now();

        assert!(
            dial < 12,
            "{now} | send_dial; dial out of spec- dial: {dial}, value: {value}",
        );

        let cc = CC_MAPPING[dial];

        assert!(
            value < 128,
            "{now} | send_dial; value out of spec- cc: {cc}, value: {value}",
        );

        let mut midi_output_conn = self
            .output_conn
            .lock()
            .ok()
            .context("failed to lock mutex")?;

        let last_value = {
            let locked_value_by_cc = self
                .value_by_cc
                .lock()
                .ok()
                .context("send_dial: failed to lock value_by_cc")?;

            match locked_value_by_cc.get(&cc) {
                Some(last_value) => *last_value,
                None => 255, // 255 is a sentinel because it's not possible
            }
        };

        if last_value != value {
            println!(
                "{now} | send_dial; cc: {cc}, last_value: {last_value}, value: {value}, changed: {}",
                last_value != value
            );
            midi_output_conn
                .send(&[CC_PREFIX + CC_CHANNEL, cc, value])
                .context("send_dial: failed to send CC")?;
        }

        {
            let mut locked_value_by_cc = self
                .value_by_cc
                .lock()
                .ok()
                .context("send_dial: failed to lock value_by_cc")?;

            locked_value_by_cc.insert(cc, value);
        };

        Ok(())
    }

    /// Send a pad state as a MIDI note message.
    pub fn send_pad(&self, note: u8, velocity: u8, desired_is_on: bool) -> Result<()> {
        let now = Local::now();

        assert!(
            note < 128,
            "{now} | send pad; note out of spec- note: {note}, velocity: {velocity}, desired_is_on: {desired_is_on}",
        );

        let mut midi_output_conn = self
            .output_conn
            .lock()
            .ok()
            .context("failed to lock mutex")?;

        let mut actual_is_on = {
            let locked_pad_is_on_by_note = self
                .pad_is_on_by_note
                .lock()
                .ok()
                .context("send_pad: failed to lock pad_is_on_by_note")?;

            match locked_pad_is_on_by_note.get(&note) {
                Some(last_is_on) => *last_is_on,
                None => false,
            }
        };

        let last_velocity = {
            let locked_velocity_by_note = self
                .velocity_by_note
                .lock()
                .ok()
                .context("send_pad: failed to lock velocity_by_note")?;

            match locked_velocity_by_note.get(&note) {
                Some(last_velocity) => *last_velocity,
                None => 255, // 255 is a sentinel because it's not possible
            }
        };

        if desired_is_on {
            if actual_is_on {
                if last_velocity != velocity {
                    println!(
                        "{now} | send_pad; state: aftertouch, note: {note}, last_velocity: {last_velocity}, velocity: {velocity}, changed: {}",
                        last_velocity != velocity
                    );
                    midi_output_conn
                        .send(&[CHAN_1_POLYPHONIC_AFTERTOUCH, note, velocity])
                        .context("send_pad: note aftertouch failed")?;
                }
            } else {
                println!("{now} | send_pad; state: on, note: {note}, velocity: {velocity}");
                midi_output_conn
                    .send(&[CHAN_1_NOTE_ON, note, velocity])
                    .context("send_pad: note on failed")?;

                actual_is_on = true;
            }
        } else {
            if actual_is_on {
                println!("{now} | send_pad; state: off, note: {note}, velocity: {velocity}");
                midi_output_conn
                    .send(&[CHAN_1_NOTE_OFF, note, velocity])
                    .context("send_pad: note off failed")?;

                actual_is_on = false;
            };
        }

        {
            let mut locked_pad_is_on_by_note = self
                .pad_is_on_by_note
                .lock()
                .ok()
                .context("send_pad: failed to lock pad_is_on_by_note")?;

            locked_pad_is_on_by_note.insert(note, actual_is_on);
        };

        {
            let mut locked_velocity_by_note = self
                .velocity_by_note
                .lock()
                .ok()
                .context("send_pad: failed to lock velocity_by_note")?;

            locked_velocity_by_note.insert(note, velocity);
        };

        Ok(())
    }

    /// Send a button press/release as a MIDI note on/off on channel 3.
    ///
    /// `index` is the decoded button index (0-41); the MIDI note number is
    /// `BUTTON_NOTE_BASE + index`. `pressed` selects note on (velocity 127) or
    /// note off (velocity 0). This method is edge-triggered by the caller: it
    /// emits one message per call and does not track prior state, so it should
    /// only be called on an actual press/release transition (see
    /// `decoder::button_edges`).
    pub fn send_button_note(&self, index: usize, pressed: bool) -> Result<()> {
        let now = Local::now();

        let note = BUTTON_NOTE_BASE + index as u8;

        assert!(
            note < 128,
            "{now} | send_button_note; note out of spec- index: {index}, note: {note}",
        );

        let status = if pressed {
            BUTTON_NOTE_ON
        } else {
            BUTTON_NOTE_OFF
        };
        let velocity = if pressed { 127 } else { 0 };

        let mut midi_output_conn = self
            .output_conn
            .lock()
            .ok()
            .context("failed to lock mutex")?;

        println!("{now} | send_button_note; index: {index}, note: {note}, pressed: {pressed}");

        midi_output_conn
            .send(&[status, note, velocity])
            .context("send_button_note: failed to send note")?;

        Ok(())
    }
}

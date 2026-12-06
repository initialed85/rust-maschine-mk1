//! `--test-hardware` demo: LED chase + display test patterns.
//!
//! Not part of the normal bridge path — `main.rs` spawns this when the flag
//! is given, so the LED and LCD subsystems can be verified by eye on real
//! hardware. Follows cabl's device-open sequence: init both displays, blank
//! them, push a frame, then run a loop that chases pad LEDs, rotates a group
//! button, and sweeps patterns across the two LCDs.

use crate::{display, leds};
use nusb::{io::EndpointWrite, transfer::Bulk};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const TICK: Duration = Duration::from_millis(250);

/// The eight group buttons, rotated one per two ticks.
const GROUP_BUTTONS: [leds::Button; 8] = [
    leds::Button::GroupA,
    leds::Button::GroupB,
    leds::Button::GroupC,
    leds::Button::GroupD,
    leds::Button::GroupE,
    leds::Button::GroupF,
    leds::Button::GroupG,
    leds::Button::GroupH,
];

/// Run the demo until the device throws an error (the thread then ends and
/// `main`'s supervision loop notices).
pub fn run(control: Arc<Mutex<EndpointWrite<Bulk>>>, mut display_writer: EndpointWrite<Bulk>) {
    // cabl's open sequence: init both displays, then blank + push a frame.
    for index in 0..=1u8 {
        if let Err(err) = display::init_display(&mut display_writer, index) {
            eprintln!("demo: init_display({}) failed: {:?}", index, err);
            return;
        }
    }

    let mut displays = [display::Display::new(), display::Display::new()];
    for (index, disp) in displays.iter_mut().enumerate() {
        if let Err(err) = display::send_frame(&mut display_writer, index as u8, disp.framebuffer())
        {
            eprintln!("demo: send_frame({}) failed: {:?}", index, err);
            return;
        }
    }

    let mut leds = leds::LedController::new();
    // Brighter-than-default backlight so the LCDs are easy to check.
    leds.set_display_backlight(0xFF);
    if let Err(err) = flush_leds(&mut leds, &control) {
        eprintln!("demo: initial LED flush failed: {:?}", err);
        return;
    }

    println!("test-hardware demo running — Ctrl-C to stop");
    let mut tick = 0u64;

    loop {
        tick += 1;

        //
        // LEDs: a four-pad chase window + one rotating group button
        //

        for pad in 0..16u8 {
            let phase = (tick + u64::from(pad)) % 16;
            leds.set_pad(pad, if phase < 4 { 255 } else { 0 });
        }
        let active = GROUP_BUTTONS[(tick / 2) as usize % GROUP_BUTTONS.len()];
        for button in GROUP_BUTTONS {
            leds.set_button(button, if button == active { 255 } else { 0 });
        }
        if let Err(err) = flush_leds(&mut leds, &control) {
            eprintln!("demo: LED flush failed: {:?}", err);
            return;
        }

        //
        // Display 0: border + a block sweeping left to right
        //

        displays[0].black();
        draw_rect_outline(&mut displays[0], 4, 4, 247, 56, 0);
        let block_x = 8 + ((tick * 4) % (display::DISPLAY_WIDTH as u64 - 40)) as usize;
        fill_rect(&mut displays[0], block_x, 20, 24, 24, 0);

        //
        // Display 1: a bar sweeping top to bottom
        //

        displays[1].black();
        let bar_y = ((tick * 4) % (display::DISPLAY_HEIGHT as u64 - 12)) as usize;
        fill_rect(&mut displays[1], 0, bar_y, display::DISPLAY_WIDTH, 8, 0);

        for (index, disp) in displays.iter_mut().enumerate() {
            if let Err(err) =
                display::send_frame(&mut display_writer, index as u8, disp.framebuffer())
            {
                eprintln!("demo: send_frame({}) failed: {:?}", index, err);
                return;
            }
        }

        std::thread::sleep(TICK);
    }
}

fn flush_leds(
    leds: &mut leds::LedController,
    control: &Arc<Mutex<EndpointWrite<Bulk>>>,
) -> std::io::Result<()> {
    // Recover from a poisoned lock rather than killing the demo: the control
    // endpoint is just bytes, its state survives a panic elsewhere.
    let mut writer = control.lock().unwrap_or_else(|err| err.into_inner());
    leds.flush(&mut *writer)
}

fn fill_rect(disp: &mut display::Display, x: usize, y: usize, w: usize, h: usize, stored: u8) {
    for dy in 0..h {
        for dx in 0..w {
            disp.set_pixel(x + dx, y + dy, stored);
        }
    }
}

fn draw_rect_outline(
    disp: &mut display::Display,
    x: usize,
    y: usize,
    w: usize,
    h: usize,
    stored: u8,
) {
    for dx in 0..w {
        disp.set_pixel(x + dx, y, stored);
        disp.set_pixel(x + dx, y + h - 1, stored);
    }
    for dy in 0..h {
        disp.set_pixel(x, y + dy, stored);
        disp.set_pixel(x + w - 1, y + dy, stored);
    }
}

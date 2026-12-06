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

/// Stored luminance of a lit (white) pixel on the real panel.
const LIT: u8 = 0x1F;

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
    // Backlight (LED slot 58) is camera-visible glare: 0xFF (the old demo
    // default) washes the LCDs out on a webcam. See `backlight_from_env`.
    let backlight = backlight_from_env();
    leds.set_display_backlight(backlight);
    println!("backlight slot 58 = {backlight:#04x} (MASCHINE_BACKLIGHT to change)");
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
        draw_rect_outline(&mut displays[0], 4, 4, 247, 56, LIT);
        let block_x = 8 + ((tick * 4) % (display::DISPLAY_WIDTH as u64 - 40)) as usize;
        fill_rect(&mut displays[0], block_x, 20, 24, 24, LIT);

        //
        // Display 1: a bar sweeping top to bottom
        //

        displays[1].black();
        let bar_y = ((tick * 4) % (display::DISPLAY_HEIGHT as u64 - 12)) as usize;
        fill_rect(&mut displays[1], 0, bar_y, display::DISPLAY_WIDTH, 8, LIT);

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

/// Backlight (LED slot 58) from `MASCHINE_BACKLIGHT` (hex `0x..` ok,
/// decimal ok), defaulting to cabl's 0x5C. Remember sudo strips the
/// environment: use `sudo MASCHINE_BACKLIGHT=0x10 ./binary`, not
/// `MASCHINE_BACKLIGHT=0x10 sudo ./binary`.
pub fn backlight_from_env() -> u8 {
    std::env::var("MASCHINE_BACKLIGHT")
        .ok()
        .and_then(|value| {
            let trimmed = value.trim();
            let hex = trimmed
                .strip_prefix("0x")
                .or_else(|| trimmed.strip_prefix("0X"));
            match hex {
                Some(rest) => u8::from_str_radix(rest, 16).ok(),
                None => trimmed.parse::<u8>().ok(),
            }
        })
        .unwrap_or(0x5C)
}

/// Polarity/luminance/orientation probe for `--display-probe`: each display
/// gets three vertical bands, left to right — display 0 dark|mid|lit,
/// display 1 lit|mid|dark. One hold settles four questions at once: whether
/// frame data reaches the controller, which stored value lights a pixel,
/// whether mid values render as grey, and whether the two panels share an
/// orientation (no per-display mirror).
pub fn probe(
    control: Arc<Mutex<EndpointWrite<Bulk>>>,
    mut display_writer: EndpointWrite<Bulk>,
) -> std::io::Result<()> {
    let backlight = backlight_from_env();
    {
        let mut leds = leds::LedController::new();
        leds.set_display_backlight(backlight);
        flush_leds(&mut leds, &control)?;
    }

    for index in 0..=1u8 {
        display::init_display(&mut display_writer, index)?;
    }

    let third = display::DISPLAY_WIDTH / 3;
    let mut bands0 = display::Display::new();
    let mut bands1 = display::Display::new();
    for y in 0..display::DISPLAY_HEIGHT {
        for x in 0..display::DISPLAY_WIDTH {
            let band = if x < third {
                0
            } else if x < 2 * third {
                16
            } else {
                LIT
            };
            bands0.set_pixel(x, y, band);
            bands1.set_pixel(
                x,
                y,
                if x < third {
                    LIT
                } else if x < 2 * third {
                    16
                } else {
                    0
                },
            );
        }
    }

    display::send_frame(&mut display_writer, 0, bands0.framebuffer())?;
    display::send_frame(&mut display_writer, 1, bands1.framebuffer())?;

    println!(
        "probe: backlight {backlight:#04x}, display0 = dark|mid|lit left->right, display1 = lit|mid|dark; holding 15s"
    );
    std::thread::sleep(Duration::from_secs(15));
    Ok(())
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

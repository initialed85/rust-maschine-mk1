use anyhow::{Result, anyhow};
use std::{
    io::{Read, Write},
    sync::{Arc, Mutex},
    thread,
    time::Duration,
};

mod decoder;
mod demo;
mod display;
mod leds;
mod midi;
mod usb;

use decoder::{DialState, PadState};
use midi::MidiManager;
use usb::{find_and_open_device, setup_device};

/// Mirror-mode LED writes are rate-limited: pressure pads stream velocity
/// reports and the firmware renders on receipt, so flushing every report
/// floods EP 0x01 OUT and makes pad light-up lag behind the hand. LED state
/// is always applied; skipped flushes coalesce into the next due write.
const LED_FLUSH_MIN_INTERVAL: Duration = Duration::from_millis(20);

static LED_TRACE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();

/// `MASCHINE_LED_TRACE=1` logs pad report arrivals and LED flush durations
/// to stderr for latency diagnosis.
fn led_trace_enabled() -> bool {
    *LED_TRACE.get_or_init(|| std::env::var("MASCHINE_LED_TRACE").is_ok())
}

fn main() -> Result<()> {
    let test_hardware = std::env::args().any(|arg| arg == "--test-hardware");
    let display_probe = std::env::args().any(|arg| arg == "--display-probe");
    let ep1_test = std::env::args().any(|arg| arg == "--ep1-test");
    let button_levels = std::env::args().any(|arg| arg == "--button-levels");

    // a minor starting at A0
    // i = pad = delta
    let pad_notes: Vec<u8> = vec![
        53, //  0 = 13 : = 0
        55, //  1 = 14 : + 2
        57, //  2 = 15 : + 2
        59, //  3 = 16 : + 2
        47, //  4 = 9  : - 12
        48, //  5 = 10 : + 2
        50, //  6 = 11 : + 2
        52, //  7 = 12 : + 2
        40, //  8 = 5  : - 12
        41, //  9 = 6  : + 2
        43, // 10 = 7  : + 2
        45, // 11 = 8  : + 2
        33, // 12 = 1  : - 12
        35, // 13 = 2  : + 2
        36, // 14 = 3  : + 2
        38, // 15 = 4  : + 2
    ];

    //
    // setup midi
    //

    let midi_manager = Arc::new(MidiManager::new()?);

    //
    // find and setup USB device
    //

    let device = find_and_open_device()?;
    let endpoints = setup_device(&device)?;

    //
    // spawn control writer thread (heartbeat)
    //

    //
    // The control endpoint (0x01) is shared: the heartbeat thread and the
    // optional --test-hardware LED demo both write through this mutex.
    //

    let control_writer = Arc::new(Mutex::new(endpoints.control_writer));

    if ep1_test {
        // Debug: which writes does the control endpoint (0x01 OUT) complete?
        // Vary length and content separately to tell a length threshold from
        // a wedged command parser. The heartbeat (4 bytes, 0x0B) is known to
        // complete; the LED block (33 bytes, 0x0C) is known to hang.
        let cases: Vec<(&str, Vec<u8>)> = vec![
            ("heartbeat-4B-0x0B", vec![0x0B, 0xFF, 0x02, 0x05]),
            ("zeros-4B", vec![0, 0, 0, 0]),
            ("zeros-8B", vec![0; 8]),
            ("zeros-32B", vec![0; 32]),
            ("zeros-33B", vec![0; 33]),
            ("zeros-34B", vec![0; 34]),
            ("zeros-64B", vec![0; 64]),
            ("zeros-512B", vec![0; 512]),
            ("ledblock-33B-0x0C", {
                let mut v = vec![0x0C, 0x00];
                v.extend(std::iter::repeat(0x10).take(31));
                v
            }),
            ("zeros-33B-0x0B-head", {
                let mut v = vec![0x0B];
                v.extend(std::iter::repeat(0).take(32));
                v
            }),
            ("0x0C-4B", vec![0x0C, 0, 0, 0]),
        ];
        let only: Option<usize> = std::env::var("EP1_CASE").ok().and_then(|v| v.parse().ok());
        for (idx, (name, buf)) in cases.iter().enumerate() {
            if only != Some(idx) && only.is_some() {
                continue;
            }
            let mut writer = control_writer.lock().unwrap_or_else(|err| err.into_inner());
            let start = std::time::Instant::now();
            let res = writer.write_all(buf).and_then(|_| writer.flush());
            let elapsed = start.elapsed();
            match res {
                Ok(()) => println!("ep1_test: {name} ({}B) => ok in {elapsed:?}", buf.len()),
                Err(err) => println!(
                    "ep1_test: {name} ({}B) => {err:?} after {elapsed:?}",
                    buf.len()
                ),
            }
            drop(writer);
            std::thread::sleep(Duration::from_millis(100));
        }
        return Ok(());
    }

    //
    // LED state mirroring (plain bridge mode only): pad pressure and the
    // button bitmap level drive the LEDs. --test-hardware's demo owns the
    // LEDs and --display-probe leaves them alone, so neither mirrors.
    //

    let mirror_leds = !test_hardware && !display_probe;
    let leds = Arc::new(Mutex::new(leds::LedController::new()));
    if mirror_leds {
        leds.lock()
            .unwrap_or_else(|err| err.into_inner())
            .set_display_backlight(demo::backlight_from_env());
    }
    let leds_for_buttons = Arc::clone(&leds);
    let leds_for_pads = Arc::clone(&leds);
    let control_for_buttons = Arc::clone(&control_writer);
    let control_for_pads = Arc::clone(&control_writer);

    // The probe runs *without* the heartbeat: cabl sends
    // {0x0B, 0xFF, 0x02, 0x05} once, after display init. If the 10 ms beat
    // resets the display controller, the probe only shows content when the
    // beat is absent.
    let heartbeat_control = Arc::clone(&control_writer);
    let control_writer_thread = if display_probe {
        None
    } else {
        Some(thread::spawn(move || -> Result<()> {
            loop {
                let buf = [0x0B, 0xFF, 0x02, 0x05];

                let mut writer = heartbeat_control
                    .lock()
                    .unwrap_or_else(|err| err.into_inner());
                let mut failed = false;
                match writer.write_all(&buf) {
                    Ok(()) => {
                        // nusb buffers small writes into 512-byte transfers;
                        // without this flush the heartbeat would never reach
                        // the device.
                        if let Err(err) = writer.flush() {
                            println!("control_writer; err: {:?}", err);
                            failed = true;
                        }
                    }
                    Err(err) => {
                        println!("control_writer; err: {:?}", err);
                        failed = true;
                    }
                }
                drop(writer);

                // A timed-out transfer is not cancelled by nusb and keeps the
                // endpoint busy; back off to ~5 Hz while failing so stale URBs
                // cannot pile up faster than the controller drains them.
                thread::sleep(Duration::from_millis(if failed { 200 } else { 10 }));
            }
        }))
    };

    //
    // spawn buttons and dials reader thread
    //

    let mut buttons_and_dials_reader = endpoints.buttons_and_dials_reader;
    let midi_for_buttons_dials = midi_manager.clone();

    let buttons_and_dials_reader_thread = thread::spawn(move || -> Result<()> {
        let mut dial_state = DialState::new();
        let mut last_buttons = [false; 42];
        let levels = button_levels;
        let t_start = std::time::Instant::now();
        let mut last_led_flush: Option<std::time::Instant> = None;

        loop {
            thread::sleep(Duration::from_millis(1));

            let mut read_buf: Vec<u8> = vec![0; 512];

            match buttons_and_dials_reader.read(&mut read_buf) {
                Ok(n) => {
                    let raw_msg = &read_buf[0..n];

                    if levels {
                        println!(
                            "{} | raw len {} {:02x?}",
                            chrono::Local::now().format("%Y-%m-%d %H:%M:%S%.f %z"),
                            raw_msg.len(),
                            raw_msg
                        );
                    }

                    // not sure what this message is- heartbeat maybe?
                    if raw_msg.len() <= 1 {
                        continue;
                    }

                    //
                    // handle buttons input
                    //

                    if raw_msg.len() == 8 {
                        if let Some(buttons) = decoder::decode_buttons(raw_msg) {
                            if levels {
                                for (i, &level) in buttons.iter().enumerate() {
                                    if level != last_buttons[i] {
                                        println!("btn {i}: {level}");
                                    }
                                }
                            }
                            // edge-triggered: only emit on press/release transitions
                            for (index, pressed) in decoder::button_edges(&buttons, &last_buttons) {
                                let res = midi_for_buttons_dials.send_button_note(index, pressed);
                                if res.is_err() {
                                    println!("{:?}", res);
                                }
                            }
                            last_buttons = buttons;

                            if mirror_leds {
                                let mut led_guard = leds_for_buttons
                                    .lock()
                                    .unwrap_or_else(|err| err.into_inner());
                                leds::mirror_buttons(&mut led_guard, &buttons);
                                let now = std::time::Instant::now();
                                if last_led_flush.map_or(true, |t| {
                                    now.duration_since(t) >= LED_FLUSH_MIN_INTERVAL
                                }) {
                                    last_led_flush = Some(now);
                                    let flush_start = std::time::Instant::now();
                                    let mut writer = control_for_buttons
                                        .lock()
                                        .unwrap_or_else(|err| err.into_inner());
                                    if let Err(err) = led_guard.flush(&mut *writer) {
                                        // LEDs are best-effort in mirror mode: a
                                        // wedged control endpoint must not take
                                        // the MIDI bridge down with it.
                                        println!("LED flush failed: {err:?}");
                                    }
                                    if led_trace_enabled() {
                                        eprintln!(
                                            "led_flush(btn) +{:.1}ms took={:.1}ms",
                                            t_start.elapsed().as_secs_f64() * 1000.0,
                                            flush_start.elapsed().as_secs_f64() * 1000.0
                                        );
                                    }
                                }
                            }
                        }
                    }

                    //
                    // handle dials input
                    //

                    if raw_msg.len() == 33 {
                        if dial_state.decode(raw_msg) {
                            for (i, n) in dial_state.values.iter().enumerate() {
                                let res = midi_for_buttons_dials.send_dial(i, *n);
                                if res.is_err() {
                                    println!("{:?}", res);
                                }
                            }
                        }
                    }
                }
                Err(_err) => {}
            }
        }
    });

    //
    // spawn pads reader thread
    //

    let mut pads_reader = endpoints.pads_reader;
    let midi_for_pads = midi_manager.clone();

    let pads_reader_thread = thread::spawn(move || -> Result<()> {
        let mut pad_state = PadState::new();
        let t_start = std::time::Instant::now();
        let mut last_led_flush: Option<std::time::Instant> = None;

        loop {
            thread::sleep(Duration::from_millis(1));

            let mut read_buf: Vec<u8> = vec![0; 512];

            match pads_reader.read(&mut read_buf) {
                Ok(n) => {
                    let raw_msg = &read_buf[0..n];

                    let changed = pad_state.decode(raw_msg);

                    for &(i, n) in &changed {
                        let res = midi_for_pads.send_pad(pad_notes[i], n, n > 0);
                        if res.is_err() {
                            println!("{:?}", res);
                        }
                    }

                    if mirror_leds && !changed.is_empty() {
                        if led_trace_enabled() {
                            eprintln!(
                                "pad_report +{:.1}ms changed={:?}",
                                t_start.elapsed().as_secs_f64() * 1000.0,
                                changed
                            );
                        }
                        let mut led_guard =
                            leds_for_pads.lock().unwrap_or_else(|err| err.into_inner());
                        leds::mirror_pads(&mut led_guard, &changed);
                        // Rate-limit writes (see LED_FLUSH_MIN_INTERVAL):
                        // state is always applied above; a skipped flush
                        // coalesces into the next due one.
                        let now = std::time::Instant::now();
                        if last_led_flush
                            .map_or(true, |t| now.duration_since(t) >= LED_FLUSH_MIN_INTERVAL)
                        {
                            last_led_flush = Some(now);
                            let flush_start = std::time::Instant::now();
                            let mut writer = control_for_pads
                                .lock()
                                .unwrap_or_else(|err| err.into_inner());
                            if let Err(err) = led_guard.flush(&mut *writer) {
                                println!("LED flush failed: {err:?}");
                            }
                            if led_trace_enabled() {
                                eprintln!(
                                    "led_flush(pad) +{:.1}ms took={:.1}ms",
                                    t_start.elapsed().as_secs_f64() * 1000.0,
                                    flush_start.elapsed().as_secs_f64() * 1000.0
                                );
                            }
                        }
                    }
                }
                Err(_err) => {}
            }
        }
    });

    //
    // optional one-shot display polarity probe (holds 15s, then exits)
    //

    if display_probe {
        demo::probe(Arc::clone(&control_writer), endpoints.display_writer)?;
        return Ok(());
    }

    //
    // optional --test-hardware demo thread (LEDs + LCDs)
    //

    let demo_thread = if test_hardware {
        let demo_control = Arc::clone(&control_writer);
        Some(thread::spawn(move || {
            demo::run(demo_control, endpoints.display_writer)
        }))
    } else {
        None
    };

    //
    // just wait for something to explode
    //

    loop {
        thread::sleep(Duration::from_millis(1000));

        if let Some(handle) = control_writer_thread.as_ref() {
            if handle.is_finished() {
                return Err(anyhow!("control writer thread finished"));
            }
        }

        if buttons_and_dials_reader_thread.is_finished() {
            return Err(anyhow!(
                "buttons and dials reader thread finished: {:?}",
                buttons_and_dials_reader_thread.join()
            ));
        }

        if pads_reader_thread.is_finished() {
            return Err(anyhow!(
                "pads reader thread finished: {:?}",
                pads_reader_thread.join()
            ));
        }

        if let Some(handle) = demo_thread.as_ref() {
            if handle.is_finished() {
                return Err(anyhow!("demo thread finished"));
            }
        }
    }
}

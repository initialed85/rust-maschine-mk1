# rust-maschine-mk1

# status: working for pads, dials, buttons, LEDs and LCDs

Some hacking to get an old Maschine Mk1 that [@lowaa](https://github.com/lowaa) gave me working on contemporary OSes- at least
works on macOS at the moment but because it's using [boddlnagg/midir](https://github.com/boddlnagg/midir)
under the hood, in theory it should work on Linux as well (and maybe Windows? I dunno).

Props to [shaduzlabs/cabl](https://github.com/shaduzlabs/cabl) and [quasart/cabl](https://github.com/quasart/cabl) for having
done the hard part of the reverse engineering already.

## Tasks

- Pads
  - [DONE] Read / decode them
  - [DONE] Make the send A minor from A0
  - [DONE] Make them do polyphonic aftertouch
  - [TODO] Make them configurable
  - [DONE] LED backlights (see [LEDs and displays](#leds-and-displays))
- Dials
  - [DONE] Read / decode them
  - [DONE] Make them send MIDI CC messages
- Buttons
  - [DONE] Read / decode them
  - [DONE] Make them send MIDI messages (note on/off on channel 3, see [MIDI mapping](#midi-mapping))
  - [DONE] LED backlights (see [LEDs and displays](#leds-and-displays))
- Displays
  - [DONE] Make them do literally anything (see [LEDs and displays](#leds-and-displays))
  - [TODO] Some kinda TUI abstraction?
- Overall
  - [TODO] Change to some kind message-passing / channel-driven approach
  - [DONE] Split into modules (`src/usb.rs`, `src/midi.rs`, `src/decoder.rs`)
  - [DONE] Add some tests (`cargo test`, decoder + button-edge logic)
  - [TODO] Retry loops (e.g. avoid needing to restart on device reconnection)
- Stretch DevEx
  - [TODO] Split device input and MIDI output into different subprocesses w/ RPC to maintain MIDI connection during hot reloads

## Building and running

```shell
cargo build --release && sudo target/debug/rust_maschine_mk1
```

## Usage

- Plug in your Maschine Mk1
- Build + run the code
- MIDI output named `rust-maschine-mk1-midi-out-virtual` should be created
  - I've just been using [Bespoke](https://www.bespokesynth.com/) but given it's a MIDI device, it should work with anything

## LEDs and displays

The MK1 has 16 pad LEDs, ~40 button LEDs, two display backlights and two
255×64 monochrome LCDs. All of it is driven from userspace over the same USB
interface as the input:

- **LEDs** (`src/leds.rs`): a 62-slot brightness buffer (0–255 per slot),
  ported from cabl. Pads map to slots in a zigzag (`slot = 15 - pad`);
  buttons map by *name*, because cabl's `Button` and `Led` enums are in
  different orders (e.g. the group buttons run backwards between them).
  Changed slots are pushed as two 31-byte blocks with `{0x0C, offset}`
  headers to the control endpoint (`0x01`); unchanged groups are skipped.
  Slot 58 is the display backlight (cabl's default is `0x5C`).
- **Displays** (`src/display.rs`): two 10880-byte framebuffers (255×64,
  5 bits per pixel, 3 pixels per 2 bytes). Pixels are *not* inverted on the
  real panel: stored `0x1F` (all bits set) is lit, `0` is dark. (cabl's
  `GDisplayMaschineMK1` inverts the other way round; a close-up webcam probe
  of a stored 0x00/0xFF split on 2026-12-06 rendered 0x00 dark, so cabl's
  convention appears to be wrong for the hardware and ours follows the
  panel.) cabl's `initDisplay` register sequence and `sendFrame`
  22-chunk framing are ported over and written to the display endpoint
  (`0x08`).

To see it work on real hardware:

```shell
sudo target/release/rust_maschine_mk1 --test-hardware
```

That runs the normal bridge plus a demo loop: a four-pad chase window on the
pad LEDs, the group buttons rotating, a block sweeping across display 0 and
a bar sweeping down display 1.

Two knobs help when verifying on hardware:

- `MASCHINE_BACKLIGHT` (hex `0x..` or decimal, default cabl's `0x5C`) sets
  LED slot 58, the display backlight. Remember `sudo VAR=val ./binary`, not
  `VAR=val sudo ./binary` — sudo strips the environment.
- `--display-probe` pushes static test bands (each display dark|mid|lit,
  then mirrored) and holds them for 15 s, without the heartbeat, for
  camera checks. The "dark" pixels are not black: the backlight glows
  through them, so from far away both displays clip to a uniform white slab
  on a webcam. Get close to one panel at a time and auto-exposure is happy.
  (The GNOME camera util's preview is mirrored; frames captured straight
  from `/dev/videoN` are not.)

One gotcha worth knowing: the control-endpoint heartbeat (`{0x0B, 0xFF, 0x02,
0x05}` every 10 ms) needs an explicit `flush()` — nusb buffers small writes
into 512-byte transfers, so without it the heartbeat (and any small LED
block) never actually reaches the device.

In plain bridge mode the bridge also *mirrors* input state onto the LEDs:
pad brightness tracks pressure (MIDI velocity 0–127 scaled to the LED's
0–255), and each button lights while its bit is set in the type-0x04 report
bitmap. Hardware check (2026-12-07): the MK1 reports that bitmap **momentary**
— play does not latch in firmware no matter how long it is held — so
"lit while the bit is set" is exact, and host-driven toggle feedback (the
Push-style convention) stays phase 2. Writes are rate-limited to 50 Hz with
latest-state coalescing: pressure pads stream velocity reports, and flushing
every one floods EP 0x01 while the firmware renders, which made pad
light-up lag the hand. `MASCHINE_LED_TRACE=1` logs report arrivals and flush
durations to stderr for latency diagnosis.

## MIDI mapping

All output goes to the single virtual port `rust-maschine-mk1-midi-out-virtual`. The three
input sources are kept on separate MIDI channels so they can't collide:

| Source | Channel | Message(s) |
|--------|---------|------------|
| Pads | 1 | Note on/off (notes 33–59, A minor) + poly aftertouch (`0xA0`) |
| Dials | 2 | Control Change, CC 7 and 70–79 |
| Buttons | 3 | Note on (`0x92`, velocity 127) on press, note off (`0x82`, velocity 0) on release |

### Buttons

The USB button report (endpoint `0x81`, 8 bytes) is decoded by `decoder::decode_buttons`
into 42 boolean states. Button *N* is bit *N mod 8* of report byte *1 + N div 8* (byte 1
holds buttons 0–7, byte 6 holds buttons 40–41); byte 0 is a framing/type byte and everything
above button 41 (bits 2–7 of byte 6, and byte 7) is unused. This bit layout matches
[shaduzlabs/cabl](https://github.com/shaduzlabs/cabl)
(`MaschineMK1::Button`, read via `transfer[1 + (pos >> 3)] & (1 << (pos % 8))`), so the
decoded index maps 1:1 onto cabl's reverse-engineered button names:

MIDI note = `60 + index` on channel 3.

| Index | Button | Index | Button | Index | Button |
|------:|--------|------:|--------|------:|--------|
| 0 | Mute | 14 | TransportLeft | 28 | AutoWrite |
| 1 | Solo | 15 | Loop | 29 | BrowseRight |
| 2 | Select | 16 | GroupE | 30 | Sampling |
| 3 | Duplicate | 17 | GroupF | 31 | Step |
| 4 | Navigate | 18 | GroupG | 32 | DisplayButton8 |
| 5 | Keyboard (PadMode) | 19 | GroupH | 33 | DisplayButton7 |
| 6 | Pattern | 20 | GroupD | 34 | DisplayButton6 |
| 7 | Scene | 21 | GroupC | 35 | DisplayButton5 |
| 8 | *(reserved / unused)* | 22 | GroupB | 36 | DisplayButton4 |
| 9 | Rec | 23 | GroupA | 37 | DisplayButton3 |
| 10 | Erase | 24 | Control | 38 | DisplayButton2 |
| 11 | Shift | 25 | Browse | 39 | DisplayButton1 |
| 12 | Grid | 26 | BrowseLeft | 40 | NoteRepeat |
| 13 | TransportRight | 27 | Snap | 41 | Play |

Buttons are edge-triggered: a note on is sent only on the press transition and a note off
only on the release transition (never repeated while held).

To confirm which physical button a given index is, run the bridge and press buttons — every
press/release is logged as `send_button_note; index: N, ...` — or watch the virtual port
with a MIDI monitor (e.g. `aseqdump -p "rust-maschine-mk1-midi-out-virtual"`) and note the
note numbers. Index 8 is a gap in cabl's mapping (no named button) and should never fire.

### Pads

The pad report (endpoint `0x84`) is decoded by `decoder::PadState::decode`. Each 2-byte
chunk encodes one pad: the high nibble of the first byte is the pad index (0–15), the low
12 bits are the velocity. Pad indices are read top-row-first, so the grid maps as:

|        | col 0 | col 1 | col 2 | col 3 |
|--------|-------|-------|-------|-------|
| row 0 (top)    | idx 0  (pad 13) | idx 1  (pad 14) | idx 2  (pad 15) | idx 3  (pad 16) |
| row 1          | idx 4  (pad 9)  | idx 5  (pad 10) | idx 6  (pad 11) | idx 7  (pad 12) |
| row 2          | idx 8  (pad 5)  | idx 9  (pad 6)  | idx 10 (pad 7)  | idx 11 (pad 8)  |
| row 3 (bottom) | idx 12 (pad 1)  | idx 13 (pad 2)  | idx 14 (pad 3)  | idx 15 (pad 4)  |

(`pad N` is the number silkscreened on the Maschine; the standard layout numbers pads 1–16
bottom-left to top-right.) The MIDI note sent for each pad is in the `pad_notes` array in
`src/main.rs` (A minor from A0).

## Linux notes

The bridge has been verified working on Linux (CachyOS): it opens the device, claims the
interface, and emits MIDI for pads, dials and buttons.

On Linux the `snd-usb-caiaq` kernel driver grabs the Maschine's interface, which would
otherwise make `claim_interface`/`set_configuration` fail with `EBUSY`. `usb.rs`
(`KernelDriverGuard`) detaches the kernel driver before claiming the interface and
re-attaches it on clean exit.

**Caveat:** the re-attach happens in `Drop`, which does **not** run when the process is
killed by a signal (e.g. `Ctrl-C`/SIGINT, `timeout`/SIGTERM, or a crash). After an
abnormal exit the kernel driver stays detached, so the Maschine won't behave as a normal
caiaq audio device until you replug it (or just run the bridge again — it will claim the
already-free interface and work immediately).

## Troubleshooting: control endpoint (0x01 OUT) writes time out

Failure signature: bulk writes to the control endpoint (0x01 OUT) time out —
heartbeat and LED flush fail — while the display endpoint (0x08 OUT) and both
IN endpoints (0x81, 0x84) keep working. The wedge is **transient**: it lasts
minutes and self-recovers as the host controller drains, which is why runs
kept appearing to contradict each other (single-shot writes fine, streams
wedged, "≥8 B is dead" until it wasn't).

Root cause (found 2026-12-07, fixed in the same tree): nusb does **not**
cancel a transfer that times out, and `flush()` submits unconditionally. The
original 10 ms write timeout therefore left a stale URB in the controller
queue on every transient device-busy spike; the 100 Hz heartbeat and LED
flushes piled more on top, the firmware's OUT parser desynced and NAK'd
everything, and the endpoint stayed wedged until the controller gave up on
the queue. Before the refactor that introduced the 10 ms timeout there was
no timeout at all, which is why this never happened for weeks.

What the code does now:

- default write timeout 500 ms (healthy writes are ~60 µs; device busy spikes
  reach a few hundred ms), overridable with `MASCHINE_WRITE_TIMEOUT_MS`
- the heartbeat backs off to ~5 Hz while a write is failing, so stale URBs
  cannot pile up faster than they drain
- a failed LED flush no longer kills the bridge; MIDI keeps flowing

Diagnosis if it still happens: `--ep1-test` writes a ladder of buffers
(4 B … 512 B, different head bytes) to 0x01 and prints ok/timeout plus
elapsed time per case (`EP1_CASE=N` for a single case). A wedge that
self-recovers within minutes is the stale-URB signature; a wedge that
survives a device power-cycle would point elsewhere.

## Iterating

I normally run two shells:

```shell
# shell 1
find Cargo.toml src | entr -n -r -cc -s "sleep 1 ; cargo build"

# shell 2
find target/debug/rust_maschine_mk1 | entr -n -r -cc -s "time RUST_LOG=trace target/debug/rust_maschine_mk1; echo ''; date"
```

Then I'll have Bespoke Synth running to message around with the controller fed into an instrument or VST or something.

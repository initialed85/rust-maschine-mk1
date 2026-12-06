//! The two 255×64 LCD displays on the Maschine MK1.
//!
//! Ported from shaduzlabs/cabl (`MaschineMK1::initDisplay`,
//! `MaschineMK1::sendFrame` and `GDisplayMaschineMK1`, MIT license).
//!
//! Geometry comes from cabl's `CanvasBase<255, 64, 10880, 22>`: 255×64
//! pixels, 170 bytes per row, 10880 bytes per framebuffer, sent as 22 chunks
//! (502 + 20×502 + 338) to the display endpoint (0x08).
//!
//! Pixels are packed 5 bits each, 3 pixels per 2 bytes, *non-inverted* on
//! the real panel: a set bit is lit and a clear bit is dark, so black fills
//! 0x00 and white fills 0xFF. (cabl's `GDisplayMaschineMK1` inverts —
//! black `fill(0xFF)` — but the hardware probe of 2026-12-06, a close-up
//! webcam of a stored 0x00/0xFF split, rendered 0x00 dark and 0xFF lit,
//! the opposite way round.) [`Display::set_pixel`] takes that stored
//! 5-bit luminance directly: 0 = dark, 31 = lit.

use std::io::Write;
use std::thread;
use std::time::Duration;

/// Display width in pixels (cabl `CanvasBase` W).
pub const DISPLAY_WIDTH: usize = 255;
/// Display height in pixels (cabl `CanvasBase` H).
pub const DISPLAY_HEIGHT: usize = 64;
/// Bytes per row: 255 px × 5 bits = 85 three-pixel groups × 2 bytes.
pub const ROW_BYTES: usize = 170;
/// Full framebuffer size (cabl `CanvasBase` SIZE): 170 × 64 = 10880.
pub const DISPLAY_SIZE: usize = ROW_BYTES * DISPLAY_HEIGHT;
/// Payload bytes per frame chunk, except the last (338).
pub const CHUNK_SIZE: usize = 502;
/// Chunks per frame: 502 + 20×502 + 338 = 10880 (cabl NCHUNKS).
pub const N_CHUNKS: usize = 22;

/// One display's framebuffer, with cabl's pixel packing.
#[derive(Debug)]
pub struct Display {
    framebuffer: [u8; DISPLAY_SIZE],
}

impl Display {
    /// New display in the post-init state: black (all pixels dark).
    pub fn new() -> Self {
        Self {
            framebuffer: [0x00; DISPLAY_SIZE],
        }
    }

    /// Fill every pixel with a raw inverted 5-bit-per-pixel value.
    pub fn fill(&mut self, value: u8) {
        self.framebuffer.fill(value);
    }

    /// Black screen (every pixel dark, stored 0).
    pub fn black(&mut self) {
        self.fill(0x00);
    }

    /// White screen (every pixel lit, stored 31 in each 5-bit group).
    #[allow(dead_code)] // API for future callers; the demo only uses set_pixel
    pub fn white(&mut self) {
        self.fill(0xFF);
    }

    /// Set one pixel to a raw 5-bit luminance: 0 = dark (black), 31 = lit
    /// (white). Only the pixel's 5 bits are touched — neighbouring pixels in
    /// the same 2-byte group are preserved.
    ///
    /// Out-of-range coordinates are ignored, like cabl's `setPixel`.
    pub fn set_pixel(&mut self, x: usize, y: usize, stored: u8) {
        if x >= DISPLAY_WIDTH || y >= DISPLAY_HEIGHT {
            return;
        }
        let stored = stored & 0x1F;
        let byte = ROW_BYTES * y + (x / 3) * 2;
        match x % 3 {
            0 => {
                // Pixel occupies bits 7:3 of `byte`; bits 2:0 are padding
                // (cabl ORs them to 1, we preserve whatever is there).
                self.framebuffer[byte] = (self.framebuffer[byte] & 0x07) | (stored << 3);
            }
            1 => {
                // Top 3 bits of the pixel go in bits 2:0 of `byte`, the
                // bottom 2 bits in bits 7:6 of `byte + 1`.
                self.framebuffer[byte] = (self.framebuffer[byte] & 0xF8) | (stored >> 2);
                self.framebuffer[byte + 1] =
                    (self.framebuffer[byte + 1] & 0x3F) | ((stored & 0x03) << 6);
            }
            _ => {
                // Pixel occupies bits 4:0 of `byte + 1`; bit 5 is padding.
                self.framebuffer[byte + 1] = (self.framebuffer[byte + 1] & 0xE0) | stored;
            }
        }
    }

    /// Read one pixel back as its raw 5-bit luminance (0 = dark, 31 = lit).
    /// Out-of-range reads return 0.
    #[allow(dead_code)] // API for future callers; exercised by the tests
    pub fn pixel(&self, x: usize, y: usize) -> u8 {
        if x >= DISPLAY_WIDTH || y >= DISPLAY_HEIGHT {
            return 0;
        }
        let byte = ROW_BYTES * y + (x / 3) * 2;
        match x % 3 {
            0 => (self.framebuffer[byte] >> 3) & 0x1F,
            1 => {
                ((self.framebuffer[byte] & 0x07) << 2) | ((self.framebuffer[byte + 1] & 0xC0) >> 6)
            }
            _ => self.framebuffer[byte + 1] & 0x1F,
        }
    }

    /// Borrow the raw framebuffer (for [`frame_transfers`] and tests).
    pub fn framebuffer(&self) -> &[u8; DISPLAY_SIZE] {
        &self.framebuffer
    }
}

impl Default for Display {
    fn default() -> Self {
        Self::new()
    }
}

/// cabl's `initDisplay()`: the controller register-init writes for one
/// display, in order, each paired with the pause (ms) cabl takes *after* it
/// (0 = none). `d = display_index << 1` is the per-display address prefix.
pub fn init_transfers(display_index: u8) -> Vec<(Vec<u8>, u64)> {
    debug_assert!(display_index <= 1, "display index must be 0 or 1");
    let d = display_index << 1;
    let reg = |payload: &[u8]| {
        let mut v = vec![d, 0x00];
        v.extend_from_slice(payload);
        v
    };
    vec![
        (reg(&[0x01, 0x30]), 0),
        (reg(&[0x04, 0xCA, 0x04, 0x0F, 0x00]), 20),
        (reg(&[0x02, 0xBB, 0x00]), 0),
        (reg(&[0x01, 0xD1]), 0),
        (reg(&[0x01, 0x94]), 0),
        (reg(&[0x03, 0x81, 0x1E, 0x02]), 20),
        (reg(&[0x02, 0x20, 0x08]), 20),
        (reg(&[0x02, 0x20, 0x0B]), 20),
        (reg(&[0x01, 0xA6]), 0),
        (reg(&[0x01, 0x31]), 0),
        (reg(&[0x04, 0x32, 0x00, 0x00, 0x05]), 0),
        (reg(&[0x01, 0x34]), 0),
        (reg(&[0x01, 0x30]), 0),
        (reg(&[0x04, 0xBC, 0x00, 0x01, 0x02]), 0),
        (reg(&[0x03, 0x75, 0x00, 0x3F]), 0),
        (reg(&[0x03, 0x15, 0x00, 0x54]), 0),
        (reg(&[0x01, 0x5C]), 0),
        (reg(&[0x01, 0x25]), 20),
        (reg(&[0x01, 0xAF]), 20),
        (reg(&[0x04, 0xBC, 0x02, 0x01, 0x01]), 0),
        (reg(&[0x01, 0xA6]), 0),
        (reg(&[0x03, 0x81, 0x25, 0x02]), 0),
    ]
}

/// cabl's `sendFrame()`: every transfer needed to push one framebuffer to
/// one display — two register pokes, then the 22 data chunks.
///
/// Chunk 0 carries header `{d, 0x01, 0xF7, 0x5C}` (502 bytes), the 20 middle
/// chunks `{d + 1, 0x01, 0xF6}` (502 bytes each) and the last chunk
/// `{d + 1, 0x01, 0x52}` (338 bytes).
pub fn frame_transfers(display_index: u8, framebuffer: &[u8; DISPLAY_SIZE]) -> Vec<Vec<u8>> {
    debug_assert!(display_index <= 1, "display index must be 0 or 1");
    let d = display_index << 1;
    let mut out = Vec::with_capacity(2 + N_CHUNKS);

    // Register pokes that precede the pixel data (also in `initDisplay`).
    out.push(vec![d, 0x00, 0x03, 0x75, 0x00, 0x3F]);
    out.push(vec![d, 0x00, 0x03, 0x15, 0x00, 0x54]);

    // First chunk.
    let mut chunk = vec![d, 0x01, 0xF7, 0x5C];
    chunk.extend_from_slice(&framebuffer[0..CHUNK_SIZE]);
    out.push(chunk);

    // Middle chunks.
    let d1 = d + 1;
    for chunk_index in 1..N_CHUNKS - 1 {
        let mut chunk = vec![d1, 0x01, 0xF6];
        let start = chunk_index * CHUNK_SIZE;
        chunk.extend_from_slice(&framebuffer[start..start + CHUNK_SIZE]);
        out.push(chunk);
    }

    // Last chunk (338 bytes).
    let mut chunk = vec![d1, 0x01, 0x52];
    let start = (N_CHUNKS - 1) * CHUNK_SIZE;
    chunk.extend_from_slice(&framebuffer[start..DISPLAY_SIZE]);
    out.push(chunk);

    out
}

/// Run cabl's `initDisplay()` against a display endpoint writer: every
/// register write, flushed as its own transfer, with cabl's pauses.
pub fn init_display(writer: &mut impl Write, display_index: u8) -> std::io::Result<()> {
    for (packet, pause_ms) in init_transfers(display_index) {
        writer.write_all(&packet)?;
        writer.flush()?;
        if pause_ms > 0 {
            thread::sleep(Duration::from_millis(pause_ms));
        }
    }
    Ok(())
}

/// Run cabl's `sendFrame()` against a display endpoint writer: the register
/// pokes plus all 22 chunks, each flushed as its own transfer.
pub fn send_frame(
    writer: &mut impl Write,
    display_index: u8,
    framebuffer: &[u8; DISPLAY_SIZE],
) -> std::io::Result<()> {
    for packet in frame_transfers(display_index, framebuffer) {
        writer.write_all(&packet)?;
        writer.flush()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_display_is_black() {
        let display = Display::new();
        assert!(display.framebuffer().iter().all(|&b| b == 0x00));
    }

    #[test]
    fn pixel_roundtrip_over_whole_grid() {
        let mut display = Display::new();
        for y in 0..DISPLAY_HEIGHT {
            for x in 0..DISPLAY_WIDTH {
                let value = ((x * 7 + y * 13) % 23) as u8 & 0x1F;
                display.set_pixel(x, y, value);
                assert_eq!(display.pixel(x, y), value, "pixel ({}, {})", x, y);
            }
        }
    }

    #[test]
    fn neighbouring_pixels_in_a_group_do_not_clobber() {
        let mut display = Display::new();
        // Group 0 of row 0: pixels 0, 1, 2.
        display.set_pixel(0, 0, 5);
        display.set_pixel(1, 0, 17);
        display.set_pixel(2, 0, 31);
        assert_eq!(display.pixel(0, 0), 5);
        assert_eq!(display.pixel(1, 0), 17);
        assert_eq!(display.pixel(2, 0), 31);

        // Rewriting the middle pixel leaves its neighbours alone.
        display.set_pixel(1, 0, 0);
        assert_eq!(display.pixel(0, 0), 5);
        assert_eq!(display.pixel(1, 0), 0);
        assert_eq!(display.pixel(2, 0), 31);
    }

    #[test]
    fn out_of_range_is_ignored() {
        let mut display = Display::new();
        display.set_pixel(DISPLAY_WIDTH, 0, 0);
        display.set_pixel(0, DISPLAY_HEIGHT, 0);
        display.set_pixel(usize::MAX, usize::MAX, 0);
        assert!(display.framebuffer().iter().all(|&b| b == 0x00));
        assert_eq!(display.pixel(DISPLAY_WIDTH, 0), 0);
    }

    #[test]
    fn white_pixel_on_black_canvas_sets_bits() {
        // Real-panel polarity: lit = set bits. Drawing white (stored 31)
        // on a fresh 0x00 canvas must set the pixel's bits across the
        // three bit layouts, and leave the one true padding bit clear.
        let mut display = Display::new();
        display.set_pixel(0, 0, 31); // case 0: bits 7:3 of byte 0
        display.set_pixel(1, 0, 31); // case 1: bits 2:0 of byte 0 + 7:6 of byte 1
        display.set_pixel(2, 0, 31); // case 2: bits 4:0 of byte 1
        assert_eq!(display.framebuffer()[0], 0xFF);
        // byte 1: pixel 1's bottom bits (0xC0) | pixel 2 (0x1F); bit 5 is
        // padding and was never written, so it stays clear on a 0x00 canvas.
        assert_eq!(display.framebuffer()[1], 0xDF);
        assert_eq!(display.pixel(0, 0), 31);
        assert_eq!(display.pixel(1, 0), 31);
        assert_eq!(display.pixel(2, 0), 31);
    }

    #[test]
    fn frame_transfers_match_cabl_layout() {
        let framebuffer = [0xA5u8; DISPLAY_SIZE];
        let transfers = frame_transfers(0, &framebuffer);

        // 2 register pokes + 22 chunks.
        assert_eq!(transfers.len(), 2 + N_CHUNKS);
        assert_eq!(transfers[0], vec![0x00, 0x00, 0x03, 0x75, 0x00, 0x3F]);
        assert_eq!(transfers[1], vec![0x00, 0x00, 0x03, 0x15, 0x00, 0x54]);

        // First chunk: {d, 0x01, 0xF7, 0x5C} + 502 bytes.
        assert_eq!(transfers[2].len(), 4 + CHUNK_SIZE);
        assert_eq!(&transfers[2][0..4], &[0x00, 0x01, 0xF7, 0x5C]);
        assert!(transfers[2][4..].iter().all(|&b| b == 0xA5));

        // 20 middle chunks: {d+1, 0x01, 0xF6} + 502 bytes.
        for i in 3..23 {
            assert_eq!(transfers[i].len(), 3 + CHUNK_SIZE);
            assert_eq!(&transfers[i][0..3], &[0x01, 0x01, 0xF6]);
        }

        // Last chunk: {d+1, 0x01, 0x52} + 338 bytes.
        assert_eq!(transfers[23].len(), 3 + (DISPLAY_SIZE - 21 * CHUNK_SIZE));
        assert_eq!(&transfers[23][0..3], &[0x01, 0x01, 0x52]);
        assert_eq!(DISPLAY_SIZE - 21 * CHUNK_SIZE, 338);
    }

    #[test]
    fn frame_chunks_reassemble_to_framebuffer() {
        // A recognisable pattern so slice mistakes can't hide.
        let mut framebuffer = [0u8; DISPLAY_SIZE];
        for (i, byte) in framebuffer.iter_mut().enumerate() {
            *byte = (i % 251) as u8;
        }

        for index in 0..=1u8 {
            let transfers = frame_transfers(index, &framebuffer);
            let mut reassembled = Vec::new();
            // Skip the two register pokes.
            for packet in &transfers[2..] {
                let header_len = if packet[2] == 0xF7 { 4 } else { 3 };
                reassembled.extend_from_slice(&packet[header_len..]);
            }
            assert_eq!(reassembled.len(), DISPLAY_SIZE);
            assert_eq!(reassembled, framebuffer, "display {}", index);

            // The d byte alternates between the two display halves.
            let d = index << 1;
            assert_eq!(transfers[2][0], d);
            assert_eq!(transfers[3][0], d + 1);
        }
    }

    #[test]
    fn init_transfers_match_cabl_source() {
        // Transcribed from MaschineMK1::initDisplay in cabl; each packet is
        // {d, 0x00, ...} with d = display_index << 1 (0x00 for display 0).
        let expected: Vec<(Vec<u8>, u64)> = vec![
            (vec![0x00, 0x00, 0x01, 0x30], 0),
            (vec![0x00, 0x00, 0x04, 0xCA, 0x04, 0x0F, 0x00], 20),
            (vec![0x00, 0x00, 0x02, 0xBB, 0x00], 0),
            (vec![0x00, 0x00, 0x01, 0xD1], 0),
            (vec![0x00, 0x00, 0x01, 0x94], 0),
            (vec![0x00, 0x00, 0x03, 0x81, 0x1E, 0x02], 20),
            (vec![0x00, 0x00, 0x02, 0x20, 0x08], 20),
            (vec![0x00, 0x00, 0x02, 0x20, 0x0B], 20),
            (vec![0x00, 0x00, 0x01, 0xA6], 0),
            (vec![0x00, 0x00, 0x01, 0x31], 0),
            (vec![0x00, 0x00, 0x04, 0x32, 0x00, 0x00, 0x05], 0),
            (vec![0x00, 0x00, 0x01, 0x34], 0),
            (vec![0x00, 0x00, 0x01, 0x30], 0),
            (vec![0x00, 0x00, 0x04, 0xBC, 0x00, 0x01, 0x02], 0),
            (vec![0x00, 0x00, 0x03, 0x75, 0x00, 0x3F], 0),
            (vec![0x00, 0x00, 0x03, 0x15, 0x00, 0x54], 0),
            (vec![0x00, 0x00, 0x01, 0x5C], 0),
            (vec![0x00, 0x00, 0x01, 0x25], 20),
            (vec![0x00, 0x00, 0x01, 0xAF], 20),
            (vec![0x00, 0x00, 0x04, 0xBC, 0x02, 0x01, 0x01], 0),
            (vec![0x00, 0x00, 0x01, 0xA6], 0),
            (vec![0x00, 0x00, 0x03, 0x81, 0x25, 0x02], 0),
        ];
        assert_eq!(init_transfers(0), expected);

        // Display 1 is the same sequence with d = 0x02.
        let display1 = init_transfers(1);
        assert_eq!(display1.len(), expected.len());
        for (i, (packet, _)) in display1.iter().enumerate() {
            let mut want = expected[i].0.clone();
            want[0] = 0x02;
            assert_eq!(packet, &want, "transfer {}", i);
        }
    }

    #[test]
    fn geometry_constants() {
        assert_eq!(ROW_BYTES * DISPLAY_HEIGHT, DISPLAY_SIZE);
        assert_eq!(DISPLAY_SIZE, 10880);
        // 255 px = 85 groups of 3.
        assert_eq!(DISPLAY_WIDTH / 3 * 2, ROW_BYTES);
        assert_eq!(CHUNK_SIZE * (N_CHUNKS - 1) + 338, DISPLAY_SIZE);
    }
}

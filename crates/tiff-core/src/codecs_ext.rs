//! Extended pure-Rust TIFF codecs (WebP, CCITT RLE, Fax3 1D/2D, Thunderscan, SGI LogLuv).
//!
//! This module contains encoders/decoders for compression schemes that
//! are not covered by the core codecs:
//!
//! * WebP (TIFF Compression=50001; encoded with `image-webp`)
//! * CCITT Modified Huffman RLE (TIFF Compression=2)
//! * CCITT Group 3, 1-D & 2-D (TIFF Compression=3, `GROUP3OPTIONS=0/1/4`)
//! * Thunderscan (TIFF Compression=32809; decoding only)
//! * SGI LogLuv24 / LogLuv32 (TIFF Compression=34677 / 34676; decoding only)
//!
//! All functions are safe Rust (`#![forbid(unsafe_code)]` applies at the
//! crate root) and validate their inputs before indexing any buffer.

use crate::error::{CoreResult, TiffCoreError};
use fax34::BitReader as _;
use fax34::Bits;

/// Build lookup tables indexed by run length for the Modified Huffman
/// terminating codes (0..=63) and makeup codes (multiples of 64 up to
/// 2560) for white and black runs.
///
/// Returns `(white_table, black_table)`, each of length 2561, where the
/// index is a run length that appears in `fax34::maps::{white, black}::ENTRIES`.
fn mh_tables() -> (Vec<Option<Bits>>, Vec<Option<Bits>>) {
    let mut white = vec![None; 2561];
    for (run, bits) in fax34::maps::white::ENTRIES {
        if let Some(slot) = white.get_mut(run as usize) {
            *slot = Some(bits);
        }
    }
    let mut black = vec![None; 2561];
    for (run, bits) in fax34::maps::black::ENTRIES {
        if let Some(slot) = black.get_mut(run as usize) {
            *slot = Some(bits);
        }
    }
    (white, black)
}

/// Write one Modified Huffman run (a makeup-code sequence followed by a
/// terminating code) using `write` for each code word.
///
/// `table` is indexed by run length. Runs longer than 2560 are emitted as
/// a 2560 makeup code followed by the remainder (which may itself need
/// makeup codes), per T.4/T.6 modified-Huffman coding.
fn write_mh_run<F>(run: u32, table: &[Option<Bits>], write: &mut F) -> CoreResult<()>
where
    F: FnMut(Bits) -> CoreResult<()>,
{
    let mut remaining = run;
    loop {
        if remaining < 64 {
            let bits = table
                .get(remaining as usize)
                .copied()
                .flatten()
                .ok_or_else(|| {
                    TiffCoreError::Decode(format!(
                        "missing Modified Huffman terminating code for run {remaining}"
                    ))
                })?;
            write(bits)?;
            return Ok(());
        }
        let makeup = if remaining > 2560 {
            2560
        } else {
            (remaining / 64) * 64
        };
        let bits = table
            .get(makeup as usize)
            .copied()
            .flatten()
            .ok_or_else(|| {
                TiffCoreError::Decode(format!(
                    "missing Modified Huffman makeup code for run {makeup}"
                ))
            })?;
        write(bits)?;
        remaining -= makeup;
    }
}

/// Compute the alternating run lengths of one 1-bit scanline, starting
/// with a white run. Bit 0 is white and bit 1 is black. The packed row
/// is MSB-first (TIFF `FillOrder=1`), and padding bits past `width` in
/// the final byte are ignored. The returned runs always contain at
/// least the (possibly zero-length) leading white run, and they sum
/// to `width`.
fn scanline_runs(row: &[u8], width: u32) -> Vec<u32> {
    let mut runs = Vec::new();
    let mut current_white = true;
    let mut current: u32 = 0;
    for x in 0..width {
        let byte = row[(x / 8) as usize];
        let is_white = (byte >> (7 - (x % 8))) & 1 == 0;
        if is_white == current_white {
            current += 1;
        } else {
            runs.push(current);
            current_white = is_white;
            current = 1;
        }
    }
    runs.push(current);
    runs
}

/// Check `width * height * units` (with `u64` intermediates) and return
/// it as a `usize`, or a geometry error when it overflows.
fn checked_total(width: u32, height: u32, units: u64) -> CoreResult<usize> {
    let pixels = (width as u64)
        .checked_mul(height as u64)
        .ok_or_else(|| TiffCoreError::InvalidGeometry("image dimensions overflow".into()))?;
    let total = pixels
        .checked_mul(units)
        .ok_or_else(|| TiffCoreError::InvalidGeometry("image size overflow".into()))?;
    usize::try_from(total).map_err(|_| TiffCoreError::InvalidGeometry("image size overflow".into()))
}

/// Check `ceil(width / 8) * height` and return it as a `usize`.
fn checked_one_bit_total(width: u32, height: u32) -> CoreResult<usize> {
    let row_bytes = width.div_ceil(8) as u64;
    let total = row_bytes
        .checked_mul(height as u64)
        .ok_or_else(|| TiffCoreError::InvalidGeometry("image size overflow".into()))?;
    usize::try_from(total).map_err(|_| TiffCoreError::InvalidGeometry("image size overflow".into()))
}

// ---------------------------------------------------------------------------
// WebP (TIFF Compression=34787)
// ---------------------------------------------------------------------------

/// Encode raw 8-bit samples as a lossless WebP image suitable for a
/// TIFF WebP (Compression=34787) strip.
///
/// `spp` selects the colour type: 1 = `L8`, 2 = `La8`, 3 = `Rgb8`,
/// 4 = `Rgba8`. `bits_per_sample` must be 8 and `raw` must contain
/// exactly `width * height * spp` bytes.
pub fn encode_webp(raw: &[u8], width: u32, height: u32, spp: u16, bps: u16) -> CoreResult<Vec<u8>> {
    if bps != 8 {
        return Err(TiffCoreError::InvalidArgument(format!(
            "encode_webp: bits_per_sample must be 8, got {bps}"
        )));
    }
    let color = match spp {
        1 => image_webp::ColorType::L8,
        2 => image_webp::ColorType::La8,
        3 => image_webp::ColorType::Rgb8,
        4 => image_webp::ColorType::Rgba8,
        _ => {
            return Err(TiffCoreError::InvalidArgument(format!(
                "encode_webp: samples_per_pixel must be 1, 2, 3 or 4, got {spp}"
            )));
        }
    };
    if width == 0 || height == 0 {
        return Err(TiffCoreError::InvalidGeometry(
            "encode_webp: width and height must be non-zero".into(),
        ));
    }
    if width > 16384 || height > 16384 {
        return Err(TiffCoreError::InvalidGeometry(
            "encode_webp: width and height must not exceed 16384".into(),
        ));
    }
    let expected = checked_total(width, height, u64::from(spp))?;
    if raw.len() != expected {
        return Err(TiffCoreError::InvalidArgument(format!(
            "encode_webp: raw length {} does not match {width}x{height}x{spp} = {expected}",
            raw.len()
        )));
    }

    let mut out = Vec::new();
    let mut encoder = image_webp::WebPEncoder::new(&mut out);
    // The default `EncoderParams` select the lossless (VP8L) path.
    encoder.set_params(image_webp::EncoderParams::default());
    encoder
        .encode(raw, width, height, color)
        .map_err(|e| TiffCoreError::Decode(format!("WebP encode failed: {e}")))?;
    Ok(out)
}

// ---------------------------------------------------------------------------
// CCITT Modified Huffman RLE (TIFF Compression=2)
// ---------------------------------------------------------------------------

/// Minimal MSB-first bit writer that can be flushed to a byte boundary
/// after every scanline (as TIFF Compression=2 requires).
struct ByteAlignedWriter {
    out: Vec<u8>,
    current: u8,
    filled: u8,
}

impl ByteAlignedWriter {
    fn new() -> Self {
        Self {
            out: Vec::new(),
            current: 0,
            filled: 0,
        }
    }

    fn write_bits(&mut self, bits: Bits) {
        for shift in (0..bits.len).rev() {
            let bit = ((bits.data >> shift) & 1) as u8;
            self.current |= bit << (7 - self.filled);
            self.filled += 1;
            if self.filled == 8 {
                self.out.push(self.current);
                self.current = 0;
                self.filled = 0;
            }
        }
    }

    /// Pad with zero bits to the next byte boundary, if needed.
    fn pad_to_byte(&mut self) {
        if self.filled != 0 {
            self.out.push(self.current);
            self.current = 0;
            self.filled = 0;
        }
    }

    /// Pad with zero bits to the next 16-bit word boundary.
    fn pad_to_word(&mut self) {
        self.pad_to_byte();
        if self.out.len() % 2 != 0 {
            self.out.push(0);
        }
    }

    fn finish(mut self) -> Vec<u8> {
        self.pad_to_byte();
        self.out
    }
}

fn encode_ccitt_rle_inner(
    raw: &[u8],
    width: u32,
    height: u32,
    bps: u16,
    word_align: bool,
    fn_name: &str,
) -> CoreResult<Vec<u8>> {
    if bps != 1 {
        return Err(TiffCoreError::InvalidArgument(format!(
            "{fn_name}: bits_per_sample must be 1, got {bps}"
        )));
    }
    let row_bytes = width.div_ceil(8) as usize;
    let expected = checked_one_bit_total(width, height)?;
    if raw.len() != expected {
        return Err(TiffCoreError::InvalidArgument(format!(
            "{fn_name}: raw length {} does not match ceil({width}/8)*{height} = {expected}",
            raw.len()
        )));
    }

    let (white_table, black_table) = mh_tables();
    let mut writer = ByteAlignedWriter::new();
    for row_idx in 0..height {
        let row = &raw[row_idx as usize * row_bytes..(row_idx as usize + 1) * row_bytes];
        let mut is_white = true;
        for run in scanline_runs(row, width) {
            if is_white {
                write_mh_run(run, &white_table, &mut |bits| {
                    writer.write_bits(bits);
                    Ok(())
                })?;
            } else {
                write_mh_run(run, &black_table, &mut |bits| {
                    writer.write_bits(bits);
                    Ok(())
                })?;
            }
            is_white = !is_white;
        }
        if word_align {
            writer.pad_to_word();
        } else {
            writer.pad_to_byte();
        }
    }
    Ok(writer.finish())
}

/// Encode raw 1-bit samples as TIFF Compression=2 (CCITT Modified
/// Huffman RLE).
///
/// Each scanline is coded with 1-D Modified Huffman runs starting with
/// a white run (0 = white, 1 = black), with no EOL markers, and is
/// padded with zero bits to a byte boundary. `raw` rows are packed
/// MSB-first with `ceil(width / 8)` bytes per row.
pub fn encode_ccitt_rle(raw: &[u8], width: u32, height: u32, bps: u16) -> CoreResult<Vec<u8>> {
    encode_ccitt_rle_inner(raw, width, height, bps, false, "encode_ccitt_rle")
}

/// Encode raw 1-bit samples as TIFF Compression=32771 (CCITT RLE/W),
/// padding every scanline to a 16-bit word boundary.
pub fn encode_ccitt_rlew(raw: &[u8], width: u32, height: u32, bps: u16) -> CoreResult<Vec<u8>> {
    encode_ccitt_rle_inner(raw, width, height, bps, true, "encode_ccitt_rlew")
}

// ---------------------------------------------------------------------------
// CCITT Group 3 1-D (TIFF Compression=3, GROUP3OPTIONS=0)
// ---------------------------------------------------------------------------

/// Encode raw 1-bit samples as TIFF Compression=3 (CCITT Group 3, 1-D
/// Modified Huffman) with EOL markers before each scanline and optional
/// pre-EOL byte fill bits (`T4Options & 4`). `raw` rows are packed MSB-first
/// with `ceil(width / 8)` bytes per row.
pub fn encode_fax3_with_options(
    raw: &[u8],
    width: u32,
    height: u32,
    bps: u16,
    fill_bits: bool,
) -> CoreResult<Vec<u8>> {
    if bps != 1 {
        return Err(TiffCoreError::InvalidArgument(format!(
            "encode_fax3: bits_per_sample must be 1, got {bps}"
        )));
    }
    let row_bytes = width.div_ceil(8) as usize;
    let expected = checked_one_bit_total(width, height)?;
    if raw.len() != expected {
        return Err(TiffCoreError::InvalidArgument(format!(
            "encode_fax3: raw length {} does not match ceil({width}/8)*{height} = {expected}",
            raw.len()
        )));
    }

    let (white_table, black_table) = mh_tables();
    let mut writer = ByteAlignedWriter::new();
    for row_idx in 0..height {
        write_fax3_eol_bits(&mut writer, fill_bits, None);
        let row = &raw[row_idx as usize * row_bytes..(row_idx as usize + 1) * row_bytes];
        let mut is_white = true;
        for run in scanline_runs(row, width) {
            let tbl = if is_white { &white_table } else { &black_table };
            write_mh_run(run, tbl, &mut |bits| {
                writer.write_bits(bits);
                Ok(())
            })?;
            is_white = !is_white;
        }
    }
    // One terminating EOL after the final scanline, so that a decoder
    // knows where the last line ends (each preceding EOL ends the
    // previous line). libtiff's Group-3 strip decoder stops after the
    // expected number of rows, so this marker is inert there.
    write_fax3_eol_bits(&mut writer, fill_bits, None);
    Ok(writer.finish())
}

/// Encode a CCITT Group 3 1-D (Modified Huffman, Compression=3) strip/tile
/// continuous across scanlines with no fill bits. `raw` rows are
/// packed MSB-first with `ceil(width / 8)` bytes per row.
pub fn encode_fax3(raw: &[u8], width: u32, height: u32, bps: u16) -> CoreResult<Vec<u8>> {
    encode_fax3_with_options(raw, width, height, bps, false)
}

fn row_transitions(row: &[u8], width: u32) -> Vec<u16> {
    let mut tr = Vec::new();
    let mut cur_black = false;
    for col in 0..width {
        let bit = (row[(col / 8) as usize] >> (7 - (col % 8))) & 1 != 0;
        if bit != cur_black {
            tr.push(col as u16);
            cur_black = bit;
        }
    }
    tr
}

fn mr_find_b1_b2(ref_tr: &[u16], w16: u16, a0: u16, a0_black: bool, sor: bool) -> (u16, u16) {
    if sor && !a0_black {
        let b1 = ref_tr.first().copied().unwrap_or(w16);
        let b2 = ref_tr.get(1).copied().unwrap_or(w16);
        return (b1, b2);
    }
    for (idx, &pos) in ref_tr.iter().enumerate() {
        let tr_to_black = idx % 2 == 0;
        if pos > a0 && tr_to_black == !a0_black {
            let b2 = ref_tr.get(idx + 1).copied().unwrap_or(w16);
            return (pos, b2);
        }
    }
    (w16, w16)
}

fn write_fax3_eol_bits(writer: &mut ByteAlignedWriter, fill_bits: bool, tag_bit: Option<u16>) {
    if fill_bits {
        let need = (8 - ((usize::from(writer.filled) + 12) % 8)) % 8;
        if need > 0 {
            writer.write_bits(Bits { data: 0, len: need as u8 });
        }
    }
    writer.write_bits(fax34::maps::EOL);
    if let Some(bit) = tag_bit {
        writer.write_bits(Bits { data: bit, len: 1 });
    }
}

fn write_fax3_eol(writer: &mut ByteAlignedWriter, fill_bits: bool, tag_bit: u16) {
    write_fax3_eol_bits(writer, fill_bits, Some(tag_bit));
}

fn encode_2d_mr_line(
    cur_tr: &[u16],
    ref_tr: &[u16],
    w16: u16,
    white_table: &[Option<Bits>],
    black_table: &[Option<Bits>],
    writer: &mut ByteAlignedWriter,
) -> CoreResult<()> {
    use fax34::maps::mode;
    let mut a0 = 0u16;
    let mut black = false;
    let mut start_of_row = true;
    let mut idx = 0usize;

    let mut next_tr = |pos: u16, is_start: bool| -> (u16, u16) {
        if is_start && cur_tr.first() == Some(&0) {
            return (0, cur_tr.get(1).copied().unwrap_or(w16));
        }
        while idx < cur_tr.len() && cur_tr[idx] <= pos {
            idx += 1;
        }
        let a1 = cur_tr.get(idx).copied().unwrap_or(w16);
        let a2 = cur_tr.get(idx + 1).copied().unwrap_or(w16);
        (a1, a2)
    };

    while a0 < w16 {
        let (a1, a2) = next_tr(a0, start_of_row);
        let (b1, b2) = mr_find_b1_b2(ref_tr, w16, a0, black, start_of_row);
        if b2 < a1 {
            if let Some(bits) = mode::encode(mode::Mode::Pass) {
                writer.write_bits(bits);
            }
            a0 = b2;
            start_of_row = false;
        } else if a1.abs_diff(b1) <= 3 {
            let delta = (i32::from(a1) - i32::from(b1)) as i8;
            if let Some(bits) = mode::encode(mode::Mode::Vertical(delta)) {
                writer.write_bits(bits);
            }
            a0 = a1;
            black = !black;
            start_of_row = false;
        } else {
            if let Some(bits) = mode::encode(mode::Mode::Horizontal) {
                writer.write_bits(bits);
            }
            let r1 = a1 - a0;
            let r2 = a2 - a1;
            let (t1, t2) = if black {
                (black_table, white_table)
            } else {
                (white_table, black_table)
            };
            write_mh_run(u32::from(r1), t1, &mut |bits| {
                writer.write_bits(bits);
                Ok(())
            })?;
            write_mh_run(u32::from(r2), t2, &mut |bits| {
                writer.write_bits(bits);
                Ok(())
            })?;
            a0 = a2;
            start_of_row = false;
        }
    }
    Ok(())
}

/// Encode raw 1-bit samples as TIFF Compression=3 with 2-D Modified READ
/// (`GROUP3OPT_2DENCODING`), using parameter `K = 4` (every 4th row 1-D).
pub fn encode_fax3_2d(
    raw: &[u8],
    width: u32,
    height: u32,
    bps: u16,
    fill_bits: bool,
) -> CoreResult<Vec<u8>> {
    if bps != 1 {
        return Err(TiffCoreError::InvalidArgument(format!(
            "encode_fax3_2d: bits_per_sample must be 1, got {bps}"
        )));
    }
    let w16 = u16::try_from(width)
        .map_err(|_| TiffCoreError::InvalidGeometry("encode_fax3_2d: width exceeds u16"))?;
    let row_bytes = width.div_ceil(8) as usize;
    let expected = checked_one_bit_total(width, height)?;
    if raw.len() != expected {
        return Err(TiffCoreError::InvalidArgument(format!(
            "encode_fax3_2d: raw length {} does not match ceil({width}/8)*{height} = {expected}",
            raw.len()
        )));
    }

    let (white_table, black_table) = mh_tables();
    let mut writer = ByteAlignedWriter::new();
    let mut ref_line = Vec::<u16>::new();

    for row_idx in 0..height {
        let row = &raw[row_idx as usize * row_bytes..(row_idx as usize + 1) * row_bytes];
        let cur_line = row_transitions(row, width);
        if row_idx % 4 == 0 {
            write_fax3_eol(&mut writer, fill_bits, 1);
            let mut is_white = true;
            for run in scanline_runs(row, width) {
                let tbl = if is_white { &white_table } else { &black_table };
                write_mh_run(run, tbl, &mut |bits| {
                    writer.write_bits(bits);
                    Ok(())
                })?;
                is_white = !is_white;
            }
        } else {
            write_fax3_eol(&mut writer, fill_bits, 0);
            encode_2d_mr_line(&cur_line, &ref_line, w16, &white_table, &black_table, &mut writer)?;
        }
        ref_line = cur_line;
    }
    for _ in 0..6 {
        write_fax3_eol(&mut writer, fill_bits, 1);
    }
    Ok(writer.finish())
}

// ---------------------------------------------------------------------------
// Thunderscan (TIFF Compression=32809)
// ---------------------------------------------------------------------------

/// Emit one Thunderscan pixel into `out`, mirroring `SETPIXEL` in
/// `tif_thunder.c`: `last_pixel` always takes the new value (masked
/// to 4 bits), but a pixel is only stored (and counted) while the
/// scanline still has room. Pixels are packed MSB-first, two per byte.
fn thunder_set_pixel(
    out: &mut [u8],
    row_start: usize,
    width: usize,
    npixels: &mut usize,
    last_pixel: &mut i32,
    value: i32,
) {
    *last_pixel = value & 0xf;
    if *npixels < width {
        let idx = row_start + *npixels / 2;
        let pixel = *last_pixel as u8;
        if *npixels & 1 == 0 {
            out[idx] = pixel << 4;
        } else {
            out[idx] |= pixel;
        }
        *npixels += 1;
    }
}

/// Decode a Thunderscan (TIFF Compression=32809) strip.
///
/// Thunderscan encodes 4-bit pixels (two per byte, MSB-first). Each
/// input byte holds a 2-bit opcode in its top bits and a 6-bit data
/// value, exactly as in `ThunderDecode` (`tif_thunder.c`):
///
/// * `00` — run: replicate the last pixel `(byte & 0x3f)` times
///   (a count of 0 is a no-op filler).
/// * `01` — three 2-bit deltas in bits 5..0; code 2 is a skip,
///   deltas are `{0, +1, _, -1}`.
/// * `10` — two 3-bit deltas in bits 5..0; code 4 is a skip,
///   deltas are `{0, +1, +2, +3, _, -3, -2, -1}`.
/// * `11` — raw pixel: the low nibble of the byte.
///
/// Decoding restarts at every scanline (`last_pixel = 0`,
/// `npixels = 0`), and the output has `ceil(width / 2)` bytes per
/// row with a zero padding nibble for odd widths. Truncated input
/// and runs that would overrun the scanline width are errors (the C
/// decoder likewise fails for those rows). Bytes left over after the
/// final scanline is complete are ignored, as in libtiff.
pub fn decode_thunderscan(compressed: &[u8], width: u32, height: u32) -> CoreResult<Vec<u8>> {
    let width_usize = width as usize;
    let row_bytes = width.div_ceil(2) as usize;
    let total = row_bytes
        .checked_mul(height as usize)
        .ok_or_else(|| TiffCoreError::InvalidGeometry("image size overflow".into()))?;
    let mut out = vec![0u8; total];
    if width_usize == 0 || height == 0 {
        return Ok(out);
    }

    const TWO_BIT_DELTAS: [i32; 4] = [0, 1, 0, -1];
    const THREE_BIT_DELTAS: [i32; 8] = [0, 1, 2, 3, 0, -3, -2, -1];
    const DELTA2_SKIP: usize = 2;
    const DELTA3_SKIP: usize = 4;

    let mut input_idx = 0usize;
    for row in 0..height as usize {
        let row_start = row * row_bytes;
        let mut last_pixel: i32 = 0;
        let mut npixels: usize = 0;
        while npixels < width_usize {
            let byte = *compressed.get(input_idx).ok_or_else(|| {
                TiffCoreError::Decode(format!(
                    "truncated Thunderscan data at row {row}, pixel {npixels}"
                ))
            })?;
            input_idx += 1;
            match byte & 0xc0 {
                0x00 => {
                    // THUNDER_RUN: replicate the last pixel.
                    let count = (byte & 0x3f) as usize;
                    if count == 0 {
                        continue;
                    }
                    if count > width_usize - npixels {
                        return Err(TiffCoreError::Decode(format!(
                            "Thunderscan run of {count} overruns scanline width {width} at row {row}"
                        )));
                    }
                    for _ in 0..count {
                        let value = last_pixel;
                        thunder_set_pixel(
                            &mut out,
                            row_start,
                            width_usize,
                            &mut npixels,
                            &mut last_pixel,
                            value,
                        );
                    }
                }
                0x40 => {
                    // THUNDER_2BITDELTAS: three pixels.
                    for shift in [4, 2, 0] {
                        let delta = ((byte >> shift) & 3) as usize;
                        if delta != DELTA2_SKIP {
                            let value = last_pixel + TWO_BIT_DELTAS[delta];
                            thunder_set_pixel(
                                &mut out,
                                row_start,
                                width_usize,
                                &mut npixels,
                                &mut last_pixel,
                                value,
                            );
                        }
                    }
                }
                0x80 => {
                    // THUNDER_3BITDELTAS: two pixels.
                    for shift in [3, 0] {
                        let delta = ((byte >> shift) & 7) as usize;
                        if delta != DELTA3_SKIP {
                            let value = last_pixel + THREE_BIT_DELTAS[delta];
                            thunder_set_pixel(
                                &mut out,
                                row_start,
                                width_usize,
                                &mut npixels,
                                &mut last_pixel,
                                value,
                            );
                        }
                    }
                }
                _ => {
                    // THUNDER_RAW: one literal pixel in the low nibble.
                    thunder_set_pixel(
                        &mut out,
                        row_start,
                        width_usize,
                        &mut npixels,
                        &mut last_pixel,
                        i32::from(byte),
                    );
                }
            }
        }
    }
    Ok(out)
}

/// Decode a CCITT Group 3 2-D (`T4Options & 1 != 0`) scanline block.
/// Each scanline starts with EOL + 1-bit coding tag (`1` = 1-D MH, `0` = 2-D MR).
pub fn decode_fax3_2d(
    data: &[u8],
    width: u32,
    height: u32,
    byte_align: bool,
) -> CoreResult<Vec<u8>> {
    if width == 0 || height == 0 {
        return Err(TiffCoreError::InvalidArgument(
            "fax3 2d dimensions must be non-zero".to_string(),
        ));
    }
    let w16 = u16::try_from(width)
        .map_err(|_| TiffCoreError::InvalidGeometry("fax3 2d width exceeds u16"))?;
    let row_bytes = width.div_ceil(8) as usize;
    let mut out = vec![0u8; row_bytes * (height as usize)];

    let mut padded = Vec::with_capacity(data.len() + 8);
    padded.extend_from_slice(data);
    padded.extend_from_slice(&[0u8; 8]);
    let iter = padded.iter().copied().map(Ok::<u8, std::convert::Infallible>);
    let mut reader = fax34::ByteReader::new(iter)
        .map_err(|_| TiffCoreError::Decode("fax3 2d reader init".to_string()))?;

    let eol_ahead = |r: &fax34::ByteReader<_>| r.peek(9) == Some(0);
    let skip_eol = |r: &mut fax34::ByteReader<_>| -> bool {
        let mut zeros = 0u32;
        while r.peek(1) == Some(0) {
            if r.consume(1).is_err() {
                return false;
            }
            zeros += 1;
        }
        if zeros >= 11 && r.peek(1) == Some(1) {
            let _ = r.consume(1);
            true
        } else {
            false
        }
    };
    let read_run = |r: &mut fax34::ByteReader<_>, black: bool| -> Option<u16> {
        let mut total: u32 = 0;
        loop {
            let code = if black {
                fax34::maps::black::decode(r)?
            } else {
                fax34::maps::white::decode(r)?
            };
            total = total.saturating_add(u32::from(code));
            if code < 64 {
                return u16::try_from(total).ok();
            }
        }
    };

    let mut ref_line: Vec<u16> = Vec::new();
    for y in 0..height {
        if !skip_eol(&mut reader) {
            break;
        }
        let is_1d = match reader.peek(1) {
            Some(b) => {
                let _ = reader.consume(1);
                b != 0
            }
            None => break,
        };
        let mut cur_line: Vec<u16> = Vec::new();
        if is_1d {
            let mut x: u16 = 0;
            let mut black = false;
            while x < w16 && !eol_ahead(&reader) {
                let Some(run) = read_run(&mut reader, black) else {
                    break;
                };
                x = x.saturating_add(run).min(w16);
                if x < w16 {
                    cur_line.push(x);
                }
                black = !black;
            }
        } else {
            // 2-D Modified READ using reference scanline transitions.
            let mut a0: u16 = 0;
            let mut black = false;
            let mut start_of_row = true;
            while !eol_ahead(&reader) {
                let Some(mode) = fax34::maps::mode::decode(&mut reader) else {
                    break;
                };
                let find_b1_b2 = |ref_tr: &[u16], a0_pos: u16, is_a0_black: bool, sor: bool| -> (u16, u16) {
                    if sor && !is_a0_black {
                        let b1 = ref_tr.first().copied().unwrap_or(w16);
                        let b2 = ref_tr.get(1).copied().unwrap_or(w16);
                        return (b1, b2);
                    }
                    // Transitions start with white->black at even indices (`0, 2, 4, ...`).
                    for (idx, &pos) in ref_tr.iter().enumerate() {
                        let tr_to_black = idx % 2 == 0;
                        if pos > a0_pos && tr_to_black == !is_a0_black {
                            let b2 = ref_tr.get(idx + 1).copied().unwrap_or(w16);
                            return (pos, b2);
                        }
                    }
                    (w16, w16)
                };
                match mode {
                    fax34::maps::mode::Mode::Pass => {
                        let (_b1, b2) = find_b1_b2(&ref_line, a0, black, start_of_row);
                        a0 = b2;
                        start_of_row = false;
                        if a0 >= w16 {
                            break;
                        }
                    }
                    fax34::maps::mode::Mode::Vertical(delta) => {
                        let (b1, _) = find_b1_b2(&ref_line, a0, black, start_of_row);
                        let a1_i = i32::from(b1) + i32::from(delta);
                        if a1_i < 0 || a1_i > i32::from(w16) {
                            break;
                        }
                        let a1 = a1_i as u16;
                        if a1 < w16 {
                            cur_line.push(a1);
                        }
                        black = !black;
                        a0 = a1;
                        start_of_row = false;
                        if a0 >= w16 {
                            break;
                        }
                    }
                    fax34::maps::mode::Mode::Horizontal => {
                        let Some(r1) = read_run(&mut reader, black) else {
                            break;
                        };
                        let Some(r2) = read_run(&mut reader, !black) else {
                            break;
                        };
                        let a1 = a0.saturating_add(r1).min(w16);
                        if a1 < w16 {
                            cur_line.push(a1);
                        }
                        let a2 = a1.saturating_add(r2).min(w16);
                        if a2 < w16 {
                            cur_line.push(a2);
                        }
                        a0 = a2;
                        start_of_row = false;
                        if a0 >= w16 {
                            break;
                        }
                    }
                    fax34::maps::mode::Mode::Extension => {
                        let _ = reader.consume(3);
                        break;
                    }
                    fax34::maps::mode::Mode::EOF => break,
                }
            }
        }
        // Paint transitions onto MSB-first row (`0 = white, 1 = black`).
        let row_start = y as usize * row_bytes;
        let mut x: u16 = 0;
        let mut paint_black = false;
        for &tr in &cur_line {
            if paint_black {
                for px in x..tr.min(w16) {
                    out[row_start + (px / 8) as usize] |= 1u8 << (7 - (px % 8));
                }
            }
            x = tr;
            paint_black = !paint_black;
        }
        if paint_black {
            for px in x..w16 {
                out[row_start + (px / 8) as usize] |= 1u8 << (7 - (px % 8));
            }
        }
        ref_line = cur_line;
    }
    let _ = byte_align;
    Ok(out)
}

// ----- SGI LogLuv (Compression = 34676 / 34677) -------------------------

const UV_SQSIZ: f64 = 0.003500;
const UV_VSTART: f64 = 0.016940;
const UV_U_NEU: f64 = 0.210526316;
const UV_V_NEU: f64 = 0.473684211;
const UV_SCALE: f64 = 410.0;

#[rustfmt::skip]
const UV_ROW: [(f32, i16, i16); 163] = [
    (0.247663, 4, 0), (0.243779, 6, 4), (0.241684, 7, 10), (0.237874, 9, 17),
    (0.235906, 10, 26), (0.232153, 12, 36), (0.228352, 14, 48), (0.226259, 15, 62),
    (0.222371, 17, 77), (0.220410, 18, 94), (0.214710, 21, 112), (0.212714, 22, 133),
    (0.210721, 23, 155), (0.204976, 26, 178), (0.202986, 27, 204), (0.199245, 29, 231),
    (0.195525, 31, 260), (0.193560, 32, 291), (0.189878, 34, 323), (0.186216, 36, 357),
    (0.186216, 36, 393), (0.182592, 38, 429), (0.179003, 40, 467), (0.175466, 42, 507),
    (0.172001, 44, 549), (0.172001, 44, 593), (0.168612, 46, 637), (0.168612, 46, 683),
    (0.163575, 49, 729), (0.158642, 52, 778), (0.158642, 52, 830), (0.158642, 52, 882),
    (0.153815, 55, 934), (0.153815, 55, 989), (0.149097, 58, 1044), (0.149097, 58, 1102),
    (0.142746, 62, 1160), (0.142746, 62, 1222), (0.142746, 62, 1284), (0.138270, 65, 1346),
    (0.138270, 65, 1411), (0.138270, 65, 1476), (0.132166, 69, 1541), (0.132166, 69, 1610),
    (0.126204, 73, 1679), (0.126204, 73, 1752), (0.126204, 73, 1825), (0.120381, 77, 1898),
    (0.120381, 77, 1975), (0.120381, 77, 2052), (0.120381, 77, 2129), (0.112962, 82, 2206),
    (0.112962, 82, 2288), (0.112962, 82, 2370), (0.107450, 86, 2452), (0.107450, 86, 2538),
    (0.107450, 86, 2624), (0.107450, 86, 2710), (0.100343, 91, 2796), (0.100343, 91, 2887),
    (0.100343, 91, 2978), (0.095126, 95, 3069), (0.095126, 95, 3164), (0.095126, 95, 3259),
    (0.095126, 95, 3354), (0.088276, 100, 3449), (0.088276, 100, 3549), (0.088276, 100, 3649),
    (0.088276, 100, 3749), (0.081523, 105, 3849), (0.081523, 105, 3954), (0.081523, 105, 4059),
    (0.081523, 105, 4164), (0.074861, 110, 4269), (0.074861, 110, 4379), (0.074861, 110, 4489),
    (0.074861, 110, 4599), (0.068290, 115, 4709), (0.068290, 115, 4824), (0.068290, 115, 4939),
    (0.068290, 115, 5054), (0.063573, 119, 5169), (0.063573, 119, 5288), (0.063573, 119, 5407),
    (0.063573, 119, 5526), (0.057219, 124, 5645), (0.057219, 124, 5769), (0.057219, 124, 5893),
    (0.057219, 124, 6017), (0.050985, 129, 6141), (0.050985, 129, 6270), (0.050985, 129, 6399),
    (0.050985, 129, 6528), (0.050985, 129, 6657), (0.044859, 134, 6786), (0.044859, 134, 6920),
    (0.044859, 134, 7054), (0.044859, 134, 7188), (0.040571, 138, 7322), (0.040571, 138, 7460),
    (0.040571, 138, 7598), (0.040571, 138, 7736), (0.036339, 142, 7874), (0.036339, 142, 8016),
    (0.036339, 142, 8158), (0.036339, 142, 8300), (0.032139, 146, 8442), (0.032139, 146, 8588),
    (0.032139, 146, 8734), (0.032139, 146, 8880), (0.027947, 150, 9026), (0.027947, 150, 9176),
    (0.027947, 150, 9326), (0.023739, 154, 9476), (0.023739, 154, 9630), (0.023739, 154, 9784),
    (0.023739, 154, 9938), (0.019504, 158, 10092), (0.019504, 158, 10250), (0.019504, 158, 10408),
    (0.016976, 161, 10566), (0.016976, 161, 10727), (0.016976, 161, 10888), (0.016976, 161, 11049),
    (0.012639, 165, 11210), (0.012639, 165, 11375), (0.012639, 165, 11540), (0.009991, 168, 11705),
    (0.009991, 168, 11873), (0.009991, 168, 12041), (0.009016, 170, 12209), (0.009016, 170, 12379),
    (0.009016, 170, 12549), (0.006217, 173, 12719), (0.006217, 173, 12892), (0.005097, 175, 13065),
    (0.005097, 175, 13240), (0.005097, 175, 13415), (0.003909, 177, 13590), (0.003909, 177, 13767),
    (0.002340, 177, 13944), (0.002389, 170, 14121), (0.001068, 164, 14291), (0.001653, 157, 14455),
    (0.000717, 150, 14612), (0.001614, 143, 14762), (0.000270, 136, 14905), (0.000484, 129, 15041),
    (0.001103, 123, 15170), (0.001242, 115, 15293), (0.001188, 109, 15408), (0.001011, 103, 15517),
    (0.000709, 97, 15620), (0.000301, 89, 15717), (0.002416, 82, 15806), (0.003251, 76, 15888),
    (0.003246, 69, 15964), (0.004141, 62, 16033), (0.005963, 55, 16095), (0.008839, 47, 16150),
    (0.010490, 40, 16197), (0.016994, 31, 16237), (0.023659, 21, 16268),
];

fn uv_decode(c: i32) -> Option<(f64, f64)> {
    if !(0..16289).contains(&c) {
        return None;
    }
    let mut lower = 0usize;
    let mut upper = UV_ROW.len();
    while upper - lower > 1 {
        let vi = (lower + upper) >> 1;
        let ui = c - i32::from(UV_ROW[vi].2);
        if ui > 0 {
            lower = vi;
        } else if ui < 0 {
            upper = vi;
        } else {
            lower = vi;
            break;
        }
    }
    let vi = lower;
    let ui = c - i32::from(UV_ROW[vi].2);
    let u = f64::from(UV_ROW[vi].0) + (ui as f64 + 0.5) * UV_SQSIZ;
    let v = UV_VSTART + (vi as f64 + 0.5) * UV_SQSIZ;
    Some((u, v))
}

#[inline]
pub fn logl16_to_y(p16: i32) -> f64 {
    let le = p16 & 0x7fff;
    if le == 0 {
        return 0.0;
    }
    let y = (std::f64::consts::LN_2 / 256.0 * (le as f64 + 0.5) - std::f64::consts::LN_2 * 64.0).exp();
    if p16 & 0x8000 == 0 { y } else { -y }
}

#[inline]
fn quant_gamma2(c: f64) -> u8 {
    if c <= 0.0 {
        0
    } else if c >= 1.0 {
        255
    } else {
        (256.0 * c.sqrt()) as u8
    }
}

#[inline]
pub fn xyz_to_rgb24(x: f64, y: f64, z: f64) -> [u8; 3] {
    let r = 2.690 * x - 1.276 * y - 0.414 * z;
    let g = -1.022 * x + 1.978 * y + 0.044 * z;
    let b = 0.061 * x - 0.224 * y + 1.163 * z;
    [quant_gamma2(r), quant_gamma2(g), quant_gamma2(b)]
}

/// Convert a host-endian Luv48 pixel `(L16, u15, v15)` to linear CIE `[X, Y, Z]`.
#[inline]
pub fn luv48_to_xyz(l16: i16, u15: i16, v15: i16) -> [f64; 3] {
    let lum = logl16_to_y(i32::from(l16));
    if lum <= 0.0 {
        return [0.0, 0.0, 0.0];
    }
    let u = f64::from(u15) / 32768.0;
    let v = f64::from(v15) / 32768.0;
    let denom = 6.0 * u - 16.0 * v + 12.0;
    if denom.abs() < 1e-12 || v.abs() < 1e-12 {
        return [0.0, 0.0, 0.0];
    }
    let s = 1.0 / denom;
    let x = 9.0 * u * s;
    let y = 4.0 * v * s;
    [x / y * lum, lum, (1.0 - x - y) / y * lum]
}

/// Convert a host-endian Luv48 pixel `(L16, u15, v15)` to XYZ -> 8-bit sRGB (gamma 2.0).
#[inline]
pub fn luv48_to_rgb24(l16: i16, u15: i16, v15: i16) -> [u8; 3] {
    let [x, y, z] = luv48_to_xyz(l16, u15, v15);
    if y <= 0.0 {
        [0, 0, 0]
    } else {
        xyz_to_rgb24(x, y, z)
    }
}

/// Convert decoded native 16-bit `SGILOG` / `SGILOG24` samples (`L16` or `Luv48`)
/// according to `SGILOGDATAFMT` (`0 = FLOAT`, `1 = 16BIT`, `3 = 8BIT`).
pub fn convert_logluv_decoded(luv16: Vec<u8>, spp: u16, datafmt: i32) -> CoreResult<Vec<u8>> {
    match (spp, datafmt) {
        (_, 1) => Ok(luv16),
        (1, 0) => {
            let mut out = Vec::with_capacity(luv16.len() * 2);
            for c in luv16.chunks_exact(2) {
                let y = logl16_to_y(i32::from(read_ne_i16(c))) as f32;
                out.extend_from_slice(&y.to_ne_bytes());
            }
            Ok(out)
        }
        (1, 3) => {
            let mut out = Vec::with_capacity(luv16.len() / 2);
            for c in luv16.chunks_exact(2) {
                let y = logl16_to_y(i32::from(read_ne_i16(c)));
                out.push(quant_gamma2(y));
            }
            Ok(out)
        }
        (_, 0) => {
            let mut out = Vec::with_capacity(luv16.len() * 2);
            for px in luv16.chunks_exact(6) {
                let [x, y, z] = luv48_to_xyz(
                    read_ne_i16(&px[0..2]),
                    read_ne_i16(&px[2..4]),
                    read_ne_i16(&px[4..6]),
                );
                out.extend_from_slice(&(x as f32).to_ne_bytes());
                out.extend_from_slice(&(y as f32).to_ne_bytes());
                out.extend_from_slice(&(z as f32).to_ne_bytes());
            }
            Ok(out)
        }
        (_, 3) => {
            let mut out = Vec::with_capacity(luv16.len() / 2);
            for px in luv16.chunks_exact(6) {
                out.extend_from_slice(&luv48_to_rgb24(
                    read_ne_i16(&px[0..2]),
                    read_ne_i16(&px[2..4]),
                    read_ne_i16(&px[4..6]),
                ));
            }
            Ok(out)
        }
        _ => Err(TiffCoreError::InvalidArgument(format!(
            "convert_logluv_decoded: unsupported spp={spp} datafmt={datafmt}"
        ))),
    }
}

fn emit_luv48(out: &mut Vec<u8>, l16: i16, u15: i16, v15: i16) {
    out.extend_from_slice(&l16.to_ne_bytes());
    out.extend_from_slice(&u15.to_ne_bytes());
    out.extend_from_slice(&v15.to_ne_bytes());
}

/// Decode a `Compression = 34677` (`SGILOG24`) chunk into host-endian Luv48 (`6` bytes/pixel).
pub fn decode_logluv24(data: &[u8], width: u32, height: u32) -> CoreResult<Vec<u8>> {
    let npixels = (width as usize)
        .checked_mul(height as usize)
        .ok_or(TiffCoreError::InvalidGeometry("logluv24 pixel count overflow"))?;
    let need = npixels
        .checked_mul(3)
        .ok_or(TiffCoreError::InvalidGeometry("logluv24 byte count overflow"))?;
    if data.len() < need {
        return Err(TiffCoreError::Decode(format!(
            "logluv24: truncated chunk (got {}, need {need})",
            data.len()
        )));
    }
    let mut out = Vec::with_capacity(npixels * 6);
    for px in data[..need].chunks_exact(3) {
        let p = (u32::from(px[0]) << 16) | (u32::from(px[1]) << 8) | u32::from(px[2]);
        let l16 = (((p >> 12) & 0xffd) + 13314) as i16;
        let (u, v) = uv_decode((p & 0x3fff) as i32).unwrap_or((UV_U_NEU, UV_V_NEU));
        let u15 = (u * 32768.0) as i16;
        let v15 = (v * 32768.0) as i16;
        emit_luv48(&mut out, l16, u15, v15);
    }
    Ok(out)
}

/// Decode a `Compression = 34676` (`SGILOG`) chunk row-by-row into host-endian Luv48
/// (`spp = 3`, `6` bytes/pixel) or 16-bit LogL (`spp = 1`, `2` bytes/pixel).
pub fn decode_logluv32(
    data: &[u8],
    width: u32,
    height: u32,
    samples_per_pixel: u16,
) -> CoreResult<Vec<u8>> {
    let w = width as usize;
    let h = height as usize;
    let planes = if samples_per_pixel == 1 { 2usize } else { 4usize };
    let mut pos = 0usize;
    let mut out = Vec::with_capacity(w * h * if planes == 2 { 2 } else { 6 });
    let mut row_tp = vec![0u32; w];

    for _y in 0..h {
        row_tp.fill(0);
        for p in 0..planes {
            let shft = ((planes - 1 - p) * 8) as u32;
            let mut i = 0usize;
            while i < w {
                if pos >= data.len() {
                    return Err(TiffCoreError::Decode(
                        "logluv32: truncated RLE scanline".to_string(),
                    ));
                }
                let code = data[pos];
                pos += 1;
                if code >= 128 {
                    if pos >= data.len() {
                        return Err(TiffCoreError::Decode(
                            "logluv32: truncated run value".to_string(),
                        ));
                    }
                    let val = u32::from(data[pos]) << shft;
                    pos += 1;
                    let run = usize::from(code) + 2 - 128;
                    for _ in 0..run {
                        if i >= w {
                            break;
                        }
                        row_tp[i] |= val;
                        i += 1;
                    }
                } else {
                    let raw_len = usize::from(code);
                    if pos + raw_len > data.len() {
                        return Err(TiffCoreError::Decode(
                            "logluv32: truncated literal run".to_string(),
                        ));
                    }
                    for &b in &data[pos..pos + raw_len] {
                        if i < w {
                            row_tp[i] |= u32::from(b) << shft;
                            i += 1;
                        }
                    }
                    pos += raw_len;
                }
            }
        }
        if planes == 2 {
            for &word in &row_tp {
                out.extend_from_slice(&(word as i16).to_ne_bytes());
            }
        } else {
            for &word in &row_tp {
                let l16 = ((word >> 16) as u16) as i16;
                let u = (f64::from((word >> 8) & 0xff) + 0.5) / UV_SCALE;
                let v = (f64::from(word & 0xff) + 0.5) / UV_SCALE;
                let u15 = (u * 32768.0) as i16;
                let v15 = (v * 32768.0) as i16;
                emit_luv48(&mut out, l16, u15, v15);
            }
        }
    }
    Ok(out)
}

#[inline]
pub fn logl16_from_y(y: f64) -> i32 {
    if y >= 1.8371976e19 {
        return 0x7fff;
    }
    if y <= -1.8371976e19 {
        return 0xffff;
    }
    if y > 5.4136769e-20 {
        return (256.0 * (y.log2() + 64.0)) as i32;
    }
    if y < -5.4136769e-20 {
        return (!0x7fff) | ((256.0 * ((-y).log2() + 64.0)) as i32);
    }
    0
}

#[inline]
fn logl10_from_y(y: f64) -> i32 {
    if y >= 15.742 {
        0x3ff
    } else if y <= 0.00024283 {
        0
    } else {
        (64.0 * (y.log2() + 12.0)) as i32
    }
}

fn oog_encode(u: f64, v: f64) -> i32 {
    let mut best_c = UV_ROW[0].2 as i32;
    let mut best_d2 = f64::INFINITY;
    for (vi, &(ustart, nus, ncum)) in UV_ROW.iter().enumerate() {
        let va = UV_VSTART + (vi as f64 + 0.5) * UV_SQSIZ;
        for ui in 0..nus {
            let ua = f64::from(ustart) + (f64::from(ui) + 0.5) * UV_SQSIZ;
            let d2 = (ua - u) * (ua - u) + (va - v) * (va - v);
            if d2 < best_d2 {
                best_d2 = d2;
                best_c = i32::from(ncum) + i32::from(ui);
            }
        }
    }
    best_c
}

fn uv_encode(mut u: f64, mut v: f64) -> i32 {
    if u.is_nan() || v.is_nan() {
        u = UV_U_NEU;
        v = UV_V_NEU;
    }
    if v < UV_VSTART {
        return oog_encode(u, v);
    }
    let vi_i = ((v - UV_VSTART) / UV_SQSIZ) as isize;
    if vi_i < 0 || (vi_i as usize) >= UV_ROW.len() {
        return oog_encode(u, v);
    }
    let row = UV_ROW[vi_i as usize];
    if u < f64::from(row.0) {
        return oog_encode(u, v);
    }
    let ui = ((u - f64::from(row.0)) / UV_SQSIZ) as i32;
    if ui < 0 || ui >= i32::from(row.1) {
        return oog_encode(u, v);
    }
    i32::from(row.2) + ui
}

#[inline]
fn rgb8_to_xyz(r: u8, g: u8, b: u8) -> [f32; 3] {
    let rl = (f64::from(r) / 255.0).powi(2);
    let gl = (f64::from(g) / 255.0).powi(2);
    let bl = (f64::from(b) / 255.0).powi(2);
    let x = 0.412453 * rl + 0.357580 * gl + 0.180423 * bl;
    let y = 0.212671 * rl + 0.715160 * gl + 0.072169 * bl;
    let z = 0.019334 * rl + 0.119193 * gl + 0.950227 * bl;
    [x as f32, y as f32, z as f32]
}

fn pack_luv24_from_xyz(xyz: [f32; 3]) -> u32 {
    let le = logl10_from_y(f64::from(xyz[1]));
    let s = f64::from(xyz[0]) + 15.0 * f64::from(xyz[1]) + 3.0 * f64::from(xyz[2]);
    let (u, v) = if le == 0 || s <= 0.0 {
        (UV_U_NEU, UV_V_NEU)
    } else {
        (4.0 * f64::from(xyz[0]) / s, 9.0 * f64::from(xyz[1]) / s)
    };
    let ce = uv_encode(u, v).clamp(0, 16288) as u32;
    ((le as u32 & 0x3ff) << 14) | ce
}

fn pack_luv32_from_xyz(xyz: [f32; 3]) -> u32 {
    let le = logl16_from_y(f64::from(xyz[1])) as u32 & 0xffff;
    let s = f64::from(xyz[0]) + 15.0 * f64::from(xyz[1]) + 3.0 * f64::from(xyz[2]);
    let (u, v) = if le == 0 || s <= 0.0 {
        (UV_U_NEU, UV_V_NEU)
    } else {
        (4.0 * f64::from(xyz[0]) / s, 9.0 * f64::from(xyz[1]) / s)
    };
    let ue = if u <= 0.0 { 0 } else { (UV_SCALE * u) as i32 }.clamp(0, 255) as u32;
    let ve = if v <= 0.0 { 0 } else { (UV_SCALE * v) as i32 }.clamp(0, 255) as u32;
    (le << 16) | (ue << 8) | ve
}

fn encode_sgi_rle_plane(words: &[u32], shift: u32, out: &mut Vec<u8>) {
    let mask = 0xffu32 << shift;
    let mut i = 0usize;
    let n = words.len();
    while i < n {
        let mut beg = i;
        let mut rc = 0usize;
        while beg < n {
            let b = words[beg] & mask;
            rc = 1;
            while rc < 129 && beg + rc < n && (words[beg + rc] & mask) == b {
                rc += 1;
            }
            if rc >= 3 {
                break;
            }
            beg += rc;
            rc = 0;
        }
        while i < beg {
            let lit = (beg - i).min(127);
            out.push(lit as u8);
            for k in 0..lit {
                out.push(((words[i + k] >> shift) & 0xff) as u8);
            }
            i += lit;
        }
        if rc >= 3 {
            out.push((128 - 2 + rc) as u8);
            out.push(((words[beg] >> shift) & 0xff) as u8);
            i = beg + rc;
        }
    }
}

fn read_ne_i16(bytes: &[u8]) -> i16 {
    i16::from_ne_bytes([bytes[0], bytes[1]])
}

fn read_ne_f32(bytes: &[u8]) -> f32 {
    f32::from_ne_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
}

/// Encode `SGILOG24` (`Compression = 34677`) according to `datafmt`:
/// `0 = FLOAT` (XYZ `f32x3`), `1 = 16BIT` (`Luv48` `i16x3`), `3 = 8BIT` (`RGB u8x3`).
pub fn encode_logluv24(
    raw: &[u8],
    width: u32,
    height: u32,
    datafmt: i32,
) -> CoreResult<Vec<u8>> {
    let npixels = (width as usize)
        .checked_mul(height as usize)
        .ok_or(TiffCoreError::InvalidGeometry("encode_logluv24 pixel count overflow"))?;
    let elem_bytes = match datafmt {
        0 => 12,
        1 => 6,
        3 => 3,
        _ => {
            return Err(TiffCoreError::InvalidArgument(format!(
                "encode_logluv24: unsupported SGILOGDATAFMT {datafmt}"
            )));
        }
    };
    let need = npixels
        .checked_mul(elem_bytes)
        .ok_or(TiffCoreError::InvalidGeometry("encode_logluv24 byte size overflow"))?;
    if raw.len() != need {
        return Err(TiffCoreError::InvalidArgument(format!(
            "encode_logluv24: raw length {} does not match {need}",
            raw.len()
        )));
    }
    let mut out = Vec::with_capacity(npixels * 3);
    for px in raw.chunks_exact(elem_bytes) {
        let p = match datafmt {
            0 => pack_luv24_from_xyz([read_ne_f32(&px[0..4]), read_ne_f32(&px[4..8]), read_ne_f32(&px[8..12])]),
            3 => pack_luv24_from_xyz(rgb8_to_xyz(px[0], px[1], px[2])),
            _ => {
                let l16 = i32::from(read_ne_i16(&px[0..2]));
                let u15 = f64::from(read_ne_i16(&px[2..4]));
                let v15 = f64::from(read_ne_i16(&px[4..6]));
                let le = if l16 <= 0 {
                    0u32
                } else if l16 >= (1 << 12) + 3314 {
                    (1 << 10) - 1
                } else {
                    ((l16 - 3314) >> 2) as u32
                };
                let ce = uv_encode((u15 + 0.5) / 32768.0, (v15 + 0.5) / 32768.0).clamp(0, 16288) as u32;
                (le << 14) | ce
            }
        };
        out.push(((p >> 16) & 0xff) as u8);
        out.push(((p >> 8) & 0xff) as u8);
        out.push((p & 0xff) as u8);
    }
    Ok(out)
}

/// Encode `SGILOG` (`Compression = 34676`) for `spp == 1` (LogL) or `spp == 3` (LogLuv).
pub fn encode_logluv32(
    raw: &[u8],
    width: u32,
    height: u32,
    samples_per_pixel: u16,
    datafmt: i32,
) -> CoreResult<Vec<u8>> {
    let w = width as usize;
    let h = height as usize;
    let npixels = w
        .checked_mul(h)
        .ok_or(TiffCoreError::InvalidGeometry("encode_logluv32 pixel count overflow"))?;
    let elem_bytes = match (samples_per_pixel, datafmt) {
        (1, 0) => 4,
        (1, 1) => 2,
        (1, 3) => 1,
        (3, 0) => 12,
        (3, 1) => 6,
        (3, 3) => 3,
        _ => {
            return Err(TiffCoreError::InvalidArgument(format!(
                "encode_logluv32: unsupported spp={samples_per_pixel} datafmt={datafmt}"
            )));
        }
    };
    let need = npixels
        .checked_mul(elem_bytes)
        .ok_or(TiffCoreError::InvalidGeometry("encode_logluv32 byte size overflow"))?;
    if raw.len() != need {
        return Err(TiffCoreError::InvalidArgument(format!(
            "encode_logluv32: raw length {} does not match {need}",
            raw.len()
        )));
    }
    let planes: &[u32] = if samples_per_pixel == 1 { &[8, 0] } else { &[24, 16, 8, 0] };
    let mut row_tp = vec![0u32; w];
    let mut out = Vec::with_capacity(npixels * planes.len());
    for y in 0..h {
        let row = &raw[y * w * elem_bytes..(y + 1) * w * elem_bytes];
        for (x, px) in row.chunks_exact(elem_bytes).enumerate() {
            row_tp[x] = match (samples_per_pixel, datafmt) {
                (1, 0) => (logl16_from_y(f64::from(read_ne_f32(px))) as u16) as u32,
                (1, 1) => (read_ne_i16(px) as u16) as u32,
                (1, 3) => {
                    let yval = (f64::from(px[0]) / 255.0).powi(2);
                    (logl16_from_y(yval) as u16) as u32
                }
                (3, 0) => pack_luv32_from_xyz([read_ne_f32(&px[0..4]), read_ne_f32(&px[4..8]), read_ne_f32(&px[8..12])]),
                (3, 3) => pack_luv32_from_xyz(rgb8_to_xyz(px[0], px[1], px[2])),
                _ => {
                    let l16 = (read_ne_i16(&px[0..2]) as u16) as u32;
                    let u15 = i32::from(read_ne_i16(&px[2..4]));
                    let v15 = i32::from(read_ne_i16(&px[4..6]));
                    let ue = ((u15 as f64) * (UV_SCALE / 32768.0)).clamp(0.0, 255.0) as u32;
                    let ve = ((v15 as f64) * (UV_SCALE / 32768.0)).clamp(0.0, 255.0) as u32;
                    (l16 << 16) | (ue << 8) | ve
                }
            };
        }
        for &shft in planes {
            encode_sgi_rle_plane(&row_tp, shft, &mut out);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::io::Cursor;

    // ----- helpers --------------------------------------------------------

    /// Deterministic pseudo-random byte pattern (LCG).
    fn pattern(len: usize, seed: u32) -> Vec<u8> {
        let mut state = seed | 1;
        (0..len)
            .map(|_| {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (state >> 24) as u8
            })
            .collect()
    }

    /// Pack '0'/'1' pixel strings (MSB-first; 0 = white, 1 = black)
    /// into raw 1-bit rows.
    fn pack_bit_rows(rows: &[&str]) -> Vec<u8> {
        let width = rows.first().map_or(0, |r| r.len());
        assert!(rows.iter().all(|r| r.len() == width));
        let row_bytes = width.div_ceil(8);
        let mut out = vec![0u8; row_bytes * rows.len()];
        for (y, row) in rows.iter().enumerate() {
            for (x, ch) in row.bytes().enumerate() {
                if ch == b'1' {
                    out[y * row_bytes + x / 8] |= 1 << (7 - (x % 8));
                }
            }
        }
        out
    }

    /// Pack a row of 0/1 pixels (one byte per pixel) into 1-bit rows.
    fn pack_pixel_rows(rows: &[Vec<u8>]) -> Vec<u8> {
        let width = rows.first().map_or(0, Vec::len);
        assert!(rows.iter().all(|r| r.len() == width));
        let row_bytes = width.div_ceil(8);
        let mut out = vec![0u8; row_bytes * rows.len()];
        for (y, row) in rows.iter().enumerate() {
            for (x, &pix) in row.iter().enumerate() {
                if pix != 0 {
                    out[y * row_bytes + x / 8] |= 1 << (7 - (x % 8));
                }
            }
        }
        out
    }

    /// Pack 4-bit pixels MSB-first, with a zero padding nibble.
    fn pack_nibbles(pixels: &[u8]) -> Vec<u8> {
        let mut out = vec![0u8; pixels.len().div_ceil(2)];
        for (i, &pix) in pixels.iter().enumerate() {
            if i & 1 == 0 {
                out[i / 2] = (pix & 0xf) << 4;
            } else {
                out[i / 2] |= pix & 0xf;
            }
        }
        out
    }

    fn fnv1a64(bytes: &[u8]) -> u64 {
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        for &b in bytes {
            hash ^= u64::from(b);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        hash
    }

    /// Test-only decoder for TIFF Compression=2 (MH RLE): decodes runs
    /// starting with white, byte-aligning after every scanline.
    fn decode_ccitt_rle_test(encoded: &[u8], width: u32, height: u32) -> Vec<u8> {
        fn reverse_map(
            entries: &[(u16, Bits)],
        ) -> HashMap<(u8, u16), u16> {
            entries
                .iter()
                .map(|&(run, bits)| ((bits.len, bits.data), run))
                .collect()
        }
        let white_map = reverse_map(&fax34::maps::white::ENTRIES);
        let black_map = reverse_map(&fax34::maps::black::ENTRIES);

        let width_usize = width as usize;
        let row_bytes = width_usize.div_ceil(8);
        let mut out = vec![0u8; row_bytes * height as usize];
        let mut byte_idx = 0usize;
        let mut bit_pos = 0u32; // bits already consumed in current byte

        let next_bit = |byte_idx: &mut usize, bit_pos: &mut u32| -> u8 {
            let byte = encoded[*byte_idx];
            let bit = (byte >> (7 - *bit_pos)) & 1;
            *bit_pos += 1;
            if *bit_pos == 8 {
                *bit_pos = 0;
                *byte_idx += 1;
            }
            bit
        };

        for row in 0..height as usize {
            let mut is_white = true;
            let mut x = 0usize;
            while x < width_usize {
                // Decode one run: makeup codes (>= 64) then a
                // terminating code (< 64).
                let mut run: u32 = 0;
                loop {
                    let (mut len, mut data) = (0u8, 0u16);
                    let code = loop {
                        let bit = next_bit(&mut byte_idx, &mut bit_pos);
                        len += 1;
                        data = (data << 1) | u16::from(bit);
                        let map = if is_white { &white_map } else { &black_map };
                        if let Some(&found) = map.get(&(len, data)) {
                            break found;
                        }
                        assert!(len < 16, "no MH code matches prefix data={data:b}");
                    };
                    run += u32::from(code);
                    if code < 64 {
                        break;
                    }
                }
                let take = (run as usize).min(width_usize - x);
                if !is_white {
                    for i in x..x + take {
                        out[row * row_bytes + i / 8] |= 1 << (7 - (i % 8));
                    }
                }
                x += take;
                is_white = !is_white;
            }
            // Pad to the next byte boundary after every scanline.
            if bit_pos != 0 {
                bit_pos = 0;
                byte_idx += 1;
            }
        }
        out
    }

    /// Test-only Fax3 (Group 3 1-D) decoder based on
    /// `fax34::decoder::decode_g3`.
    fn decode_fax3_test(encoded: &[u8], width: u32, height: u32) -> Vec<u8> {
        let mut lines: Vec<Vec<u16>> = Vec::new();
        let _result = fax34::decoder::decode_g3(encoded.iter().copied(), |line| {
            lines.push(line.to_vec());
        });
        assert_eq!(
            lines.len() as u32,
            height,
            "decode_g3 produced {} lines, expected {height}",
            lines.len()
        );
        let width_usize = width as usize;
        let row_bytes = width_usize.div_ceil(8);
        let mut out = vec![0u8; row_bytes * height as usize];
        for (y, line) in lines.iter().enumerate() {
            for (x, pel) in fax34::decoder::pels(line, width as u16).enumerate() {
                let is_black = matches!(pel, fax34::Color::Black);
                if is_black {
                    assert!(x < width_usize);
                    out[y * row_bytes + x / 8] |= 1 << (7 - (x % 8));
                }
            }
        }
        out
    }

    /// Decode a WebP produced by `encode_webp` back to `spp` samples
    /// per pixel (expanding the L8/La8 forms, which the WebP decoder
    /// reports as RGB(A)).
    fn decode_webp_test(encoded: &[u8], width: u32, height: u32, spp: u16) -> Vec<u8> {
        let mut decoder = image_webp::WebPDecoder::new(Cursor::new(encoded)).expect("WebP header");
        assert_eq!(decoder.dimensions(), (width, height));
        let buf_len = decoder.output_buffer_size().expect("output size");
        let mut buf = vec![0u8; buf_len];
        decoder.read_image(&mut buf).expect("WebP decode");
        let pixels = (width * height) as usize;
        match spp {
            1 => {
                assert_eq!(buf_len, pixels * 3, "L8 should decode as RGB");
                let mut out = Vec::with_capacity(pixels);
                for px in buf.chunks_exact(3) {
                    assert_eq!(px[0], px[1], "gray pixel R != G");
                    assert_eq!(px[0], px[2], "gray pixel R != B");
                    out.push(px[0]);
                }
                out
            }
            2 => {
                assert_eq!(buf_len, pixels * 4, "La8 should decode as RGBA");
                let mut out = Vec::with_capacity(pixels * 2);
                for px in buf.chunks_exact(4) {
                    assert_eq!(px[0], px[1], "gray pixel R != G");
                    assert_eq!(px[0], px[2], "gray pixel R != B");
                    out.push(px[0]);
                    out.push(px[3]);
                }
                out
            }
            3 => {
                assert_eq!(buf_len, pixels * 3);
                buf
            }
            4 => {
                assert_eq!(buf_len, pixels * 4);
                buf
            }
            _ => unreachable!(),
        }
    }

    // ----- WebP -----------------------------------------------------------

    #[test]
    fn webp_roundtrip_spp1_l8() {
        let (w, h) = (13u32, 7u32);
        let raw = pattern((w * h) as usize, 11);
        let encoded = encode_webp(&raw, w, h, 1, 8).unwrap();
        assert_eq!(&encoded[0..4], b"RIFF");
        assert_eq!(&encoded[8..12], b"WEBP");
        assert_eq!(decode_webp_test(&encoded, w, h, 1), raw);
    }

    #[test]
    fn webp_roundtrip_spp2_la8() {
        let (w, h) = (9u32, 5u32);
        let raw = pattern((w * h * 2) as usize, 23);
        let encoded = encode_webp(&raw, w, h, 2, 8).unwrap();
        assert_eq!(decode_webp_test(&encoded, w, h, 2), raw);
    }

    #[test]
    fn webp_roundtrip_spp3_rgb8() {
        let (w, h) = (16u32, 16u32);
        let raw = pattern((w * h * 3) as usize, 37);
        let encoded = encode_webp(&raw, w, h, 3, 8).unwrap();
        assert_eq!(decode_webp_test(&encoded, w, h, 3), raw);
    }

    #[test]
    fn webp_roundtrip_spp4_rgba8() {
        let (w, h) = (3u32, 3u32);
        let raw: Vec<u8> = (0..(w * h * 4)).map(|i| (i * 29 + 7) as u8).collect();
        let encoded = encode_webp(&raw, w, h, 4, 8).unwrap();
        assert_eq!(decode_webp_test(&encoded, w, h, 4), raw);
    }

    #[test]
    fn webp_rejects_invalid_arguments() {
        let raw = vec![0u8; 12];
        // bits_per_sample must be 8.
        assert!(encode_webp(&raw, 2, 2, 3, 16).is_err());
        assert!(encode_webp(&raw, 2, 2, 3, 1).is_err());
        // spp must be 1..=4.
        assert!(encode_webp(&raw, 2, 2, 0, 8).is_err());
        assert!(encode_webp(&raw, 2, 2, 5, 8).is_err());
        // raw length must match exactly.
        assert!(encode_webp(&raw[..11], 2, 2, 3, 8).is_err());
        assert!(encode_webp(&raw, 2, 2, 4, 8).is_err());
        assert!(encode_webp(&[], 0, 0, 1, 8).is_err());
    }

    // ----- CCITT RLE (Compression=2) --------------------------------------

    #[test]
    fn ccitt_rle_roundtrip_odd_and_byte_widths() {
        let rows: Vec<Vec<u8>> = vec![
            b"0000000000000".iter().map(|c| c - b'0').collect(),
            b"1111111111111".iter().map(|c| c - b'0').collect(),
            b"1010101010101".iter().map(|c| c - b'0').collect(),
            b"0000111110000".iter().map(|c| c - b'0').collect(),
        ];
        let raw = pack_pixel_rows(&rows);
        let encoded = encode_ccitt_rle(&raw, 13, 4, 1).unwrap();
        assert_eq!(decode_ccitt_rle_test(&encoded, 13, 4), raw);

        // Width 8: rows end exactly on a byte boundary.
        let raw8 = pack_bit_rows(&["01001110", "11110000", "00000001"]);
        let encoded8 = encode_ccitt_rle(&raw8, 8, 3, 1).unwrap();
        assert_eq!(decode_ccitt_rle_test(&encoded8, 8, 3), raw8);

        // Width 1: a single bit per row, padded to a full byte each time.
        let raw1 = pack_bit_rows(&["0", "1", "1", "0", "1"]);
        let encoded1 = encode_ccitt_rle(&raw1, 1, 5, 1).unwrap();
        assert_eq!(decode_ccitt_rle_test(&encoded1, 1, 5), raw1);

        // Width 9: one bit into the second byte of each row.
        let raw9 = pack_bit_rows(&["111111111", "100000001"]);
        let encoded9 = encode_ccitt_rle(&raw9, 9, 2, 1).unwrap();
        assert_eq!(decode_ccitt_rle_test(&encoded9, 9, 2), raw9);
    }

    #[test]
    fn ccitt_rle_roundtrip_1728_and_long_runs() {
        let w = 1728usize;
        let mut stripe = vec![0u8; w];
        for (i, px) in stripe.iter_mut().enumerate() {
            *px = u8::from(i % 2 == 1);
        }
        let rows: Vec<Vec<u8>> = vec![
            vec![0; w], // all white: one long white run
            vec![1; w], // all black: white 0, black 1728
            stripe,     // alternating single-pixel runs
        ];
        // A row exercising makeup codes and exact segment lengths:
        // white 100, black 63, white 64, black 1, white 1500 (= 1728).
        let mut segs = Vec::new();
        segs.extend(vec![0u8; 100]);
        segs.extend(vec![1u8; 63]);
        segs.extend(vec![0u8; 64]);
        segs.push(1);
        segs.extend(vec![0u8; 1500]);
        assert_eq!(segs.len(), w);
        let mut rows_with_segs = rows.clone();
        rows_with_segs.push(segs);
        let raw = pack_pixel_rows(&rows_with_segs);
        let encoded = encode_ccitt_rle(&raw, w as u32, rows_with_segs.len() as u32, 1).unwrap();
        assert_eq!(
            decode_ccitt_rle_test(&encoded, w as u32, rows_with_segs.len() as u32),
            raw
        );

        // Runs beyond the largest (2560) makeup code.
        let raw_long = pack_pixel_rows(&[vec![0u8; 5000], vec![1u8; 5000]]);
        let encoded_long = encode_ccitt_rle(&raw_long, 5000, 2, 1).unwrap();
        assert_eq!(decode_ccitt_rle_test(&encoded_long, 5000, 2), raw_long);
    }

    #[test]
    fn ccitt_rle_rejects_invalid_arguments() {
        let raw = vec![0u8; 4];
        assert!(encode_ccitt_rle(&raw, 13, 2, 8).is_err());
        assert!(encode_ccitt_rle(&raw, 13, 2, 16).is_err());
        // ceil(13/8)*2 = 4: one byte short / long must fail.
        assert!(encode_ccitt_rle(&raw[..3], 13, 2, 1).is_err());
        assert!(encode_ccitt_rle(&[0u8; 5], 13, 2, 1).is_err());
    }

    // ----- Fax3 (Compression=3) -------------------------------------------

    #[test]
    fn fax3_roundtrip_width13() {
        let raw = pack_bit_rows(&[
            "0000000000000",
            "1111111111111",
            "1010101010101",
            "0000111110000",
        ]);
        let encoded = encode_fax3(&raw, 13, 4, 1).unwrap();
        assert_eq!(decode_fax3_test(&encoded, 13, 4), raw);
    }

    #[test]
    fn fax3_roundtrip_1728_multiline() {
        let w = 1728usize;
        let mut stripe = vec![0u8; w];
        for (i, px) in stripe.iter_mut().enumerate() {
            *px = u8::from(i % 2 == 1);
        }
        let mut segs = Vec::new();
        segs.extend(vec![0u8; 100]);
        segs.extend(vec![1u8; 63]);
        segs.extend(vec![0u8; 64]);
        segs.push(1);
        segs.extend(vec![0u8; 1500]);
        assert_eq!(segs.len(), w);
        let rows: Vec<Vec<u8>> = vec![vec![0; w], vec![1; w], stripe, segs];
        let raw = pack_pixel_rows(&rows);
        let encoded = encode_fax3(&raw, w as u32, rows.len() as u32, 1).unwrap();
        assert_eq!(
            decode_fax3_test(&encoded, w as u32, rows.len() as u32),
            raw
        );
    }

    #[test]
    fn fax3_roundtrip_long_runs_and_tiny_widths() {
        // Runs longer than the largest (2560) makeup code.
        let raw_long = pack_pixel_rows(&[vec![0u8; 5000], vec![1u8; 5000]]);
        let encoded_long = encode_fax3(&raw_long, 5000, 2, 1).unwrap();
        assert_eq!(decode_fax3_test(&encoded_long, 5000, 2), raw_long);

        // Width 1, alternating rows.
        let raw1 = pack_bit_rows(&["0", "1", "0", "1", "1"]);
        let encoded1 = encode_fax3(&raw1, 1, 5, 1).unwrap();
        assert_eq!(decode_fax3_test(&encoded1, 1, 5), raw1);

        // Single all-black row: white run of 0, then a black run.
        let rawb = pack_bit_rows(&["11111111"]);
        let encodedb = encode_fax3(&rawb, 8, 1, 1).unwrap();
        assert_eq!(decode_fax3_test(&encodedb, 8, 1), rawb);
    }

    #[test]
    fn fax3_rejects_invalid_arguments() {
        let raw = vec![0u8; 4];
        assert!(encode_fax3(&raw, 13, 2, 8).is_err());
        assert!(encode_fax3(&raw, 13, 2, 2).is_err());
        assert!(encode_fax3(&raw[..3], 13, 2, 1).is_err());
        assert!(encode_fax3(&[0u8; 5], 13, 2, 1).is_err());
    }

    #[test]
    fn fax3_fillbits_roundtrip_aligns_eols_to_byte_boundary() {
        let raw = pack_bit_rows(&[
            "0000000000000",
            "1010101010101",
            "1111111111111",
            "0101010101010",
        ]);
        let enc = encode_fax3_with_options(&raw, 13, 4, 1, true).unwrap();
        // Leading padded EOL ends on byte boundary: 4 zero fill bits + 12-bit 0x001 = 0x00 0x01.
        assert_eq!(&enc[..2], &[0x00, 0x01]);
        assert_eq!(decode_fax3_test(&enc, 13, 4), raw);
    }

    // ----- Thunderscan (Compression=32809) --------------------------------

    #[test]
    fn thunderscan_synthetic_all_opcodes() {
        // Width 16, one scanline. Stream, opcode by opcode:
        //   0x00            run 0: no-op filler
        //   0xC5            raw pixel 5                     -> [5]
        //   0x94 (10 010100) 3-bit deltas: +2, skip         -> [7]
        //   0x5B (01 011011) 2-bit deltas: +1, skip, -1     -> [8, 7]
        //   0x03            run 3 of last pixel 7           -> [7, 7, 7]
        //   0xAF (10 101111) 3-bit deltas: -3, -1           -> [4, 3]
        //   0xC0            raw pixel 0                     -> [0]
        //   0x06            run 6 of 0                      -> [0, ..]
        let stream: [u8; 8] = [0x00, 0xC5, 0x94, 0x5B, 0x03, 0xAF, 0xC0, 0x06];
        let expected_pixels: [u8; 16] = [5, 7, 8, 7, 7, 7, 7, 4, 3, 0, 0, 0, 0, 0, 0, 0];
        let decoded = decode_thunderscan(&stream, 16, 1).unwrap();
        assert_eq!(decoded, pack_nibbles(&expected_pixels));
        assert_eq!(
            decoded,
            vec![0x57, 0x87, 0x77, 0x74, 0x30, 0x00, 0x00, 0x00]
        );

        // Trailing bytes after the final pixel are ignored (libtiff
        // likewise stops once the strip is full).
        let mut trailing = stream.to_vec();
        trailing.extend_from_slice(&[0xFF, 0xFF, 0x00]);
        assert_eq!(decode_thunderscan(&trailing, 16, 1).unwrap(), decoded);
    }

    #[test]
    fn thunderscan_per_scanline_reset_and_odd_widths() {
        // Width 3 (odd: the low nibble of each row's last byte is
        // padding and must stay zero), height 2. Each row is encoded
        // afresh starting from last_pixel = 0:
        //   0x89 (10 001001) 3-bit: +1, +1   -> 1, 2
        //   0x8C (10 001100) 3-bit: +1, skip -> 3
        let row_stream: [u8; 2] = [0x89, 0x8C];
        let mut stream = row_stream.to_vec();
        stream.extend_from_slice(&row_stream);
        let decoded = decode_thunderscan(&stream, 3, 2).unwrap();
        assert_eq!(decoded, vec![0x12, 0x30, 0x12, 0x30]);

        // Width 5: raw 15 then a run of 4 (run starting at an odd
        // pixel), and a run of 5 zeroes from the row start.
        let decoded5 = decode_thunderscan(&[0xCF, 0x04], 5, 1).unwrap();
        assert_eq!(decoded5, vec![0xFF, 0xFF, 0xF0]);
        let decoded5z = decode_thunderscan(&[0x05], 5, 1).unwrap();
        assert_eq!(decoded5z, vec![0x00, 0x00, 0x00]);

        // Width 1: one raw pixel per row, high nibble only.
        let decoded1 = decode_thunderscan(&[0xC9, 0xC3], 1, 2).unwrap();
        assert_eq!(decoded1, vec![0x90, 0x30]);

        // A delta byte that reaches the width mid-byte: the remaining
        // delta in that byte updates last_pixel but emits nothing
        // (the `SETPIXEL` guard in tif_thunder.c), and the row is
        // still complete. Row pixels: 1, 2, 3.
        let spill = decode_thunderscan(&[0x89, 0x89], 3, 1).unwrap();
        assert_eq!(spill, vec![0x12, 0x30]);

        // 2-bit deltas with a skip in every position, and wrap-around
        // below zero: raw 0, then deltas -1 (wraps to 15), skip, +0.
        //   0xC0 raw 0; 0x40|(3<<4)|(2<<2)|0 = 0x78 -> [15, 14? no:
        //   codes are 3 (-1 -> 15), 2 (skip), 0 (+0 -> 15)]
        let wrap = decode_thunderscan(&[0xC0, 0x78, 0x01], 4, 1).unwrap();
        // pixels: 0, 15, 15, then run 1 of 15 -> 0x0F, 0xFF
        assert_eq!(wrap, vec![0x0F, 0xFF]);
    }

    #[test]
    fn thunderscan_rejects_truncated_and_overrun() {
        // Truncated: one pixel, then EOF.
        assert!(decode_thunderscan(&[0xC1], 4, 1).is_err());
        // Empty input for a non-empty image.
        assert!(decode_thunderscan(&[], 4, 1).is_err());
        // Run that overruns the scanline width (from the row start).
        assert!(decode_thunderscan(&[10], 4, 1).is_err());
        // Run that overruns starting at an odd pixel.
        assert!(decode_thunderscan(&[0xC1, 4], 4, 1).is_err());
        // Second row truncated.
        assert!(decode_thunderscan(&[0x04, 0xC1], 4, 2).is_err());
        // Zero-sized images decode to empty output.
        assert_eq!(decode_thunderscan(&[], 0, 0).unwrap(), Vec::<u8>::new());
        assert_eq!(decode_thunderscan(&[], 4, 0).unwrap(), Vec::<u8>::new());
        assert_eq!(decode_thunderscan(&[], 0, 4).unwrap(), Vec::<u8>::new());
    }

    #[test]
    fn thunderscan_corpus_text_tif() {
        let path = "/tmp/sariel/libtiff/r3p_corpora/libtiffpic/text.tif";
        let Ok(data) = std::fs::read(path) else {
            return; // corpus not present in this environment
        };
        if data.len() < 8 {
            return;
        }
        let little = match &data[0..2] {
            b"II" => true,
            b"MM" => false,
            _ => return,
        };
        let u16_at = |off: usize| -> u16 {
            let b = &data[off..off + 2];
            if little {
                u16::from_le_bytes([b[0], b[1]])
            } else {
                u16::from_be_bytes([b[0], b[1]])
            }
        };
        let u32_at = |off: usize| -> u32 {
            let b = &data[off..off + 4];
            if little {
                u32::from_le_bytes([b[0], b[1], b[2], b[3]])
            } else {
                u32::from_be_bytes([b[0], b[1], b[2], b[3]])
            }
        };
        assert_eq!(u16_at(2), 42, "text.tif should be a classic TIFF");
        let ifd = u32_at(4) as usize;
        let count = u16_at(ifd) as usize;
        let type_size = |typ: u16| -> usize {
            match typ {
                1 | 2 | 6 | 7 => 1,
                3 | 8 => 2,
                4 | 9 | 11 => 4,
                5 | 10 | 12 => 8,
                16 | 17 | 18 => 8,
                _ => 1,
            }
        };
        let tag_values = |tag: u16| -> Vec<u64> {
            for i in 0..count {
                let entry = ifd + 2 + i * 12;
                if u16_at(entry) != tag {
                    continue;
                }
                let typ = u16_at(entry + 2);
                let n = u32_at(entry + 4) as usize;
                let size = type_size(typ);
                let total = n * size;
                let start = if total <= 4 {
                    entry + 8
                } else {
                    u32_at(entry + 8) as usize
                };
                return (0..n)
                    .map(|k| match typ {
                        3 => u64::from(u16_at(start + k * 2)),
                        4 => u64::from(u32_at(start + k * 4)),
                        16 | 17 | 18 => {
                            let lo = u32_at(start + k * 8) as u64;
                            let hi = u32_at(start + k * 8 + 4) as u64;
                            if little {
                                lo | (hi << 32)
                            } else {
                                (lo << 32) | hi
                            }
                        }
                        _ => u64::from(data[start + k * size]),
                    })
                    .collect();
            }
            Vec::new()
        };

        let width = tag_values(256)[0] as u32;
        let height = tag_values(257)[0] as u32;
        if let Some(&compression) = tag_values(259).first() {
            assert_eq!(compression, 32809, "text.tif should be Thunderscan");
        }
        let rows_per_strip = tag_values(278).first().copied().unwrap_or(u64::from(height));
        let offsets = tag_values(273);
        let byte_counts = tag_values(279);
        assert!(!offsets.is_empty() && !byte_counts.is_empty());

        // Expected FNV-1a hashes were produced independently by
        // system C libtiff (`TIFFReadEncodedStrip` /
        // `TIFFReadScanline`) over this exact file. Note that C
        // libtiff also fails the final strip of text.tif: the strip
        // encodes only 36 of its 39 rows (rows 356..359 are absent),
        // so rows 0..356 are the decodable prefix.
        let strip_hashes: [u64; 5] = [
            0x19ea_9c95_209a_5540,
            0x6705_01ee_e333_97f9,
            0x19a8_1d2f_c16b_ad11,
            0x3d37_f7e6_3d69_42be,
            0xc9a5_3f59_c764_8e8c,
        ];
        assert_eq!(offsets.len(), 6);
        let mut decoded = Vec::new();
        for (i, &off) in offsets.iter().enumerate() {
            let rows_left = height.saturating_sub((i as u64 * rows_per_strip) as u32);
            let rows = rows_left.min(rows_per_strip as u32);
            if rows == 0 {
                break;
            }
            let off = off as usize;
            let end = off + byte_counts[i] as usize;
            let payload = &data[off..end];
            if i < strip_hashes.len() {
                let strip = decode_thunderscan(payload, width, rows)
                    .unwrap_or_else(|e| panic!("text.tif strip {i} should decode: {e:?}"));
                assert_eq!(fnv1a64(&strip), strip_hashes[i], "strip {i} hash");
                decoded.extend_from_slice(&strip);
            } else {
                // Final strip: 39 rows are declared, but only the
                // first 36 are present in the file (C libtiff agrees:
                // `TIFFReadEncodedStrip` returns -1 for this strip).
                assert!(
                    decode_thunderscan(payload, width, rows).is_err(),
                    "final text.tif strip should be truncated"
                );
                let present_rows = rows - 3;
                let partial = decode_thunderscan(payload, width, present_rows)
                    .expect("present rows of final text.tif strip should decode");
                assert_eq!(fnv1a64(&partial), 0xd5cf_bafe_544f_ea45);
                decoded.extend_from_slice(&partial);
            }
        }
        let row_bytes = width.div_ceil(2) as usize;
        assert_eq!(decoded.len(), row_bytes * 356);
        assert_eq!(&decoded[0..16], b"\xff\xff\xff\xff\xff\xff\xff\xff\xff\xff\xff\xff\xff\xdb\x98\x88");
        // C libtiff scanlines 0..356, FNV-1a.
        assert_eq!(fnv1a64(&decoded), 0x5908_3ae6_24dd_5aba);
    }

    #[test]
    fn fax3_2d_roundtrip_pass_vertical_horizontal_and_rejections() {
        // Invalid geometries rejected cleanly.
        assert!(decode_fax3_2d(&[], 0, 1, false).is_err());
        assert!(decode_fax3_2d(&[], 8, 0, false).is_err());
        assert!(decode_fax3_2d(&[], 70_000, 1, false).is_err());

        // Construct a 3-row 8px Fax3 2D stream:
        // Row 0 (tag=1 -> 1D): 2 white, 4 black, 2 white -> 11000011 -> 0x3C?
        //   MSB bits [0..2]=white, [2..6]=black, [6..8]=white => 0011_1100 = 0x3C.
        // Row 1 (tag=0 -> 2D): V(0) -> b1=2, a1=2; VL(1) -> b1=6, a1=5; end -> 00111000 = 0x38.
        // Row 2 (tag=0 -> 2D): H(1W, 2B), Pass, EOL => 1001_0000...
        struct BitBuf(Vec<u8>, u8, u8);
        impl BitBuf {
            fn push(&mut self, bits: u16, len: u8) {
                for i in (0..len).rev() {
                    self.1 = (self.1 << 1) | (((bits >> i) & 1) as u8);
                    self.2 += 1;
                    if self.2 == 8 {
                        self.0.push(self.1);
                        self.1 = 0;
                        self.2 = 0;
                    }
                }
            }
            fn align(&mut self) {
                if self.2 > 0 {
                    self.0.push(self.1 << (8 - self.2));
                    self.1 = 0;
                    self.2 = 0;
                }
            }
        }
        let mut bs = BitBuf(Vec::new(), 0, 0);
        // Line 0: EOL (000000000001), tag=1 (1D), white(2)=0111, black(4)=011, white(2)=0111
        bs.push(0x001, 12);
        bs.push(1, 1);
        bs.push(0b0111, 4);
        bs.push(0b011, 3);
        bs.push(0b0111, 4);
        bs.align();
        // Line 1: EOL, tag=0 (2D), V(0)=1, VL(1)=010, V(0)=1? Wait: remaining white run 3px -> reaches width via EOL!
        bs.push(0x001, 12);
        bs.push(0, 1);
        bs.push(0b1, 1); // a1=2 (white->black)
        bs.push(0b010, 3); // VL(1) from b1=6 -> a1=5 (black->white)
        bs.align();
        // Line 2: EOL, tag=0 (2D), Pass=0001 (a0->b2=5), H(001) + white(1)=000111 + black(2)=11
        bs.push(0x001, 12);
        bs.push(0, 1);
        bs.push(0b0001, 4);
        bs.push(0b001, 3);
        bs.push(0b000111, 6);
        bs.push(0b11, 2);
        bs.push(0x001, 12);
        bs.align();

        let dec = decode_fax3_2d(&bs.0, 8, 3, true).expect("fax3 2d decode");
        assert_eq!(dec.len(), 3);
        assert_eq!(dec[0], 0b0011_1100);
        assert_eq!(dec[1], 0b0011_1000);
        assert_eq!(dec[2], 0b0000_0011);

        // Truncated / garbage stream never panics.
        let garbled = decode_fax3_2d(&[0xff, 0x00, 0xaa, 0x55], 17, 4, false).unwrap();
        assert_eq!(garbled.len(), 3 * 4);
    }

    #[test]
    fn logluv24_and_logluv32_decode_and_reject_malformed() {
        assert!(decode_logluv24(&[0; 2], 1, 1).is_err());
        assert!(decode_logluv24(&[], u32::MAX, u32::MAX).is_err());
        assert!(decode_logluv32(&[], 4, 2, 3).is_err());
        assert!(decode_logluv32(&[128], 4, 1, 3).is_err()); // truncated run value
        assert!(decode_logluv32(&[5, 1, 2], 4, 1, 3).is_err()); // truncated literal run

        // Zero luminance and out-of-range chroma still map safely.
        assert_eq!(logl16_to_y(0), 0.0);
        assert!(logl16_to_y(-0x7fff + 0x100) < 0.0 || logl16_to_y(-1) <= 0.0);
        assert_eq!(luv48_to_rgb24(0, 6000, 15000), [0, 0, 0]);
        assert_eq!(luv48_to_rgb24(15000, 0, 0), [0, 0, 0]);

        let raw24 = [0x00, 0x00, 0x00, 0x90, 0x40, 0x10, 0xff, 0xff, 0xff];
        let out24 = decode_logluv24(&raw24, 3, 1).unwrap();
        assert_eq!(out24.len(), 18);
        let p0 = luv48_to_rgb24(
            i16::from_ne_bytes([out24[6], out24[7]]),
            i16::from_ne_bytes([out24[8], out24[9]]),
            i16::from_ne_bytes([out24[10], out24[11]]),
        );
        assert_ne!(p0, [0, 0, 0]);

        // LogL16 (spp=1, 2 planes): truncated plane 1 must fail.
        let rle_l16 = [129, 0x3c, 1, 0x3e, 128, 0x10];
        assert!(decode_logluv32(&rle_l16, 4, 1, 1).is_err());
        let valid_l16 = [130, 0x3c, 130, 0x01]; // run 4 of 0x3c, run 4 of 0x01
        let dec_l16 = decode_logluv32(&valid_l16, 4, 1, 1).unwrap();
        assert_eq!(dec_l16.len(), 8);
        assert_eq!(i16::from_ne_bytes([dec_l16[0], dec_l16[1]]), 0x3c01);

        // LogLuv32 (spp=3, 4 planes): 2 pixels.
        let valid_luv32 = [128, 0x3c, 128, 0x01, 128, 0x56, 128, 0xc2];
        let dec_luv32 = decode_logluv32(&valid_luv32, 2, 1, 3).unwrap();
        assert_eq!(dec_luv32.len(), 12);

        // SGILOGDATAFMT read conversions (FLOAT=0, 16BIT=1, 8BIT=3) for spp=1 and spp=3.
        let mut xyz_in = Vec::new();
        for f in [0.2f32, 0.4, 0.1, 0.95, 1.0, 1.08] {
            xyz_in.extend_from_slice(&f.to_ne_bytes());
        }
        let enc32 = encode_logluv32(&xyz_in, 2, 1, 3, 0).unwrap();
        let luv16 = decode_logluv32(&enc32, 2, 1, 3).unwrap();
        let xyz_out = convert_logluv_decoded(luv16.clone(), 3, 0).unwrap();
        assert_eq!(xyz_out.len(), 24);
        assert_eq!(convert_logluv_decoded(luv16, 3, 3).unwrap().len(), 6);

        let mut y_in = Vec::new();
        for f in [0.0f32, 0.2, 1.0] {
            y_in.extend_from_slice(&f.to_ne_bytes());
        }
        let enc_l = encode_logluv32(&y_in, 3, 1, 1, 0).unwrap();
        let l16 = decode_logluv32(&enc_l, 3, 1, 1).unwrap();
        assert_eq!(convert_logluv_decoded(l16.clone(), 1, 0).unwrap().len(), 12);
        assert_eq!(convert_logluv_decoded(l16, 1, 3).unwrap(), vec![0, 114, 255]);
    }
}

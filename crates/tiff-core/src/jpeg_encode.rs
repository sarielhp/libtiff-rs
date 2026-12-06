//! Pure-Rust Baseline DCT (SOF0) JPEG encoder used for TIFF `Compression=7`.
//!
//! The encoder emits a complete standalone JFIF-compatible baseline stream
//! (`SOI`, `DQT`, `SOF0`, `DHT`, `SOS`, entropy-coded data, `EOI`) without
//! relying on a native JPEG library. It uses:
//!
//! * the standard Annex K luminance/chrominance quantization tables,
//! * the standard Annex K DC/AC Huffman tables (luma id 0, chroma id 1),
//! * 1x1 sampling for every component (no chroma subsampling), so arbitrary
//!   edge dimensions are handled with edge-replicated 8x8 MCU padding,
//! * an exact f64 separable forward DCT on samples shifted by `-128.0`.
//!
//! For `samples_per_pixel == 3` the caller chooses whether the input is
//! already YCbCr (encoded verbatim as components 1,2,3) or RGB that should be
//! converted with the ITU-R BT.601 full-range matrix.
//!
//! This module contains no `unsafe` code and no panicking path on untrusted
//! input; every failure is reported as a [`TiffCoreError`].

use crate::error::{CoreResult, TiffCoreError};

/// Zig-zag scan order: `ZIGZAG[i]` is the natural (row-major) coefficient
/// index emitted at zig-zag position `i`.
const ZIGZAG: [u8; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20,
    13, 6, 7, 14, 21, 28, 35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59,
    52, 45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63,
];

/// Standard Annex K luminance quantization table (natural order).
const LUMA_QUANT: [u8; 64] = [
    16, 11, 10, 16, 24, 40, 51, 61, 12, 12, 14, 19, 26, 58, 60, 55, 14, 13, 16, 24, 40, 57, 69, 56,
    14, 17, 22, 29, 51, 87, 80, 62, 18, 22, 37, 56, 68, 109, 103, 77, 24, 35, 55, 64, 81, 104, 113,
    92, 49, 64, 78, 87, 103, 121, 120, 101, 72, 92, 95, 98, 112, 100, 103, 99,
];

/// Standard Annex K chrominance quantization table (natural order).
const CHROMA_QUANT: [u8; 64] = [
    17, 18, 24, 47, 99, 99, 99, 99, 18, 21, 26, 66, 99, 99, 99, 99, 24, 26, 56, 99, 99, 99, 99, 99,
    47, 66, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99,
    99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99,
];

/// Annex K DC luminance Huffman code lengths (`BITS[1..=16]`).
const DC_LUMA_BITS: [u8; 16] = [0, 1, 5, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0, 0, 0];
/// Annex K DC luminance Huffman values (`HUFFVAL`).
const DC_LUMA_VALUES: [u8; 12] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11];

/// Annex K DC chrominance Huffman code lengths.
const DC_CHROMA_BITS: [u8; 16] = [0, 3, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0];
/// Annex K DC chrominance Huffman values.
const DC_CHROMA_VALUES: [u8; 12] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11];

/// Annex K AC luminance Huffman code lengths.
const AC_LUMA_BITS: [u8; 16] = [0, 2, 1, 3, 3, 2, 4, 3, 5, 5, 4, 4, 0, 0, 1, 0x7d];
/// Annex K AC luminance Huffman values.
const AC_LUMA_VALUES: [u8; 162] = [
    0x01, 0x02, 0x03, 0x00, 0x04, 0x11, 0x05, 0x12, 0x21, 0x31, 0x41, 0x06, 0x13, 0x51, 0x61, 0x07,
    0x22, 0x71, 0x14, 0x32, 0x81, 0x91, 0xa1, 0x08, 0x23, 0x42, 0xb1, 0xc1, 0x15, 0x52, 0xd1, 0xf0,
    0x24, 0x33, 0x62, 0x72, 0x82, 0x09, 0x0a, 0x16, 0x17, 0x18, 0x19, 0x1a, 0x25, 0x26, 0x27, 0x28,
    0x29, 0x2a, 0x34, 0x35, 0x36, 0x37, 0x38, 0x39, 0x3a, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48, 0x49,
    0x4a, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5a, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68, 0x69,
    0x6a, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78, 0x79, 0x7a, 0x83, 0x84, 0x85, 0x86, 0x87, 0x88, 0x89,
    0x8a, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97, 0x98, 0x99, 0x9a, 0xa2, 0xa3, 0xa4, 0xa5, 0xa6, 0xa7,
    0xa8, 0xa9, 0xaa, 0xb2, 0xb3, 0xb4, 0xb5, 0xb6, 0xb7, 0xb8, 0xb9, 0xba, 0xc2, 0xc3, 0xc4, 0xc5,
    0xc6, 0xc7, 0xc8, 0xc9, 0xca, 0xd2, 0xd3, 0xd4, 0xd5, 0xd6, 0xd7, 0xd8, 0xd9, 0xda, 0xe1, 0xe2,
    0xe3, 0xe4, 0xe5, 0xe6, 0xe7, 0xe8, 0xe9, 0xea, 0xf1, 0xf2, 0xf3, 0xf4, 0xf5, 0xf6, 0xf7, 0xf8,
    0xf9, 0xfa,
];

/// Annex K AC chrominance Huffman code lengths.
const AC_CHROMA_BITS: [u8; 16] = [0, 2, 1, 2, 4, 4, 3, 4, 7, 5, 4, 4, 0, 1, 2, 0x77];
/// Annex K AC chrominance Huffman values.
const AC_CHROMA_VALUES: [u8; 162] = [
    0x00, 0x01, 0x02, 0x03, 0x11, 0x04, 0x05, 0x21, 0x31, 0x06, 0x12, 0x41, 0x51, 0x07, 0x61, 0x71,
    0x13, 0x22, 0x32, 0x81, 0x08, 0x14, 0x42, 0x91, 0xa1, 0xb1, 0xc1, 0x09, 0x23, 0x33, 0x52, 0xf0,
    0x15, 0x62, 0x72, 0xd1, 0x0a, 0x16, 0x24, 0x34, 0xe1, 0x25, 0xf1, 0x17, 0x18, 0x19, 0x1a, 0x26,
    0x27, 0x28, 0x29, 0x2a, 0x35, 0x36, 0x37, 0x38, 0x39, 0x3a, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48,
    0x49, 0x4a, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5a, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68,
    0x69, 0x6a, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78, 0x79, 0x7a, 0x82, 0x83, 0x84, 0x85, 0x86, 0x87,
    0x88, 0x89, 0x8a, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97, 0x98, 0x99, 0x9a, 0xa2, 0xa3, 0xa4, 0xa5,
    0xa6, 0xa7, 0xa8, 0xa9, 0xaa, 0xb2, 0xb3, 0xb4, 0xb5, 0xb6, 0xb7, 0xb8, 0xb9, 0xba, 0xc2, 0xc3,
    0xc4, 0xc5, 0xc6, 0xc7, 0xc8, 0xc9, 0xca, 0xd2, 0xd3, 0xd4, 0xd5, 0xd6, 0xd7, 0xd8, 0xd9, 0xda,
    0xe2, 0xe3, 0xe4, 0xe5, 0xe6, 0xe7, 0xe8, 0xe9, 0xea, 0xf2, 0xf3, 0xf4, 0xf5, 0xf6, 0xf7, 0xf8,
    0xf9, 0xfa,
];

/// Canonical Huffman codes for a single table.
///
/// `codes[symbol]` holds the `(code, bit length)` pair; unused symbols keep
/// `(0, 0)`. Construction guarantees every symbol present in the Annex K
/// tables is assigned a non-zero length.
struct HuffmanTable {
    codes: [(u16, u8); 256],
}

impl HuffmanTable {
    fn from_counts(counts: &[u8; 16], values: &[u8]) -> Self {
        let mut codes = [(0u16, 0u8); 256];
        let mut code: u32 = 0;
        let mut index = 0usize;
        for (i, &count) in counts.iter().enumerate() {
            let length = (i + 1) as u8;
            for _ in 0..count {
                if let Some(&symbol) = values.get(index) {
                    codes[symbol as usize] = (code as u16, length);
                    index += 1;
                }
                code += 1;
            }
            code <<= 1;
        }
        debug_assert_eq!(index, values.len());
        Self { codes }
    }

    fn emit(&self, writer: &mut BitWriter, symbol: u8) {
        let (code, length) = self.codes[symbol as usize];
        debug_assert!(length != 0, "symbol {symbol:#04x} has no Huffman code");
        writer.write_bits(u32::from(code), length);
    }
}

/// MSB-first bit writer that stuffs `0xFF` bytes as `0xFF 0x00`.
struct BitWriter {
    out: Vec<u8>,
    accumulator: u32,
    bit_count: u8,
}

impl BitWriter {
    fn new() -> Self {
        Self {
            out: Vec::new(),
            accumulator: 0,
            bit_count: 0,
        }
    }

    fn write_bits(&mut self, bits: u32, length: u8) {
        if length == 0 {
            return;
        }
        let mask = (1u32 << length) - 1;
        self.accumulator = (self.accumulator << length) | (bits & mask);
        self.bit_count += length;
        while self.bit_count >= 8 {
            let shift = self.bit_count - 8;
            let byte = ((self.accumulator >> shift) & 0xFF) as u8;
            self.push_byte(byte);
            self.bit_count -= 8;
            self.accumulator &= (1u32 << self.bit_count) - 1;
        }
    }

    fn push_byte(&mut self, byte: u8) {
        self.out.push(byte);
        if byte == 0xFF {
            self.out.push(0x00);
        }
    }

    /// Flush the remaining partial byte, padding with 1-bits as required by
    /// the JPEG specification.
    fn finish(mut self) -> Vec<u8> {
        if self.bit_count > 0 {
            let pad = 8 - self.bit_count;
            let byte = ((self.accumulator << pad) | ((1u32 << pad) - 1)) as u8;
            self.push_byte(byte);
            self.accumulator = 0;
            self.bit_count = 0;
        }
        self.out
    }
}

/// Encode 8-bit samples as a Baseline DCT (SOF0) JPEG stream.
///
/// `data` is interpreted as interleaved samples: one channel when
/// `samples_per_pixel == 1`, or three channels when `samples_per_pixel == 3`.
/// For three channels, `convert_rgb_to_ycbcr` selects ITU-R BT.601 RGB to
/// YCbCr conversion; when `false`, the three input channels are encoded
/// verbatim as JPEG components 1, 2 and 3.
///
/// `quality` follows the IJG/libjpeg 1..=100 scale (values outside the range
/// are clamped). The encoder never panics on malformed arguments; it returns
/// [`TiffCoreError::InvalidGeometry`] or [`TiffCoreError::InvalidArgument`].
pub fn encode_jpeg(
    data: &[u8],
    width: u32,
    height: u32,
    samples_per_pixel: u16,
    bits_per_sample: u16,
    quality: i32,
    convert_rgb_to_ycbcr: bool,
) -> CoreResult<Vec<u8>> {
    if width == 0 || height == 0 {
        return Err(TiffCoreError::InvalidGeometry(
            "jpeg dimensions must be non-zero",
        ));
    }
    if width > u32::from(u16::MAX) || height > u32::from(u16::MAX) {
        return Err(TiffCoreError::InvalidGeometry(
            "jpeg dimensions must fit in 16 bits",
        ));
    }
    if bits_per_sample != 8 {
        return Err(TiffCoreError::InvalidArgument(format!(
            "unsupported bits per sample {bits_per_sample} (only 8-bit samples are supported)"
        )));
    }
    if samples_per_pixel != 1 && samples_per_pixel != 3 {
        return Err(TiffCoreError::InvalidArgument(format!(
            "unsupported samples per pixel {samples_per_pixel} (only 1 or 3 are supported)"
        )));
    }

    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|value| value.checked_mul(samples_per_pixel as usize))
        .ok_or_else(|| {
            TiffCoreError::InvalidArgument("jpeg input buffer length overflows usize".to_string())
        })?;
    if data.len() != expected {
        return Err(TiffCoreError::InvalidArgument(format!(
            "expected {expected} bytes for {width}x{height} with {samples_per_pixel} samples, \
             got {}",
            data.len()
        )));
    }

    let color = samples_per_pixel == 3;
    let luma_quant = scale_quant_table(&LUMA_QUANT, quality);
    let chroma_quant = scale_quant_table(&CHROMA_QUANT, quality);

    let dc_luma = HuffmanTable::from_counts(&DC_LUMA_BITS, &DC_LUMA_VALUES);
    let dc_chroma = HuffmanTable::from_counts(&DC_CHROMA_BITS, &DC_CHROMA_VALUES);
    let ac_luma = HuffmanTable::from_counts(&AC_LUMA_BITS, &AC_LUMA_VALUES);
    let ac_chroma = HuffmanTable::from_counts(&AC_CHROMA_BITS, &AC_CHROMA_VALUES);

    let mut out = Vec::new();
    push_marker(&mut out, 0xD8); // SOI
    push_dqt(&mut out, color, &luma_quant, &chroma_quant);
    push_sof(&mut out, width, height, color);
    push_dht(&mut out, color);
    push_sos(&mut out, color);

    let basis = dct_basis();
    let spp = samples_per_pixel as usize;
    let mcu_cols = width.div_ceil(8);
    let mcu_rows = height.div_ceil(8);
    let mut writer = BitWriter::new();
    let mut predictors = [0i32; 3];

    for mcu_y in 0..mcu_rows {
        for mcu_x in 0..mcu_cols {
            let mut blocks = [[0.0f64; 64]; 3];
            fill_blocks(
                data,
                width,
                height,
                spp,
                convert_rgb_to_ycbcr,
                mcu_x * 8,
                mcu_y * 8,
                &mut blocks,
            );

            for component in 0..spp {
                let (quant, dc_table, ac_table) = if component == 0 {
                    (&luma_quant, &dc_luma, &ac_luma)
                } else {
                    (&chroma_quant, &dc_chroma, &ac_chroma)
                };

                let coefficients = forward_dct(&basis, &blocks[component]);
                let quantized = quantize_zigzag(&coefficients, quant);

                let diff = quantized[0] - predictors[component];
                predictors[component] = quantized[0];
                let dc_category = magnitude_category(diff);
                dc_table.emit(&mut writer, dc_category);
                writer.write_bits(amplitude_bits(diff, dc_category), dc_category);

                let mut run = 0u8;
                for &value in &quantized[1..] {
                    if value == 0 {
                        run += 1;
                        continue;
                    }
                    while run >= 16 {
                        ac_table.emit(&mut writer, 0xF0); // ZRL
                        run -= 16;
                    }
                    let category = magnitude_category(value);
                    ac_table.emit(&mut writer, (run << 4) | category);
                    writer.write_bits(amplitude_bits(value, category), category);
                    run = 0;
                }
                if run > 0 {
                    ac_table.emit(&mut writer, 0x00); // EOB
                }
            }
        }
    }

    out.extend_from_slice(&writer.finish());
    push_marker(&mut out, 0xD9); // EOI
    Ok(out)
}

/// Apply the IJG quality scaling to a quantization table.
fn scale_quant_table(table: &[u8; 64], quality: i32) -> [u8; 64] {
    let q = quality.clamp(1, 100);
    let scale = if q < 50 { 5000 / q } else { 200 - 2 * q };
    let mut scaled = [0u8; 64];
    for (slot, &base) in scaled.iter_mut().zip(table.iter()) {
        let value = (i32::from(base) * scale + 50) / 100;
        *slot = value.clamp(1, 255) as u8;
    }
    scaled
}

/// Build the separable 1D DCT basis `B[u][x] = (C(u)/2) cos((2x+1)uπ/16)`.
fn dct_basis() -> [[f64; 8]; 8] {
    let mut basis = [[0.0f64; 8]; 8];
    for (u, row) in basis.iter_mut().enumerate() {
        let c = if u == 0 {
            std::f64::consts::FRAC_1_SQRT_2
        } else {
            1.0
        };
        for (x, slot) in row.iter_mut().enumerate() {
            let angle = (2.0 * x as f64 + 1.0) * u as f64 * std::f64::consts::PI / 16.0;
            *slot = 0.5 * c * angle.cos();
        }
    }
    basis
}

/// Exact 2D forward DCT of an 8x8 block already centered on zero.
fn forward_dct(basis: &[[f64; 8]; 8], block: &[f64; 64]) -> [f64; 64] {
    let mut temp = [0.0f64; 64];
    for y in 0..8 {
        for u in 0..8 {
            let mut sum = 0.0;
            for x in 0..8 {
                sum += basis[u][x] * block[y * 8 + x];
            }
            temp[u * 8 + y] = sum;
        }
    }

    let mut out = [0.0f64; 64];
    for u in 0..8 {
        for v in 0..8 {
            let mut sum = 0.0;
            for y in 0..8 {
                sum += basis[v][y] * temp[u * 8 + y];
            }
            out[v * 8 + u] = sum;
        }
    }
    out
}

/// Quantize natural-order coefficients and return them in zig-zag order.
fn quantize_zigzag(coefficients: &[f64; 64], quant: &[u8; 64]) -> [i32; 64] {
    let mut out = [0i32; 64];
    for (slot, &natural) in out.iter_mut().zip(ZIGZAG.iter()) {
        let index = natural as usize;
        let value = coefficients[index] / f64::from(quant[index]);
        *slot = value.round() as i32;
    }
    out
}

/// Number of bits needed to represent `value` (JPEG "SSSS" category).
fn magnitude_category(value: i32) -> u8 {
    if value == 0 {
        0
    } else {
        (32 - value.unsigned_abs().leading_zeros()) as u8
    }
}

/// Amplitude bits for a category-`category` coefficient value.
fn amplitude_bits(value: i32, category: u8) -> u32 {
    if value < 0 {
        ((1i64 << category) + i64::from(value) - 1) as u32
    } else {
        value as u32
    }
}

/// Round and clamp a converted sample to `[0, 255]`.
fn clamp_sample(value: f64) -> f64 {
    value.round().clamp(0.0, 255.0)
}

/// Fill one 8x8 block per component for the MCU at `(x0, y0)`, replicating
/// edge samples when the image is not a multiple of 8.
#[allow(clippy::too_many_arguments)]
fn fill_blocks(
    data: &[u8],
    width: u32,
    height: u32,
    spp: usize,
    convert_rgb_to_ycbcr: bool,
    x0: u32,
    y0: u32,
    blocks: &mut [[f64; 64]; 3],
) {
    let width_usize = width as usize;
    let max_x = width - 1;
    let max_y = height - 1;

    for by in 0..8u32 {
        let y = (y0 + by).min(max_y) as usize;
        for bx in 0..8u32 {
            let x = (x0 + bx).min(max_x) as usize;
            let index = (y * width_usize + x) * spp;
            let slot = (by * 8 + bx) as usize;

            if spp == 1 {
                blocks[0][slot] = f64::from(data[index]) - 128.0;
            } else {
                let r = f64::from(data[index]);
                let g = f64::from(data[index + 1]);
                let b = f64::from(data[index + 2]);
                if convert_rgb_to_ycbcr {
                    blocks[0][slot] = clamp_sample(0.299 * r + 0.587 * g + 0.114 * b) - 128.0;
                    blocks[1][slot] =
                        clamp_sample(-0.168_736 * r - 0.331_264 * g + 0.5 * b + 128.0) - 128.0;
                    blocks[2][slot] =
                        clamp_sample(0.5 * r - 0.418_688 * g - 0.081_312 * b + 128.0) - 128.0;
                } else {
                    blocks[0][slot] = r - 128.0;
                    blocks[1][slot] = g - 128.0;
                    blocks[2][slot] = b - 128.0;
                }
            }
        }
    }
}

fn push_u16(out: &mut Vec<u8>, value: u16) {
    out.extend_from_slice(&value.to_be_bytes());
}

fn push_marker(out: &mut Vec<u8>, marker: u8) {
    out.push(0xFF);
    out.push(marker);
}

fn push_segment(out: &mut Vec<u8>, marker: u8, payload: &[u8]) {
    push_marker(out, marker);
    let length = payload.len() + 2;
    debug_assert!(length <= usize::from(u16::MAX));
    push_u16(out, length as u16);
    out.extend_from_slice(payload);
}

fn push_dqt(out: &mut Vec<u8>, color: bool, luma: &[u8; 64], chroma: &[u8; 64]) {
    let table_count = if color { 2 } else { 1 };
    let mut payload = Vec::with_capacity(table_count * 65);
    payload.push(0x00); // Pq = 0 (8-bit), Tq = 0
    for &natural in &ZIGZAG {
        payload.push(luma[natural as usize]);
    }
    if color {
        payload.push(0x01); // Pq = 0, Tq = 1
        for &natural in &ZIGZAG {
            payload.push(chroma[natural as usize]);
        }
    }
    push_segment(out, 0xDB, &payload);
}

fn push_sof(out: &mut Vec<u8>, width: u32, height: u32, color: bool) {
    let component_count = if color { 3 } else { 1 };
    let mut payload = Vec::with_capacity(6 + component_count * 3);
    payload.push(8); // sample precision
    push_u16(&mut payload, height as u16);
    push_u16(&mut payload, width as u16);
    payload.push(component_count as u8);
    payload.extend_from_slice(&[1, 0x11, 0]); // component 1, 1x1, quant table 0
    if color {
        payload.extend_from_slice(&[2, 0x11, 1]); // component 2, 1x1, quant table 1
        payload.extend_from_slice(&[3, 0x11, 1]); // component 3, 1x1, quant table 1
    }
    push_segment(out, 0xC0, &payload);
}

fn push_dht(out: &mut Vec<u8>, color: bool) {
    let table_count = if color { 4 } else { 2 };
    let mut payload = Vec::with_capacity(table_count * 180);
    push_huffman_spec(&mut payload, 0x00, &DC_LUMA_BITS, &DC_LUMA_VALUES);
    push_huffman_spec(&mut payload, 0x10, &AC_LUMA_BITS, &AC_LUMA_VALUES);
    if color {
        push_huffman_spec(&mut payload, 0x01, &DC_CHROMA_BITS, &DC_CHROMA_VALUES);
        push_huffman_spec(&mut payload, 0x11, &AC_CHROMA_BITS, &AC_CHROMA_VALUES);
    }
    push_segment(out, 0xC4, &payload);
}

fn push_huffman_spec(payload: &mut Vec<u8>, table_class_id: u8, counts: &[u8; 16], values: &[u8]) {
    payload.push(table_class_id);
    payload.extend_from_slice(counts);
    payload.extend_from_slice(values);
}

fn push_sos(out: &mut Vec<u8>, color: bool) {
    let component_count = if color { 3 } else { 1 };
    let mut payload = Vec::with_capacity(4 + component_count * 2);
    payload.push(component_count as u8);
    payload.push(1); // component 1
    payload.push(0x00); // DC table 0, AC table 0
    if color {
        payload.push(2);
        payload.push(0x11); // DC table 1, AC table 1
        payload.push(3);
        payload.push(0x11);
    }
    payload.push(0); // Ss
    payload.push(63); // Se
    payload.push(0); // Ah/Al
    push_segment(out, 0xDA, &payload);
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOI: [u8; 2] = [0xFF, 0xD8];
    const EOI: [u8; 2] = [0xFF, 0xD9];

    fn gradient_gray(width: u32, height: u32) -> Vec<u8> {
        let mut data = Vec::with_capacity((width * height) as usize);
        for y in 0..height {
            for x in 0..width {
                let fx = x as f64 * 255.0 / (width.max(2) - 1) as f64;
                let fy = y as f64 * 255.0 / (height.max(2) - 1) as f64;
                data.push(((fx + fy) / 2.0).round() as u8);
            }
        }
        data
    }

    fn checker_gray(width: u32, height: u32) -> Vec<u8> {
        let mut data = Vec::with_capacity((width * height) as usize);
        for y in 0..height {
            for x in 0..width {
                let on = ((x / 3) + (y / 2)) % 2 == 0;
                data.push(if on { 0xFF } else { 0x00 });
            }
        }
        data
    }

    fn all_ff_gray(width: u32, height: u32) -> Vec<u8> {
        vec![0xFF; (width * height) as usize]
    }

    fn gradient_rgb(width: u32, height: u32) -> Vec<u8> {
        let mut data = Vec::with_capacity((width * height * 3) as usize);
        for y in 0..height {
            for x in 0..width {
                let fx = x as f64 * 255.0 / (width.max(2) - 1) as f64;
                let fy = y as f64 * 255.0 / (height.max(2) - 1) as f64;
                data.push(((fx + fy) / 2.0).round() as u8);
                data.push(fx.round() as u8);
                data.push(fy.round() as u8);
            }
        }
        data
    }

    fn expected_ycbcr(rgb: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(rgb.len());
        for chunk in rgb.chunks_exact(3) {
            let r = f64::from(chunk[0]);
            let g = f64::from(chunk[1]);
            let b = f64::from(chunk[2]);
            out.push(clamp_sample(0.299 * r + 0.587 * g + 0.114 * b) as u8);
            out.push(clamp_sample(-0.168_736 * r - 0.331_264 * g + 0.5 * b + 128.0) as u8);
            out.push(clamp_sample(0.5 * r - 0.418_688 * g - 0.081_312 * b + 128.0) as u8);
        }
        out
    }

    fn max_abs_diff(left: &[u8], right: &[u8]) -> u8 {
        assert_eq!(left.len(), right.len());
        left.iter()
            .zip(right.iter())
            .map(|(&a, &b)| a.abs_diff(b))
            .max()
            .unwrap_or(0)
    }

    fn decode_tiff(bytes: &[u8]) -> Vec<u8> {
        let mut decoder = tiff::decoder::Decoder::new(std::io::Cursor::new(bytes))
            .expect("TIFF decoder should open synthetic file");
        match decoder.read_image().expect("TIFF image should decode") {
            tiff::decoder::DecodingResult::U8(data) => data,
            other => panic!("unexpected decoding result: {other:?}"),
        }
    }

    /// Build a minimal single-strip classic TIFF around a JPEG payload.
    fn build_tiff(width: u32, height: u32, samples: u16, photometric: u16, jpeg: &[u8]) -> Vec<u8> {
        let has_subsampling = photometric == 6;
        let entry_count: u32 = if has_subsampling { 11 } else { 10 };
        let ifd_size = 2 + 12 * entry_count + 4;
        let extra_offset = 8 + ifd_size;
        let bits_offset = extra_offset;
        let extra_len = if samples == 3 { 6 } else { 0 };
        let jpeg_offset = extra_offset + extra_len;

        let mut entries: Vec<(u16, u16, u32, u32)> = Vec::new();
        let short = 3u16;
        let long = 4u16;
        // ImageWidth
        entries.push((256, long, 1, width));
        // ImageLength
        entries.push((257, long, 1, height));
        // BitsPerSample
        entries.push((
            258,
            short,
            u32::from(samples),
            if samples == 3 { bits_offset } else { 8 },
        ));
        // Compression = JPEG (7)
        entries.push((259, short, 1, 7));
        // PhotometricInterpretation
        entries.push((262, short, 1, u32::from(photometric)));
        // StripOffsets
        entries.push((273, long, 1, jpeg_offset));
        // SamplesPerPixel
        entries.push((277, short, 1, u32::from(samples)));
        // RowsPerStrip
        entries.push((278, long, 1, height));
        // StripByteCounts
        entries.push((279, long, 1, jpeg.len() as u32));
        // PlanarConfiguration = chunky
        entries.push((284, short, 1, 1));
        if has_subsampling {
            // YCbCrSubSampling = [1, 1]
            entries.push((530, short, 2, 1 | (1 << 16)));
        }

        let mut out = Vec::with_capacity(jpeg_offset as usize + jpeg.len());
        out.extend_from_slice(b"II");
        out.extend_from_slice(&42u16.to_le_bytes());
        out.extend_from_slice(&8u32.to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        for (tag, typ, count, value) in entries {
            out.extend_from_slice(&tag.to_le_bytes());
            out.extend_from_slice(&typ.to_le_bytes());
            out.extend_from_slice(&count.to_le_bytes());
            out.extend_from_slice(&value.to_le_bytes());
        }
        out.extend_from_slice(&0u32.to_le_bytes());
        if samples == 3 {
            for _ in 0..3 {
                out.extend_from_slice(&8u16.to_le_bytes());
            }
        }
        assert_eq!(out.len(), jpeg_offset as usize);
        out.extend_from_slice(jpeg);
        out
    }

    /// Walk the marker structure and assert the required segments exist.
    fn assert_markers(jpeg: &[u8]) {
        assert!(jpeg.len() > 4);
        assert_eq!(&jpeg[..2], &SOI);
        assert_eq!(&jpeg[jpeg.len() - 2..], &EOI);

        let mut seen_dqt = false;
        let mut seen_sof = false;
        let mut seen_dht = false;
        let mut seen_sos = false;
        let mut index = 2usize;
        loop {
            assert!(index + 4 <= jpeg.len(), "truncated JPEG marker list");
            assert_eq!(jpeg[index], 0xFF, "expected marker prefix at {index}");
            let marker = jpeg[index + 1];
            if marker == 0xD9 {
                break;
            }
            let length = u16::from_be_bytes([jpeg[index + 2], jpeg[index + 3]]) as usize;
            match marker {
                0xDB => seen_dqt = true,
                0xC0 => seen_sof = true,
                0xC4 => seen_dht = true,
                0xDA => {
                    seen_sos = true;
                    break;
                }
                _ => {}
            }
            index += 2 + length;
        }
        assert!(seen_dqt, "missing DQT");
        assert!(seen_sof, "missing SOF0");
        assert!(seen_dht, "missing DHT");
        assert!(seen_sos, "missing SOS");
    }

    /// Assert every `0xFF` in the entropy-coded segment is byte-stuffed.
    fn assert_entropy_stuffing(jpeg: &[u8]) {
        let mut index = 2usize;
        let start;
        loop {
            let marker = jpeg[index + 1];
            let length = u16::from_be_bytes([jpeg[index + 2], jpeg[index + 3]]) as usize;
            if marker == 0xDA {
                start = index + 2 + length;
                break;
            }
            index += 2 + length;
        }
        let end = jpeg.len() - 2;
        assert!(start <= end);
        for position in start..end {
            if jpeg[position] == 0xFF {
                assert_eq!(
                    jpeg[position + 1],
                    0x00,
                    "unescaped 0xFF in entropy data at {position}"
                );
            }
        }
    }

    #[test]
    fn rejects_zero_dimensions() {
        for (width, height) in [(0, 4), (4, 0), (0, 0)] {
            match encode_jpeg(&[], width, height, 1, 8, 75, false) {
                Err(TiffCoreError::InvalidGeometry(message)) => {
                    assert!(message.contains("non-zero"));
                }
                other => panic!("expected InvalidGeometry, got {other:?}"),
            }
        }
    }

    #[test]
    fn rejects_unsupported_sample_layouts() {
        let gray = [0u8; 16];
        assert!(matches!(
            encode_jpeg(&gray, 4, 4, 1, 16, 75, false),
            Err(TiffCoreError::InvalidArgument(_))
        ));
        assert!(matches!(
            encode_jpeg(&gray, 4, 4, 2, 8, 75, false),
            Err(TiffCoreError::InvalidArgument(_))
        ));
        assert!(matches!(
            encode_jpeg(&gray, 4, 4, 4, 8, 75, false),
            Err(TiffCoreError::InvalidArgument(_))
        ));
    }

    #[test]
    fn rejects_wrong_buffer_length() {
        let data = [0u8; 15];
        assert!(matches!(
            encode_jpeg(&data, 4, 4, 1, 8, 75, false),
            Err(TiffCoreError::InvalidArgument(_))
        ));
        let data = [0u8; 47];
        assert!(matches!(
            encode_jpeg(&data, 4, 4, 3, 8, 75, true),
            Err(TiffCoreError::InvalidArgument(_))
        ));
    }

    #[test]
    fn grayscale_roundtrip_quality_90() {
        for (width, height) in [(17u32, 13u32), (64, 48), (1, 1), (8, 8)] {
            let source = gradient_gray(width, height);
            let jpeg = encode_jpeg(&source, width, height, 1, 8, 90, false)
                .expect("grayscale encoding should succeed");
            assert_markers(&jpeg);
            assert_entropy_stuffing(&jpeg);

            let tiff = build_tiff(width, height, 1, 1, &jpeg);
            let decoded = decode_tiff(&tiff);
            assert_eq!(decoded.len(), source.len());
            let diff = max_abs_diff(&source, &decoded);
            assert!(
                diff <= 10,
                "grayscale {width}x{height} max diff {diff} exceeds 10"
            );
        }
    }

    #[test]
    fn gray_markers_and_stuffing_across_qualities() {
        for (width, height) in [(17u32, 13u32), (64, 48)] {
            let patterns = [
                gradient_gray(width, height),
                checker_gray(width, height),
                all_ff_gray(width, height),
            ];
            for quality in [20, 75, 95] {
                for source in &patterns {
                    let jpeg = encode_jpeg(source, width, height, 1, 8, quality, false)
                        .expect("encoding should succeed");
                    assert_markers(&jpeg);
                    assert_entropy_stuffing(&jpeg);

                    let tiff = build_tiff(width, height, 1, 1, &jpeg);
                    let decoded = decode_tiff(&tiff);
                    assert_eq!(decoded.len(), source.len());
                }
            }
        }
    }

    #[test]
    fn rgb_verbatim_roundtrip() {
        for (width, height) in [(17u32, 13u32), (64, 48)] {
            let source = gradient_rgb(width, height);
            let jpeg = encode_jpeg(&source, width, height, 3, 8, 90, false)
                .expect("RGB encoding should succeed");
            assert_markers(&jpeg);
            assert_entropy_stuffing(&jpeg);

            let tiff = build_tiff(width, height, 3, 2, &jpeg);
            let decoded = decode_tiff(&tiff);
            assert_eq!(decoded.len(), source.len());
            let diff = max_abs_diff(&source, &decoded);
            assert!(
                diff <= 10,
                "verbatim RGB {width}x{height} max diff {diff} exceeds 10"
            );
        }
    }

    #[test]
    fn rgb_to_ycbcr_roundtrip() {
        for (width, height) in [(17u32, 13u32), (64, 48)] {
            let rgb = gradient_rgb(width, height);
            let jpeg = encode_jpeg(&rgb, width, height, 3, 8, 90, true)
                .expect("YCbCr encoding should succeed");
            assert_markers(&jpeg);
            assert_entropy_stuffing(&jpeg);

            let expected = expected_ycbcr(&rgb);
            let tiff = build_tiff(width, height, 3, 6, &jpeg);
            let decoded = decode_tiff(&tiff);
            assert_eq!(decoded.len(), expected.len());
            let diff = max_abs_diff(&expected, &decoded);
            assert!(
                diff <= 10,
                "YCbCr {width}x{height} max diff {diff} exceeds 10"
            );
        }
    }

    #[test]
    fn quality_is_clamped() {
        let source = gradient_gray(16, 16);
        let low = encode_jpeg(&source, 16, 16, 1, 8, -100, false)
            .expect("clamped low quality should encode");
        let low_reference =
            encode_jpeg(&source, 16, 16, 1, 8, 1, false).expect("quality 1 should encode");
        let high = encode_jpeg(&source, 16, 16, 1, 8, 500, false)
            .expect("clamped high quality should encode");
        let high_reference =
            encode_jpeg(&source, 16, 16, 1, 8, 100, false).expect("quality 100 should encode");
        assert_eq!(low, low_reference);
        assert_eq!(high, high_reference);
    }
}

//! Additional TIFF compression codecs: NeXT (`32766`), PixarLog (`32909`),
//! LZMA2 (`34925`), and LERC (`34887`).

use std::io::Read;

use crate::error::{CoreResult, TiffCoreError};

// ---------------------------------------------------------------------------
// NeXT 2-bit RLE (Compression = 32766)
// ---------------------------------------------------------------------------

const NEXT_LITERAL_ROW: u8 = 0x00;
const NEXT_LITERAL_SPAN: u8 = 0x40;

fn next_set_pixel(row: &mut [u8], npixels: &mut u32, op_off: &mut usize, grey: u8) {
    let shift = 6 - ((*npixels & 3) * 2);
    let idx = *npixels as usize / 4;
    if idx < row.len() {
        if (*npixels & 3) == 0 {
            row[idx] = (grey & 0x3) << 6;
        } else {
            row[idx] |= (grey & 0x3) << shift;
        }
        if (*npixels & 3) == 3 {
            *op_off += 1;
        }
    }
    *npixels += 1;
}

/// Decode a TIFF `Compression = 32766` (`NeXT`) 2-bit scanline chunk.
pub fn decode_next(data: &[u8], width: u32, height: u32, bps: u16) -> CoreResult<Vec<u8>> {
    if bps != 2 {
        return Err(TiffCoreError::InvalidArgument(format!(
            "NeXT: unsupported BitsPerSample = {bps} (expected 2)"
        )));
    }
    if width == 0 || height == 0 {
        return Err(TiffCoreError::InvalidGeometry(
            "NeXT: image dimensions must be non-zero",
        ));
    }
    let scanline = width.div_ceil(4) as usize;
    let total = scanline
        .checked_mul(height as usize)
        .ok_or(TiffCoreError::InvalidGeometry("NeXT: buffer size overflow"))?;
    let mut out = vec![0xffu8; total];
    let mut pos = 0usize;

    for row in out.chunks_exact_mut(scanline) {
        if pos >= data.len() {
            break;
        }
        let code = data[pos];
        pos += 1;
        match code {
            NEXT_LITERAL_ROW => {
                if data.len() - pos < scanline {
                    return Err(TiffCoreError::Decode(
                        "NeXT: truncated literal row".to_string(),
                    ));
                }
                row.copy_from_slice(&data[pos..pos + scanline]);
                pos += scanline;
            }
            NEXT_LITERAL_SPAN => {
                if data.len() - pos < 4 {
                    return Err(TiffCoreError::Decode(
                        "NeXT: truncated literal span header".to_string(),
                    ));
                }
                let off = (usize::from(data[pos]) << 8) | usize::from(data[pos + 1]);
                let span = (usize::from(data[pos + 2]) << 8) | usize::from(data[pos + 3]);
                pos += 4;
                if data.len() - pos < span || off.saturating_add(span) > scanline {
                    return Err(TiffCoreError::Decode(
                        "NeXT: literal span out of bounds".to_string(),
                    ));
                }
                row[off..off + span].copy_from_slice(&data[pos..pos + span]);
                pos += span;
            }
            first => {
                let mut cur = first;
                let mut npixels = 0u32;
                let mut op_off = 0usize;
                loop {
                    let grey = (cur >> 6) & 0x3;
                    let count = usize::from(cur & 0x3f);
                    for _ in 0..count {
                        if npixels >= width || op_off >= scanline {
                            break;
                        }
                        next_set_pixel(row, &mut npixels, &mut op_off, grey);
                    }
                    if npixels >= width {
                        break;
                    }
                    if op_off >= scanline {
                        return Err(TiffCoreError::Decode(
                            "NeXT: scanline overrun in run mode".to_string(),
                        ));
                    }
                    if pos >= data.len() {
                        return Err(TiffCoreError::Decode(
                            "NeXT: truncated run-length stream".to_string(),
                        ));
                    }
                    cur = data[pos];
                    pos += 1;
                }
            }
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// ---------------------------------------------------------------------------

/// Encode 2-bit pixels into a TIFF `Compression = 32766` (`NeXT`) chunk (`LITERALROW` mode).
pub fn encode_next(raw: &[u8], width: u32, height: u32, bps: u16) -> CoreResult<Vec<u8>> {
    if bps != 2 {
        return Err(TiffCoreError::InvalidArgument(format!(
            "encode_next: unsupported BitsPerSample = {bps} (expected 2)"
        )));
    }
    if width == 0 || height == 0 {
        return Err(TiffCoreError::InvalidGeometry(
            "encode_next: image dimensions must be non-zero",
        ));
    }
    let scanline = width.div_ceil(4) as usize;
    let total = scanline
        .checked_mul(height as usize)
        .ok_or(TiffCoreError::InvalidGeometry("encode_next: buffer size overflow"))?;
    if raw.len() != total {
        return Err(TiffCoreError::InvalidArgument(format!(
            "encode_next: raw length {} does not match {total}",
            raw.len()
        )));
    }
    let mut out = Vec::with_capacity((scanline + 1) * (height as usize));
    for row in raw.chunks_exact(scanline) {
        out.push(NEXT_LITERAL_ROW);
        out.extend_from_slice(row);
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// PixarLog (Compression = 32909)
// ---------------------------------------------------------------------------

const PIXAR_TSIZE: usize = 2048;
const PIXAR_TSIZE_P1: usize = 2049;
const PIXAR_ONE: f64 = 1250.0;
const PIXAR_RATIO: f64 = 1.004;
const PIXAR_CODE_MASK: u16 = 0x7ff;

struct PixarTables {
    to_linear_f: Vec<f32>,
    to_linear_16: Vec<u16>,
    to_linear_8: Vec<u8>,
    from_lt2: Vec<u16>,
    from_14: Vec<u16>,
    from_8: Vec<u16>,
    flt_size: f32,
}

impl PixarTables {
    fn build() -> Self {
        let c0 = PIXAR_RATIO.ln();
        let nlin = (1.0 / c0) as usize;
        let c = 1.0 / (nlin as f64);
        let b = (-c * PIXAR_ONE).exp();
        let linstep = b * c * 1.0_f64.exp();
        let lt2size = (2.0 / linstep) as usize + 1;

        let mut to_linear_f = Vec::with_capacity(PIXAR_TSIZE_P1);
        for i in 0..nlin {
            to_linear_f.push((i as f64 * linstep) as f32);
        }
        for i in nlin..PIXAR_TSIZE {
            to_linear_f.push((b * (c * (i as f64)).exp()) as f32);
        }
        let last = to_linear_f[2047];
        to_linear_f.push(last);

        let mut to_linear_16 = Vec::with_capacity(PIXAR_TSIZE_P1);
        let mut to_linear_8 = Vec::with_capacity(PIXAR_TSIZE_P1);
        for &val in &to_linear_f {
            let v16 = f64::from(val) * 65535.0 + 0.5;
            to_linear_16.push(if v16 > 65535.0 { 65535 } else { v16 as u16 });
            let v8 = f64::from(val) * 255.0 + 0.5;
            to_linear_8.push(if v8 > 255.0 { 255 } else { v8 as u8 });
        }

        let mut from_lt2 = vec![0u16; lt2size];
        let mut j = 0usize;
        for (i, slot) in from_lt2.iter_mut().enumerate() {
            let x = (i as f64) * linstep;
            if j + 1 < PIXAR_TSIZE && x * x > f64::from(to_linear_f[j]) * f64::from(to_linear_f[j + 1]) {
                j += 1;
            }
            *slot = j as u16;
        }

        let mut from_14 = vec![0u16; 16384];
        j = 0;
        for (i, slot) in from_14.iter_mut().enumerate() {
            let x = (i as f64) / 16383.0;
            while j + 1 < PIXAR_TSIZE && x * x > f64::from(to_linear_f[j]) * f64::from(to_linear_f[j + 1]) {
                j += 1;
            }
            *slot = j as u16;
        }

        let mut from_8 = vec![0u16; 256];
        j = 0;
        for (i, slot) in from_8.iter_mut().enumerate() {
            let x = (i as f64) / 255.0;
            while j + 1 < PIXAR_TSIZE && x * x > f64::from(to_linear_f[j]) * f64::from(to_linear_f[j + 1]) {
                j += 1;
            }
            *slot = j as u16;
        }

        Self {
            to_linear_f,
            to_linear_16,
            to_linear_8,
            from_lt2,
            from_14,
            from_8,
            flt_size: (lt2size / 2) as f32,
        }
    }

    fn clamp_f32(&self, v: f32) -> u16 {
        if v <= 0.0 || v.is_nan() {
            return 0;
        }
        let log_k1 = (PIXAR_TSIZE as f64 - 1.0) / 100.0; // exact fallback when >= 2.0
        let _ = log_k1;
        if v >= 2.0 {
            let c0 = PIXAR_RATIO.ln();
            let nlin = (1.0 / c0) as usize;
            let c = 1.0 / (nlin as f64);
            let k1 = 1.0 / c;
            let k2 = 1.0 / (-c * PIXAR_ONE).exp();
            let t = k1 * (f64::from(v) * k2).ln() + 0.5;
            if t >= 2047.0 {
                2047
            } else if t <= 0.0 {
                0
            } else {
                t as u16
            }
        } else {
            let idx = (v * self.flt_size) as usize;
            self.from_lt2[idx.min(self.from_lt2.len() - 1)]
        }
    }
}

fn read_u16_tokens(inflated: &[u8], big_endian: bool) -> Vec<u16> {
    inflated
        .chunks_exact(2)
        .map(|b| {
            if big_endian {
                u16::from_be_bytes([b[0], b[1]])
            } else {
                u16::from_le_bytes([b[0], b[1]])
            }
        })
        .collect()
}

/// Decode a TIFF `Compression = 32909` (`PixarLog`) chunk into host-endian samples.
pub fn decode_pixarlog(
    data: &[u8],
    width: u32,
    height: u32,
    spp: u16,
    bps: u16,
    sample_format: u16,
    big_endian: bool,
) -> CoreResult<Vec<u8>> {
    let stride = spp.max(1) as usize;
    let llen = (width as usize)
        .checked_mul(stride)
        .ok_or(TiffCoreError::InvalidGeometry("PixarLog: line sample overflow"))?;
    let nsamples = llen
        .checked_mul(height as usize)
        .ok_or(TiffCoreError::InvalidGeometry("PixarLog: pixel sample overflow"))?;
    let need_zlib_bytes = nsamples
        .checked_mul(2)
        .ok_or(TiffCoreError::InvalidGeometry("PixarLog: zlib byte overflow"))?;

    let mut dec = flate2::read::ZlibDecoder::new(data);
    let mut inflated = Vec::with_capacity(need_zlib_bytes);
    (&mut dec)
        .take((need_zlib_bytes + 1) as u64)
        .read_to_end(&mut inflated)
        .map_err(|e| TiffCoreError::Decode(format!("PixarLog inflate failed: {e}")))?;
    if inflated.len() < need_zlib_bytes {
        return Err(TiffCoreError::Decode(format!(
            "PixarLog: truncated zlib stream (got {}, need {need_zlib_bytes})",
            inflated.len()
        )));
    }
    let mut tokens = read_u16_tokens(&inflated[..need_zlib_bytes], big_endian);
    let tables = PixarTables::build();

    let elem_bytes = match (bps, sample_format) {
        (8, _) => 1usize,
        (16, _) => 2usize,
        (32, 3) => 4usize,
        _ => {
            return Err(TiffCoreError::InvalidArgument(format!(
                "PixarLog: unsupported bps={bps} sample_format={sample_format}"
            )));
        }
    };
    let mut out = Vec::with_capacity(nsamples * elem_bytes);
    for row_tok in tokens.chunks_exact_mut(llen) {
        for j in 0..stride {
            if j < row_tok.len() {
                row_tok[j] &= PIXAR_CODE_MASK;
            }
        }
        for i in stride..row_tok.len() {
            row_tok[i] = row_tok[i].wrapping_add(row_tok[i - stride]) & PIXAR_CODE_MASK;
        }
        for &tok in row_tok.iter() {
            let idx = (tok & PIXAR_CODE_MASK) as usize;
            match (bps, sample_format) {
                (8, _) => out.push(tables.to_linear_8[idx]),
                (16, _) => out.extend_from_slice(&tables.to_linear_16[idx].to_ne_bytes()),
                (32, 3) => out.extend_from_slice(&tables.to_linear_f[idx].to_ne_bytes()),
                _ => unreachable!(),
            }
        }
    }
    Ok(out)
}

/// Encode host-endian pixel samples as TIFF `Compression = 32909` (`PixarLog`).
pub fn encode_pixarlog(
    raw: &[u8],
    width: u32,
    height: u32,
    spp: u16,
    bps: u16,
    sample_format: u16,
    big_endian: bool,
    quality: i32,
) -> CoreResult<Vec<u8>> {
    use std::io::Write;
    let stride = spp.max(1) as usize;
    let llen = (width as usize)
        .checked_mul(stride)
        .ok_or(TiffCoreError::InvalidGeometry("PixarLog: line sample overflow"))?;
    let nsamples = llen
        .checked_mul(height as usize)
        .ok_or(TiffCoreError::InvalidGeometry("PixarLog: pixel sample overflow"))?;
    let elem_bytes = match (bps, sample_format) {
        (8, _) => 1usize,
        (16, _) => 2usize,
        (32, 3) => 4usize,
        _ => {
            return Err(TiffCoreError::InvalidArgument(format!(
                "PixarLog: unsupported bps={bps} sample_format={sample_format}"
            )));
        }
    };
    let expected = nsamples
        .checked_mul(elem_bytes)
        .ok_or(TiffCoreError::InvalidGeometry("PixarLog: raw size overflow"))?;
    if raw.len() != expected {
        return Err(TiffCoreError::InvalidArgument(format!(
            "PixarLog: raw length {} does not match {expected}",
            raw.len()
        )));
    }

    let tables = PixarTables::build();
    let mut token_bytes = Vec::with_capacity(nsamples * 2);
    let mut row_vals = vec![0u16; llen];

    for row in raw.chunks_exact(llen * elem_bytes) {
        for (i, chunk) in row.chunks_exact(elem_bytes).enumerate() {
            row_vals[i] = match (bps, sample_format) {
                (8, _) => tables.from_8[usize::from(chunk[0])],
                (16, _) => {
                    let v = u16::from_ne_bytes([chunk[0], chunk[1]]);
                    tables.from_14[usize::from(v >> 2)]
                }
                (32, 3) => {
                    let v = f32::from_ne_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
                    tables.clamp_f32(v)
                }
                _ => unreachable!(),
            };
        }
        for i in 0..llen {
            let tok = if i < stride {
                row_vals[i] & PIXAR_CODE_MASK
            } else {
                row_vals[i].wrapping_sub(row_vals[i - stride]) & PIXAR_CODE_MASK
            };
            let bytes = if big_endian { tok.to_be_bytes() } else { tok.to_le_bytes() };
            token_bytes.extend_from_slice(&bytes);
        }
    }

    let level = flate2::Compression::new(quality.clamp(1, 9) as u32);
    let mut enc = flate2::write::ZlibEncoder::new(Vec::new(), level);
    enc.write_all(&token_bytes)
        .map_err(|e| TiffCoreError::Decode(format!("PixarLog deflate failed: {e}")))?;
    enc.finish()
        .map_err(|e| TiffCoreError::Decode(format!("PixarLog finish failed: {e}")))
}

// ---------------------------------------------------------------------------
// LZMA2 / XZ (Compression = 34925)
// ---------------------------------------------------------------------------

/// Decode an XZ-framed LZMA2 stream (`Compression = 34925`).
pub fn decode_lzma(data: &[u8], expected: usize) -> CoreResult<Vec<u8>> {
    let mut reader = lzma_rust2::XzReader::new(data, false);
    let mut out = Vec::with_capacity(expected.min(16 * 1024 * 1024));
    (&mut reader)
        .take((expected.saturating_add(1)) as u64)
        .read_to_end(&mut out)
        .map_err(|e| TiffCoreError::Decode(format!("LZMA2 decode failed: {e}")))?;
    Ok(out)
}

/// Encode raw bytes into an XZ-framed LZMA2 stream (`Compression = 34925`).
pub fn encode_lzma(raw: &[u8], preset: i32) -> CoreResult<Vec<u8>> {
    use std::io::Write;
    let level = preset.clamp(0, 9) as u32;
    let mut opts = lzma_rust2::XzOptions::with_preset(level);
    opts.check_type = lzma_rust2::CheckType::Crc64;
    let mut writer = lzma_rust2::XzWriter::new(Vec::new(), opts)
        .map_err(|e| TiffCoreError::Decode(format!("LZMA2 writer init failed: {e}")))?;
    writer
        .write_all(raw)
        .map_err(|e| TiffCoreError::Decode(format!("LZMA2 encode failed: {e}")))?;
    writer
        .finish()
        .map_err(|e| TiffCoreError::Decode(format!("LZMA2 finish failed: {e}")))
}

// ---------------------------------------------------------------------------
// LERC (Compression = 34887)
// ---------------------------------------------------------------------------

fn unwrap_lerc_outer(raw: &[u8], add_comp: u32, max_uncompressed: usize) -> CoreResult<Vec<u8>> {
    match add_comp {
        0 => Ok(raw.to_vec()),
        1 => {
            let mut dec = flate2::read::ZlibDecoder::new(raw);
            let mut out = Vec::new();
            (&mut dec)
                .take((max_uncompressed.saturating_add(4096)) as u64)
                .read_to_end(&mut out)
                .map_err(|e| TiffCoreError::Decode(format!("LERC deflate decode failed: {e}")))?;
            Ok(out)
        }
        2 => {
            let mut dec = zstd::stream::read::Decoder::new(raw)
                .map_err(|e| TiffCoreError::Decode(format!("LERC zstd init failed: {e}")))?;
            let mut out = Vec::new();
            (&mut dec)
                .take((max_uncompressed.saturating_add(4096)) as u64)
                .read_to_end(&mut out)
                .map_err(|e| TiffCoreError::Decode(format!("LERC zstd decode failed: {e}")))?;
            Ok(out)
        }
        other => Err(TiffCoreError::InvalidArgument(format!(
            "LERC: unsupported additional compression {other}"
        ))),
    }
}

fn wrap_lerc_outer(blob: Vec<u8>, add_comp: u32, zip_quality: i32, zstd_level: i32) -> CoreResult<Vec<u8>> {
    use std::io::Write;
    match add_comp {
        0 => Ok(blob),
        1 => {
            let lvl = flate2::Compression::new(zip_quality.clamp(1, 9) as u32);
            let mut enc = flate2::write::ZlibEncoder::new(Vec::new(), lvl);
            enc.write_all(&blob)
                .map_err(|e| TiffCoreError::Decode(format!("LERC deflate encode failed: {e}")))?;
            enc.finish()
                .map_err(|e| TiffCoreError::Decode(format!("LERC deflate finish failed: {e}")))
        }
        2 => zstd::stream::encode_all(blob.as_slice(), zstd_level.clamp(1, 22))
            .map_err(|e| TiffCoreError::Decode(format!("LERC zstd encode failed: {e}"))),
        other => Err(TiffCoreError::InvalidArgument(format!(
            "LERC: unsupported additional compression {other}"
        ))),
    }
}

fn push_sample_ne(data: &lerc_core::PixelData, idx: usize, masked_out: bool, out: &mut Vec<u8>) {
    use lerc_core::PixelData as P;
    match data {
        P::I8(v) => out.push(v[idx] as u8),
        P::U8(v) => out.push(v[idx]),
        P::I16(v) => out.extend_from_slice(&v[idx].to_ne_bytes()),
        P::U16(v) => out.extend_from_slice(&v[idx].to_ne_bytes()),
        P::I32(v) => out.extend_from_slice(&v[idx].to_ne_bytes()),
        P::U32(v) => out.extend_from_slice(&v[idx].to_ne_bytes()),
        P::F32(v) => {
            let val = if masked_out { f32::NAN } else { v[idx] };
            out.extend_from_slice(&val.to_ne_bytes());
        }
        P::F64(v) => {
            let val = if masked_out { f64::NAN } else { v[idx] };
            out.extend_from_slice(&val.to_ne_bytes());
        }
    }
}

/// Decode a TIFF `Compression = 34887` (`LERC`) chunk into host-endian interleaved bytes.
pub fn decode_lerc(
    raw: &[u8],
    width: u32,
    height: u32,
    spp: u16,
    add_comp: u32,
    expected_bytes: usize,
) -> CoreResult<Vec<u8>> {
    let payload = unwrap_lerc_outer(raw, add_comp, expected_bytes.max(65536))?;
    let decoded = lerc_reader::decode_band_set(&payload)
        .map_err(|e| TiffCoreError::Decode(format!("LERC decode failed: {e}")))?;
    let bands = decoded.bands();
    let infos = decoded.info().bands();
    let masks = decoded.band_masks();
    if bands.is_empty() || infos.len() != bands.len() || masks.len() != bands.len() {
        return Err(TiffCoreError::Decode("LERC: invalid decoded band set".to_string()));
    }
    let first = &infos[0];
    if first.width != width || first.height != height {
        return Err(TiffCoreError::Decode(format!(
            "LERC: dimension mismatch got {}x{}, expected {width}x{height}",
            first.width, first.height
        )));
    }
    let npixels = (width as usize)
        .checked_mul(height as usize)
        .ok_or(TiffCoreError::InvalidGeometry("LERC: pixel count overflow"))?;
    for (b_idx, band) in bands.iter().enumerate() {
        let binfo = &infos[b_idx];
        if binfo.width != width || binfo.height != height {
            return Err(TiffCoreError::Decode(
                "LERC: mismatched band dimensions".to_string(),
            ));
        }
        let need_vals = npixels
            .checked_mul(binfo.depth as usize)
            .ok_or(TiffCoreError::InvalidGeometry("LERC: band sample overflow"))?;
        let actual_vals = match band {
            lerc_core::PixelData::I8(v) => v.len(),
            lerc_core::PixelData::U8(v) => v.len(),
            lerc_core::PixelData::I16(v) => v.len(),
            lerc_core::PixelData::U16(v) => v.len(),
            lerc_core::PixelData::I32(v) => v.len(),
            lerc_core::PixelData::U32(v) => v.len(),
            lerc_core::PixelData::F32(v) => v.len(),
            lerc_core::PixelData::F64(v) => v.len(),
        };
        if actual_vals < need_vals || masks[b_idx].as_ref().is_some_and(|m| m.len() < npixels) {
            return Err(TiffCoreError::Decode("LERC: truncated band or mask buffer".to_string()));
        }
    }
    let mut out = Vec::with_capacity(expected_bytes);

    if bands.len() == 1 {
        let depth = first.depth as usize;
        let mask_opt = masks[0].as_deref();
        for p in 0..npixels {
            let invalid = mask_opt.is_some_and(|m| m[p] == 0);
            for d in 0..depth {
                push_sample_ne(&bands[0], p * depth + d, invalid, &mut out);
            }
            if usize::from(spp) == depth + 1 {
                out.push(if invalid { 0 } else { 255 });
            }
        }
    } else {
        for p in 0..npixels {
            for (b_idx, band) in bands.iter().enumerate() {
                let depth = infos[b_idx].depth as usize;
                let invalid = masks[b_idx].as_deref().is_some_and(|m| m[p] == 0);
                for d in 0..depth {
                    push_sample_ne(band, p * depth + d, invalid, &mut out);
                }
            }
        }
    }
    Ok(out)
}

fn encode_lerc_typed<T: lerc_core::Sample>(
    width: u32,
    height: u32,
    spp: u16,
    samples: &[T],
    mask: Option<&[u8]>,
    opts: lerc_writer::EncodeOptions,
) -> CoreResult<Vec<u8>> {
    let view = lerc_core::RasterView::new(width, height, u32::from(spp), samples)
        .map_err(|e| TiffCoreError::InvalidArgument(format!("LERC RasterView failed: {e}")))?;
    let mask_view = mask
        .map(|m| lerc_core::MaskView::new(width, height, m))
        .transpose()
        .map_err(|e| TiffCoreError::InvalidArgument(format!("LERC MaskView failed: {e}")))?;
    lerc_writer::encode(view, mask_view, opts)
        .map_err(|e| TiffCoreError::Decode(format!("LERC encode failed: {e}")))
}

fn read_typed_vec<T: Copy>(
    raw: &[u8],
    size: usize,
    conv: impl Fn(&[u8]) -> T,
) -> Vec<T> {
    raw.chunks_exact(size).map(conv).collect()
}

/// Encode host-endian interleaved samples as TIFF `Compression = 34887` (`LERC`).
#[allow(clippy::too_many_arguments)]
pub fn encode_lerc(
    raw: &[u8],
    width: u32,
    height: u32,
    spp: u16,
    bps: u16,
    sample_format: u16,
    max_z_error: f64,
    add_comp: u32,
    zip_quality: i32,
    zstd_level: i32,
) -> CoreResult<Vec<u8>> {
    let depth = spp.max(1);
    let nsamples = (width as usize)
        .checked_mul(height as usize)
        .and_then(|p| p.checked_mul(usize::from(depth)))
        .ok_or(TiffCoreError::InvalidGeometry("LERC: sample count overflow"))?;
    let expected = nsamples
        .checked_mul(usize::from(bps / 8))
        .ok_or(TiffCoreError::InvalidGeometry("LERC: byte size overflow"))?;
    if raw.len() != expected {
        return Err(TiffCoreError::InvalidArgument(format!(
            "LERC: raw length {} does not match {expected}",
            raw.len()
        )));
    }
    let opts = lerc_writer::EncodeOptions::new()
        .with_max_z_error(max_z_error)
        .with_profile(lerc_writer::EncoderProfile::Gdal);

    let blob = match (bps, sample_format) {
        (8, 2) => {
            let v = read_typed_vec(raw, 1, |b| b[0] as i8);
            encode_lerc_typed(width, height, depth, &v, None, opts)?
        }
        (8, _) => encode_lerc_typed(width, height, depth, raw, None, opts)?,
        (16, 2) => {
            let v = read_typed_vec(raw, 2, |b| i16::from_ne_bytes([b[0], b[1]]));
            encode_lerc_typed(width, height, depth, &v, None, opts)?
        }
        (16, _) => {
            let v = read_typed_vec(raw, 2, |b| u16::from_ne_bytes([b[0], b[1]]));
            encode_lerc_typed(width, height, depth, &v, None, opts)?
        }
        (32, 2) => {
            let v = read_typed_vec(raw, 4, |b| i32::from_ne_bytes([b[0], b[1], b[2], b[3]]));
            encode_lerc_typed(width, height, depth, &v, None, opts)?
        }
        (32, 3) => {
            let v = read_typed_vec(raw, 4, |b| f32::from_ne_bytes([b[0], b[1], b[2], b[3]]));
            let npix = (width as usize) * (height as usize);
            let mut mask = vec![1u8; npix];
            let mut has_nan = false;
            for (p, m) in mask.iter_mut().enumerate() {
                if v[p * usize::from(depth)..(p + 1) * usize::from(depth)]
                    .iter()
                    .any(|x| x.is_nan())
                {
                    *m = 0;
                    has_nan = true;
                }
            }
            encode_lerc_typed(width, height, depth, &v, has_nan.then_some(mask.as_slice()), opts)?
        }
        (32, _) => {
            let v = read_typed_vec(raw, 4, |b| u32::from_ne_bytes([b[0], b[1], b[2], b[3]]));
            encode_lerc_typed(width, height, depth, &v, None, opts)?
        }
        (64, 3) => {
            let v = read_typed_vec(raw, 8, |b| {
                f64::from_ne_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]])
            });
            let npix = (width as usize) * (height as usize);
            let mut mask = vec![1u8; npix];
            let mut has_nan = false;
            for (p, m) in mask.iter_mut().enumerate() {
                if v[p * usize::from(depth)..(p + 1) * usize::from(depth)]
                    .iter()
                    .any(|x| x.is_nan())
                {
                    *m = 0;
                    has_nan = true;
                }
            }
            encode_lerc_typed(width, height, depth, &v, has_nan.then_some(mask.as_slice()), opts)?
        }
        _ => {
            return Err(TiffCoreError::InvalidArgument(format!(
                "LERC: unsupported bps={bps} sample_format={sample_format}"
            )));
        }
    };
    wrap_lerc_outer(blob, add_comp, zip_quality, zstd_level)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn next_pixarlog_lzma_lerc_roundtrips_and_rejects_bad_inputs() {
        let next_raw = vec![0x1b, 0xe4, 0x00, 0x55];
        let enc_next = encode_next(&next_raw, 8, 2, 2).unwrap();
        assert_eq!(decode_next(&enc_next, 8, 2, 2).unwrap(), next_raw);
        assert!(encode_next(&next_raw, 8, 2, 8).is_err());

        let px_in = vec![10u8, 80, 200, 250, 0, 128];
        let px_enc = encode_pixarlog(&px_in, 2, 1, 3, 8, 1, false, 6).unwrap();
        let px_dec = decode_pixarlog(&px_enc, 2, 1, 3, 8, 1, false).unwrap();
        assert_eq!(px_dec.len(), px_in.len());

        let lz_raw = b"libtiff-lzma-roundtrip-sample";
        let lz_enc = encode_lzma(lz_raw, 3).unwrap();
        assert_eq!(decode_lzma(&lz_enc, lz_raw.len()).unwrap(), lz_raw);
        assert!(decode_lzma(&[0, 1, 2], 16).is_err());

        let lerc_raw: Vec<u8> = (0u8..48).collect();
        for add in [0u32, 1, 2] {
            let enc = encode_lerc(&lerc_raw, 4, 4, 3, 8, 1, 0.0, add, 6, 3).unwrap();
            let dec = decode_lerc(&enc, 4, 4, 3, add, lerc_raw.len()).unwrap();
            assert_eq!(dec, lerc_raw, "add={add}");
        }
    }
}

//! Pure-Rust sequential TIFF / BigTIFF write engine (`#![forbid(unsafe_code)]`).
//!
//! Handles header creation (`"w"`, `"wb"`, `"wl"`, `"w8"`), mutable tag
//! directories, scanline buffering, strip/tile compression (`None`, `PackBits`,
//! `LZW`, `Deflate`, `Zstd`, `CCITTFAX4`) with `Predictor=2`/`3`, and
//! IFD serialization (`TIFFWriteDirectory` / `TIFFClose`).

use std::collections::BTreeMap;
use std::io::{Read, Seek, SeekFrom, Write};

use crate::decode::{
    build_info_from_tags, max1, reverse_bits_bytes, row_bytes, swap_to_host, DirectoryInfo,
};
use crate::error::{CoreResult, TiffCoreError};
use crate::fields::{FieldRegistry, TiffDataType};
use crate::geometry::ImageGeometry;
use crate::tags::TagValue;

/// Parsed write-open flags from C `"w..."` mode string.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WriteOpenMode {
    pub big_endian: bool,
    pub bigtiff: bool,
}

impl WriteOpenMode {
    pub fn parse(mode: &str) -> Self {
        let mut big_endian = cfg!(target_endian = "big");
        let mut bigtiff = false;
        for b in mode.bytes() {
            match b {
                b'b' => big_endian = true,
                b'l' => big_endian = false,
                b'8' => bigtiff = true,
                _ => {}
            }
        }
        Self { big_endian, bigtiff }
    }
}

/// Active directory buffers for a sequentially written TIFF file.
#[derive(Debug)]
pub struct TiffWriteState {
    pub mode: WriteOpenMode,
    /// Offset of the `next_ifd` link field that will receive the next IFD offset.
    pub prev_next_ifd_pos: u64,
    /// Current EOF append cursor.
    pub append_pos: u64,
    /// Directory index (0-based).
    pub dir_index: u32,
    /// Explicitly set tags on the current directory.
    pub tags: BTreeMap<u32, TagValue>,
    /// Whether tags or pixel chunks have been written to this directory.
    pub dirty: bool,
    /// Saved `next_ifd` link offset if the current directory was flushed/rewritten without advancing.
    pub flushed_link_pos: Option<u64>,
    /// Whether `TIFFSetupStrips` / `TIFFWriteCheck` initialized the strile arrays.
    pub striles_ready: bool,
    pub strile_offsets: Vec<u64>,
    pub strile_counts: Vec<u64>,
    /// Scanline accumulation buffer for the active strip.
    pub cur_strip_idx: Option<u32>,
    pub cur_strip_data: Vec<u8>,
    pub cur_strip_rows_written: u32,
    /// Codec pseudo-tag controls.
    pub zip_quality: i32,
    pub jpeg_quality: i32,
}

impl TiffWriteState {
    pub fn new<W: Write + Seek>(writer: &mut W, mode: WriteOpenMode) -> CoreResult<Self> {
        writer.seek(SeekFrom::Start(0))?;
        let (prev_next_ifd_pos, append_pos) = if mode.bigtiff {
            let magic: &[u8] = if mode.big_endian { b"MM\x00+" } else { b"II+\x00" };
            writer.write_all(magic)?;
            writer.write_all(&u16_bytes(8, mode.big_endian))?;
            writer.write_all(&u16_bytes(0, mode.big_endian))?;
            writer.write_all(&u64_bytes(0, mode.big_endian))?;
            (8u64, 16u64)
        } else {
            let magic: &[u8] = if mode.big_endian { b"MM\x00*" } else { b"II*\x00" };
            writer.write_all(magic)?;
            writer.write_all(&u32_bytes(0, mode.big_endian))?;
            (4u64, 8u64)
        };
        Ok(Self {
            mode,
            prev_next_ifd_pos,
            append_pos,
            dir_index: 0,
            tags: BTreeMap::new(),
            dirty: false,
            flushed_link_pos: None,
            striles_ready: false,
            strile_offsets: Vec::new(),
            strile_counts: Vec::new(),
            cur_strip_idx: None,
            cur_strip_data: Vec::new(),
            cur_strip_rows_written: 0,
            zip_quality: 6,
            jpeg_quality: 75,
        })
    }

    pub fn reset_for_next_dir(&mut self) {
        self.tags.clear();
        self.dirty = false;
        self.flushed_link_pos = None;
        self.striles_ready = false;
        self.strile_offsets.clear();
        self.strile_counts.clear();
        self.cur_strip_idx = None;
        self.cur_strip_data.clear();
        self.cur_strip_rows_written = 0;
    }
}

pub(crate) fn write_chunk_at<W: Read + Write + Seek>(
    writer: &mut W,
    state: &mut TiffWriteState,
    data: &[u8],
) -> CoreResult<(u64, u64)> {
    let offset = state.append_pos;
    writer.seek(SeekFrom::Start(offset))?;
    writer.write_all(data)?;
    let count = data.len() as u64;
    state.append_pos = offset.checked_add(count).ok_or_else(|| {
        TiffCoreError::LimitsExceeded("TIFF file offset overflow".to_string())
    })?;
    Ok((offset, count))
}

/// Apply predictor/endian/FillOrder preprocessing and compress one strip or tile.
#[allow(clippy::too_many_arguments)]
pub(crate) fn encode_chunk(
    plain: &[u8],
    chunk_w: u32,
    chunk_h: u32,
    spp_chunk: u16,
    info: &DirectoryInfo,
    big_endian: bool,
    zip_quality: i32,
) -> CoreResult<Vec<u8>> {
    let compression = info.compression;
    let bps = info.bits_per_sample_scalar();
    let predictor = effective_write_predictor(compression, info.predictor);
    let sample_format = info.sample_format_scalar();
    let row_len = row_bytes(chunk_w, spp_chunk, bps);
    let mut work = plain.to_vec();

    if predictor == 2 {
        apply_horiz_predictor(&mut work, chunk_w, spp_chunk, chunk_h, bps, row_len)?;
    } else if predictor == 3 {
        apply_fp_predictor(&mut work, chunk_w, spp_chunk, chunk_h, bps, sample_format, row_len)?;
    }

    if predictor != 3 {
        // Re-use host<->file byte swap (swap is self-inverse).
        swap_to_host(&mut work, bps, big_endian);
    }

    let mut compressed = match compression {
        1 => work,
        32773 => encode_packbits(&work, row_len),
        5 => encode_lzw_msb(&work)?,
        8 | 32946 => encode_deflate(&work, zip_quality)?,
        50000 => zstd::stream::encode_all(work.as_slice(), 3)
            .map_err(|e| TiffCoreError::Decode(format!("zstd encode failed: {e}")))?,
        4 => encode_fax4(
            &work,
            chunk_w.saturating_mul(u32::from(max1(spp_chunk))),
            chunk_h,
            bps,
        )?,
        other => return Err(TiffCoreError::UnsupportedCompression(other)),
    };

    if info.fill_order == 2 && compression != 7 {
        reverse_bits_bytes(&mut compressed);
    }
    Ok(compressed)
}

fn effective_write_predictor(compression: u16, predictor: Option<u16>) -> u16 {
    if matches!(compression, 5 | 8 | 32946 | 50000) {
        predictor.unwrap_or(1)
    } else {
        1
    }
}

fn apply_horiz_predictor(
    data: &mut [u8],
    chunk_w: u32,
    spp_chunk: u16,
    chunk_h: u32,
    bps: u16,
    row_len: usize,
) -> CoreResult<()> {
    if bps == 0 || bps % 8 != 0 {
        return Err(TiffCoreError::UnsupportedPredictor(format!(
            "Horizontal differencing \"Predictor\" not supported with {bps}-bit samples"
        )));
    }
    let bytes_per = (bps / 8) as usize;
    let spp = spp_chunk as usize;
    let samples_per_row = chunk_w as usize * spp;
    let mask: u64 = if bps >= 64 { u64::MAX } else { (1u64 << bps) - 1 };
    for row in data.chunks_mut(row_len.max(1)).take(chunk_h as usize) {
        if row.len() < samples_per_row * bytes_per || samples_per_row <= spp {
            continue;
        }
        for i in (spp..samples_per_row).rev() {
            let cur_off = i * bytes_per;
            let prev_off = (i - spp) * bytes_per;
            let cur = read_host_sample(&row[cur_off..cur_off + bytes_per]);
            let prev = read_host_sample(&row[prev_off..prev_off + bytes_per]);
            let diff = cur.wrapping_sub(prev) & mask;
            for (j, byte) in row[cur_off..cur_off + bytes_per].iter_mut().enumerate() {
                *byte = (diff >> (8 * j)) as u8;
            }
        }
    }
    Ok(())
}

fn read_host_sample(bytes: &[u8]) -> u64 {
    let mut val = 0u64;
    for (j, &b) in bytes.iter().enumerate() {
        val |= u64::from(b) << (8 * j);
    }
    val
}

fn apply_fp_predictor(
    data: &mut [u8],
    chunk_w: u32,
    spp_chunk: u16,
    chunk_h: u32,
    bps: u16,
    sample_format: u16,
    row_len: usize,
) -> CoreResult<()> {
    if sample_format != 3 {
        return Err(TiffCoreError::UnsupportedPredictor(
            "Floating point \"Predictor\" not supported with non-IEEEFP data".to_string(),
        ));
    }
    if bps == 0 || bps % 8 != 0 {
        return Err(TiffCoreError::UnsupportedPredictor(format!(
            "Floating point \"Predictor\" not supported with {bps}-bit samples"
        )));
    }
    let bytes_per = (bps / 8) as usize;
    let spp = max1(spp_chunk) as usize;
    let samples_per_row = chunk_w as usize * spp;
    let native_be = cfg!(target_endian = "big");
    for row in data.chunks_mut(row_len.max(1)).take(chunk_h as usize) {
        if row.len() < samples_per_row * bytes_per {
            continue;
        }
        let mut planes = vec![0u8; row.len()];
        for s in 0..samples_per_row {
            for plane in 0..bytes_per {
                let host_byte = if native_be { plane } else { bytes_per - 1 - plane };
                planes[plane * samples_per_row + s] = row[s * bytes_per + host_byte];
            }
        }
        for i in (spp..planes.len()).rev() {
            planes[i] = planes[i].wrapping_sub(planes[i - spp]);
        }
        row.copy_from_slice(&planes);
    }
    Ok(())
}

fn encode_packbits(src: &[u8], row_len: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(src.len());
    let stride = row_len.max(1);
    // Match C PackBitsEncodeChunk: break at scanline boundaries so
    // row-by-row TIFFReadScanline never encounters packets spanning rows.
    for row in src.chunks(stride) {
        encode_packbits_row(row, &mut out);
    }
    out
}

fn encode_packbits_row(src: &[u8], out: &mut Vec<u8>) {
    let mut i = 0usize;
    while i < src.len() {
        let mut run = 1usize;
        while i + run < src.len() && run < 128 && src[i + run] == src[i] {
            run += 1;
        }
        if run >= 2 {
            out.push((257 - run) as u8);
            out.push(src[i]);
            i += run;
            continue;
        }
        let start = i;
        let mut lit = 0usize;
        while i + lit < src.len() && lit < 128 {
            if i + lit + 2 < src.len()
                && src[i + lit] == src[i + lit + 1]
                && src[i + lit] == src[i + lit + 2]
            {
                break;
            }
            lit += 1;
        }
        out.push((lit - 1) as u8);
        out.extend_from_slice(&src[start..start + lit]);
        i += lit;
    }
}

fn encode_lzw_msb(src: &[u8]) -> CoreResult<Vec<u8>> {
    let mut encoder = weezl::encode::Encoder::with_tiff_size_switch(weezl::BitOrder::Msb, 8);
    let mut out = Vec::new();
    let res = encoder.into_stream(&mut out).encode_all(src);
    res.status
        .map_err(|e| TiffCoreError::Decode(format!("LZW encode failed: {e:?}")))?;
    Ok(out)
}

fn encode_deflate(src: &[u8], level: i32) -> CoreResult<Vec<u8>> {
    let lvl = level.clamp(0, 9) as u32;
    let mut enc = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::new(lvl));
    enc.write_all(src)?;
    enc.finish().map_err(TiffCoreError::Io)
}

fn encode_fax4(
    src: &[u8],
    width_px: u32,
    height: u32,
    bps: u16,
) -> CoreResult<Vec<u8>> {
    if bps != 1 || width_px > u32::from(u16::MAX) {
        return Err(TiffCoreError::Decode(
            "CCITT G4 encoding requires 1-bit samples and width <= 65535".to_string(),
        ));
    }
    let row_bytes_len = width_px.div_ceil(8) as usize;
    let mut enc = fax34::encoder::Encoder::new(fax34::VecWriter::new());
    for y in 0..height as usize {
        let row_start = y * row_bytes_len;
        let row = src.get(row_start..row_start + row_bytes_len).unwrap_or(&[]);
        let iter = (0..width_px as usize).map(|x| {
            let bit = (row.get(x / 8).copied().unwrap_or(0) >> (7 - (x % 8))) & 1;
            if bit == 0 {
                fax34::Color::White
            } else {
                fax34::Color::Black
            }
        });
        enc.encode_line(iter, width_px as u16)
            .map_err(|_| TiffCoreError::Decode("CCITT G4 encode error".to_string()))?;
    }
    let writer = enc
        .finish()
        .map_err(|_| TiffCoreError::Decode("CCITT G4 finish error".to_string()))?;
    Ok(writer.finish())
}

/// Serialize the current directory and update the TIFF IFD chain.
pub(crate) fn write_ifd<W: Read + Write + Seek>(
    writer: &mut W,
    state: &mut TiffWriteState,
    registry: &FieldRegistry,
    info: &DirectoryInfo,
    geometry: &ImageGeometry,
    advance_dir: bool,
) -> CoreResult<()> {
    if let Some(old_link) = state.flushed_link_pos.take() {
        state.prev_next_ifd_pos = old_link;
    }
    let cur_link = state.prev_next_ifd_pos;
    let mut tags = state.tags.clone();
    ensure_mandatory_tags(&mut tags, state, info, geometry);

    let bigtiff = state.mode.bigtiff;
    let be = state.mode.big_endian;
    let inline_cap = if bigtiff { 8usize } else { 4usize };

    let mut entries: Vec<(u16, u16, u64, Vec<u8>)> = Vec::with_capacity(tags.len());
    for (&tag_id, val) in &tags {
        let Ok(tag_u16) = u16::try_from(tag_id) else {
            continue;
        };
        if let Some((ty, count, payload)) = encode_tag_payload(tag_id, val, registry, be, bigtiff) {
            entries.push((tag_u16, ty, count, payload));
        }
    }
    entries.sort_by_key(|e| e.0);

    // Align external value block on even offset.
    if state.append_pos % 2 == 1 {
        writer.seek(SeekFrom::Start(state.append_pos))?;
        writer.write_all(&[0])?;
        state.append_pos += 1;
    }

    let mut encoded_offsets = Vec::with_capacity(entries.len());
    for (_, _, _, payload) in &entries {
        if payload.len() <= inline_cap {
            let mut padded = [0u8; 8];
            padded[..payload.len()].copy_from_slice(payload);
            encoded_offsets.push((true, padded, 0u64));
        } else {
            if state.append_pos % 2 == 1 {
                writer.seek(SeekFrom::Start(state.append_pos))?;
                writer.write_all(&[0])?;
                state.append_pos += 1;
            }
            let val_off = state.append_pos;
            writer.seek(SeekFrom::Start(val_off))?;
            writer.write_all(payload)?;
            state.append_pos += payload.len() as u64;
            encoded_offsets.push((false, [0u8; 8], val_off));
        }
    }

    if state.append_pos % 2 == 1 {
        writer.seek(SeekFrom::Start(state.append_pos))?;
        writer.write_all(&[0])?;
        state.append_pos += 1;
    }

    let ifd_offset = state.append_pos;
    writer.seek(SeekFrom::Start(ifd_offset))?;
    if bigtiff {
        writer.write_all(&u64_bytes(entries.len() as u64, be))?;
        for ((tag, ty, count, _), (is_inline, inline_bytes, val_off)) in
            entries.iter().zip(encoded_offsets.iter())
        {
            writer.write_all(&u16_bytes(*tag, be))?;
            writer.write_all(&u16_bytes(*ty, be))?;
            writer.write_all(&u64_bytes(*count, be))?;
            if *is_inline {
                writer.write_all(inline_bytes)?;
            } else {
                writer.write_all(&u64_bytes(*val_off, be))?;
            }
        }
        let next_pos = ifd_offset + 8 + (entries.len() as u64) * 20;
        writer.write_all(&u64_bytes(0, be))?;
        state.append_pos = next_pos + 8;
        writer.seek(SeekFrom::Start(state.prev_next_ifd_pos))?;
        writer.write_all(&u64_bytes(ifd_offset, be))?;
        state.prev_next_ifd_pos = next_pos;
    } else {
        let ifd_u32 = u32::try_from(ifd_offset).map_err(|_| {
            TiffCoreError::LimitsExceeded("IFD offset exceeds 32-bit TIFF range".to_string())
        })?;
        writer.write_all(&u16_bytes(entries.len() as u16, be))?;
        for ((tag, ty, count, _), (is_inline, inline_bytes, val_off)) in
            entries.iter().zip(encoded_offsets.iter())
        {
            writer.write_all(&u16_bytes(*tag, be))?;
            writer.write_all(&u16_bytes(*ty, be))?;
            writer.write_all(&u32_bytes(*count as u32, be))?;
            if *is_inline {
                writer.write_all(&inline_bytes[..4])?;
            } else {
                let off32 = u32::try_from(*val_off).map_err(|_| {
                    TiffCoreError::LimitsExceeded("tag value offset exceeds 32-bit range".to_string())
                })?;
                writer.write_all(&u32_bytes(off32, be))?;
            }
        }
        let next_pos = ifd_offset + 2 + (entries.len() as u64) * 12;
        writer.write_all(&u32_bytes(0, be))?;
        state.append_pos = next_pos + 4;
        writer.seek(SeekFrom::Start(state.prev_next_ifd_pos))?;
        writer.write_all(&u32_bytes(ifd_u32, be))?;
        state.prev_next_ifd_pos = next_pos;
    }
    writer.flush()?;
    if advance_dir {
        state.dir_index = state.dir_index.saturating_add(1);
        state.reset_for_next_dir();
    } else {
        state.flushed_link_pos = Some(cur_link);
        state.dirty = false;
    }
    Ok(())
}

fn ensure_mandatory_tags(
    tags: &mut BTreeMap<u32, TagValue>,
    state: &TiffWriteState,
    info: &DirectoryInfo,
    geometry: &ImageGeometry,
) {
    let spp = info.samples_per_pixel.max(1);
    if !tags.contains_key(&258) {
        tags.insert(258, TagValue::U16Slice(vec![info.bits_per_sample_scalar(); spp as usize]));
    } else if spp > 1 {
        if let Some(TagValue::U16(b)) = tags.get(&258).cloned() {
            tags.insert(258, TagValue::U16Slice(vec![b; spp as usize]));
        }
    }
    if spp > 1 {
        if let Some(TagValue::U16(sf)) = tags.get(&339).cloned() {
            tags.insert(339, TagValue::U16Slice(vec![sf; spp as usize]));
        }
    }
    tags.entry(259).or_insert(TagValue::U16(info.compression));
    if !tags.contains_key(&277) {
        tags.insert(277, TagValue::U16(spp));
    }
    if !tags.contains_key(&284) && spp > 1 {
        tags.insert(284, TagValue::U16(info.planar_config));
    }

    let has_tile_dims = tags.contains_key(&322) || tags.contains_key(&323);
    if has_tile_dims {
        let expected = geometry.number_of_tiles() as usize;
        let (offs, cnts) = sized_striles(&state.strile_offsets, &state.strile_counts, expected);
        tags.insert(324, TagValue::U64Slice(offs));
        tags.insert(325, TagValue::U64Slice(cnts));
        tags.remove(&273);
        tags.remove(&278);
        tags.remove(&279);
    } else {
        let rps = if info.rows_per_strip == u32::MAX {
            info.height.max(1)
        } else {
            info.rows_per_strip
        };
        tags.entry(278).or_insert(TagValue::U32(rps));
        let expected = geometry.number_of_strips().max(1) as usize;
        let (offs, cnts) = sized_striles(&state.strile_offsets, &state.strile_counts, expected);
        tags.insert(273, TagValue::U64Slice(offs));
        tags.insert(279, TagValue::U64Slice(cnts));
        tags.remove(&324);
        tags.remove(&325);
    }
}

fn sized_striles(offs: &[u64], cnts: &[u64], n: usize) -> (Vec<u64>, Vec<u64>) {
    let len = n.max(offs.len()).max(cnts.len()).max(1);
    let mut o = vec![0u64; len];
    let mut c = vec![0u64; len];
    for (i, &v) in offs.iter().enumerate() {
        o[i] = v;
    }
    for (i, &v) in cnts.iter().enumerate() {
        c[i] = v;
    }
    (o, c)
}

fn encode_tag_payload(
    tag: u32,
    val: &TagValue,
    registry: &FieldRegistry,
    be: bool,
    bigtiff: bool,
) -> Option<(u16, u64, Vec<u8>)> {
    let field_ty = registry
        .field_with_tag(tag)
        .map(|f| f.field_type)
        .unwrap_or(TiffDataType::Any);

    // Strile offsets/counts: use Long unless BigTIFF or any entry exceeds u32::MAX.
    if matches!(tag, 273 | 279 | 324 | 325) {
        let vals = val.as_u64_slice().unwrap_or_default();
        if bigtiff || vals.iter().any(|&x| x > u64::from(u32::MAX)) {
            let mut buf = Vec::with_capacity(vals.len() * 8);
            for x in &vals {
                buf.extend_from_slice(&u64_bytes(*x, be));
            }
            return Some((16, vals.len() as u64, buf));
        }
        let mut buf = Vec::with_capacity(vals.len() * 4);
        for &x in &vals {
            buf.extend_from_slice(&u32_bytes(x as u32, be));
        }
        return Some((4, vals.len() as u64, buf));
    }

    if let TagValue::ThreeU16(p0, p1, p2) = val {
        let mut buf = Vec::with_capacity((p0.len() + p1.len() + p2.len()) * 2);
        let mut cnt = 0u64;
        for plane in [p0, p1, p2] {
            for &x in plane {
                buf.extend_from_slice(&u16_bytes(x, be));
                cnt += 1;
            }
        }
        return Some((3, cnt, buf));
    }

    if let TagValue::Ascii(s) = val {
        let mut buf = s.as_bytes().to_vec();
        buf.push(0);
        return Some((2, buf.len() as u64, buf));
    }

    let tiff_ty = pick_tiff_type(field_ty, val);
    match tiff_ty {
        1 => {
            let xs = to_u8_vec(val);
            Some((1, xs.len() as u64, xs))
        }
        6 => {
            let xs = to_i8_vec(val);
            let buf: Vec<u8> = xs.into_iter().map(|x| x as u8).collect();
            Some((6, buf.len() as u64, buf))
        }
        7 => {
            let xs = to_u8_vec(val);
            Some((7, xs.len() as u64, xs))
        }
        3 => {
            let xs = to_u16_vec(val);
            let mut buf = Vec::with_capacity(xs.len() * 2);
            for x in &xs {
                buf.extend_from_slice(&u16_bytes(*x, be));
            }
            Some((3, xs.len() as u64, buf))
        }
        8 => {
            let xs = to_i16_vec(val);
            let mut buf = Vec::with_capacity(xs.len() * 2);
            for x in &xs {
                buf.extend_from_slice(&u16_bytes(*x as u16, be));
            }
            Some((8, xs.len() as u64, buf))
        }
        4 | 13 => {
            let xs = val.as_u64_slice().unwrap_or_else(|| vec![val.as_u64().unwrap_or(0)]);
            let mut buf = Vec::with_capacity(xs.len() * 4);
            for x in &xs {
                buf.extend_from_slice(&u32_bytes(*x as u32, be));
            }
            Some((tiff_ty, xs.len() as u64, buf))
        }
        9 => {
            let xs = to_i64_vec(val);
            let mut buf = Vec::with_capacity(xs.len() * 4);
            for x in &xs {
                buf.extend_from_slice(&u32_bytes(*x as i32 as u32, be));
            }
            Some((9, xs.len() as u64, buf))
        }
        16 | 18 => {
            let xs = val.as_u64_slice().unwrap_or_else(|| vec![val.as_u64().unwrap_or(0)]);
            if !bigtiff {
                let narrow_ty = if tiff_ty == 18 { 13 } else { 4 };
                let mut buf = Vec::with_capacity(xs.len() * 4);
                for x in &xs {
                    buf.extend_from_slice(&u32_bytes(*x as u32, be));
                }
                Some((narrow_ty, xs.len() as u64, buf))
            } else {
                let mut buf = Vec::with_capacity(xs.len() * 8);
                for x in &xs {
                    buf.extend_from_slice(&u64_bytes(*x, be));
                }
                Some((tiff_ty, xs.len() as u64, buf))
            }
        }
        17 => {
            let xs = to_i64_vec(val);
            if !bigtiff {
                let mut buf = Vec::with_capacity(xs.len() * 4);
                for x in &xs {
                    buf.extend_from_slice(&u32_bytes(*x as i32 as u32, be));
                }
                Some((9, xs.len() as u64, buf))
            } else {
                let mut buf = Vec::with_capacity(xs.len() * 8);
                for x in &xs {
                    buf.extend_from_slice(&u64_bytes(*x as u64, be));
                }
                Some((17, xs.len() as u64, buf))
            }
        }
        5 => {
            let xs = to_f64_vec(val);
            let mut buf = Vec::with_capacity(xs.len() * 8);
            for x in &xs {
                let (num, den) = f64_to_urational(*x);
                buf.extend_from_slice(&u32_bytes(num, be));
                buf.extend_from_slice(&u32_bytes(den, be));
            }
            Some((5, xs.len() as u64, buf))
        }
        10 => {
            let xs = to_f64_vec(val);
            let mut buf = Vec::with_capacity(xs.len() * 8);
            for x in &xs {
                let (num, den) = f64_to_srational(*x);
                buf.extend_from_slice(&u32_bytes(num as u32, be));
                buf.extend_from_slice(&u32_bytes(den as u32, be));
            }
            Some((10, xs.len() as u64, buf))
        }
        11 => {
            let xs = to_f64_vec(val);
            let mut buf = Vec::with_capacity(xs.len() * 4);
            for x in &xs {
                let bits = (*x as f32).to_bits();
                buf.extend_from_slice(&u32_bytes(bits, be));
            }
            Some((11, xs.len() as u64, buf))
        }
        12 => {
            let xs = to_f64_vec(val);
            let mut buf = Vec::with_capacity(xs.len() * 8);
            for x in &xs {
                buf.extend_from_slice(&u64_bytes(x.to_bits(), be));
            }
            Some((12, xs.len() as u64, buf))
        }
        _ => None,
    }
}

fn pick_tiff_type(ft: TiffDataType, val: &TagValue) -> u16 {
    if ft != TiffDataType::Any {
        return ft.to_u16();
    }
    match val {
        TagValue::U8Slice(_) => 1,
        TagValue::U16(_) | TagValue::U16Pair(_, _) | TagValue::U16Slice(_) => 3,
        TagValue::U32(_) | TagValue::U32Slice(_) => 4,
        TagValue::U64(_) | TagValue::U64Slice(_) => 16,
        TagValue::I16(_) => 8,
        TagValue::I32(_) => 9,
        TagValue::I64(_) => 17,
        TagValue::F32(_) | TagValue::F32Pair(_, _) | TagValue::F32Six(_) | TagValue::F32Slice(_) => 11,
        TagValue::F64(_) | TagValue::F64Slice(_) => 12,
        TagValue::Ascii(_) => 2,
        TagValue::ThreeU16(_, _, _) => 3,
    }
}

fn to_u8_vec(v: &TagValue) -> Vec<u8> {
    match v {
        TagValue::U8Slice(xs) => xs.clone(),
        _ => v.as_u64_slice().unwrap_or_else(|| vec![v.as_u64().unwrap_or(0)]).into_iter().map(|x| x as u8).collect(),
    }
}

fn to_i8_vec(v: &TagValue) -> Vec<i8> {
    match v {
        TagValue::U8Slice(xs) => xs.iter().map(|&b| b as i8).collect(),
        _ => to_i64_vec(v).into_iter().map(|x| x as i8).collect(),
    }
}

fn to_u16_vec(v: &TagValue) -> Vec<u16> {
    match v {
        TagValue::U16(x) => vec![*x],
        TagValue::U16Pair(a, b) => vec![*a, *b],
        TagValue::U16Slice(xs) => xs.clone(),
        _ => v.as_u64_slice().unwrap_or_else(|| vec![v.as_u64().unwrap_or(0)]).into_iter().map(|x| x as u16).collect(),
    }
}

fn to_i16_vec(v: &TagValue) -> Vec<i16> {
    match v {
        TagValue::I16(x) => vec![*x],
        _ => to_i64_vec(v).into_iter().map(|x| x as i16).collect(),
    }
}

fn to_i64_vec(v: &TagValue) -> Vec<i64> {
    match v {
        TagValue::I16(x) => vec![i64::from(*x)],
        TagValue::I32(x) => vec![i64::from(*x)],
        TagValue::I64(x) => vec![*x],
        TagValue::U64Slice(xs) => xs.iter().map(|&x| x as i64).collect(),
        TagValue::U32Slice(xs) => xs.iter().map(|&x| i64::from(x as i32)).collect(),
        TagValue::U16Slice(xs) => xs.iter().map(|&x| i64::from(x as i16)).collect(),
        _ => vec![v.as_i64().unwrap_or(0)],
    }
}

fn to_f64_vec(v: &TagValue) -> Vec<f64> {
    match v {
        TagValue::F32(x) => vec![f64::from(*x)],
        TagValue::F64(x) => vec![*x],
        TagValue::F32Pair(a, b) => vec![f64::from(*a), f64::from(*b)],
        TagValue::F32Six(xs) => xs.iter().map(|x| f64::from(*x)).collect(),
        TagValue::F32Slice(xs) => xs.iter().map(|x| f64::from(*x)).collect(),
        TagValue::F64Slice(xs) => xs.clone(),
        _ => vec![v.as_f64().unwrap_or(0.0)],
    }
}

fn f64_to_urational(val: f64) -> (u32, u32) {
    if !val.is_finite() || val <= 0.0 {
        return (0, 1);
    }
    if (val - val.round()).abs() < 1e-9 && val <= u32::MAX as f64 {
        return (val.round() as u32, 1);
    }
    let mut den: u64 = 1_000_000;
    while val * (den as f64) > u32::MAX as f64 && den > 1 {
        den /= 10;
    }
    let num = (val * (den as f64)).round() as u64;
    let g = gcd_u64(num, den);
    ((num / g) as u32, (den / g) as u32)
}

fn f64_to_srational(val: f64) -> (i32, i32) {
    if !val.is_finite() || val == 0.0 {
        return (0, 1);
    }
    let sign = if val < 0.0 { -1i32 } else { 1i32 };
    let abs = val.abs();
    if (abs - abs.round()).abs() < 1e-9 && abs <= i32::MAX as f64 {
        return (sign * (abs.round() as i32), 1);
    }
    let mut den: u64 = 1_000_000;
    while abs * (den as f64) > i32::MAX as f64 && den > 1 {
        den /= 10;
    }
    let num = (abs * (den as f64)).round() as u64;
    let g = gcd_u64(num, den);
    (sign * ((num / g) as i32), (den / g) as i32)
}

fn gcd_u64(mut a: u64, mut b: u64) -> u64 {
    while b != 0 {
        let r = a % b;
        a = b;
        b = r;
    }
    a.max(1)
}

fn u16_bytes(v: u16, be: bool) -> [u8; 2] {
    if be { v.to_be_bytes() } else { v.to_le_bytes() }
}

fn u32_bytes(v: u32, be: bool) -> [u8; 4] {
    if be { v.to_be_bytes() } else { v.to_le_bytes() }
}

fn u64_bytes(v: u64, be: bool) -> [u8; 8] {
    if be { v.to_be_bytes() } else { v.to_le_bytes() }
}

/// Recompute [`DirectoryInfo`], [`ImageGeometry`], and [`crate::tags::IfdTagMap`]
/// from the current mutable tag table in write mode.
pub(crate) fn refresh_write_snapshot(
    tags: &BTreeMap<u32, TagValue>,
) -> (DirectoryInfo, ImageGeometry, crate::tags::IfdTagMap) {
    let mut info = build_info_from_tags(tags);
    let geometry = info.geometry();
    let mut map = crate::tags::IfdTagMap::new();
    for (&tag_id, val) in tags {
        if let Ok(t16) = u16::try_from(tag_id) {
            map.insert(t16, val.clone());
        }
    }
    info.present_tags = tags.keys().copied().collect();
    (info, geometry, map)
}

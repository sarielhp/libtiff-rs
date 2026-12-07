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
use crate::fields::{FieldInfo, FieldRegistry, TiffDataType};
use crate::geometry::ImageGeometry;
use crate::tags::TagValue;

/// Parsed write-open flags from C `"w..."` / `"a..."` / `"r+"` mode strings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WriteOpenMode {
    pub big_endian: bool,
    pub bigtiff: bool,
    pub defer_striles: bool,
}

impl WriteOpenMode {
    pub fn parse(mode: &str) -> Self {
        let mut big_endian = cfg!(target_endian = "big");
        let mut bigtiff = false;
        let mut defer_striles = false;
        for b in mode.bytes() {
            match b {
                b'b' => big_endian = true,
                b'l' => big_endian = false,
                b'8' => bigtiff = true,
                b'D' => defer_striles = true,
                _ => {}
            }
        }
        Self {
            big_endian,
            bigtiff,
            defer_striles,
        }
    }
}

/// On-disk metadata for a written or loaded main-chain IFD.
#[derive(Debug, Clone)]
pub struct WrittenDirRecord {
    pub link_pos: u64,
    pub ifd_offset: u64,
    pub next_link_pos: u64,
    pub slot_end: u64,
    pub slot_bytes: u64,
    pub next_ifd_offset: u64,
    pub tags: BTreeMap<u32, TagValue>,
    pub strile_offsets: Vec<u64>,
    pub strile_counts: Vec<u64>,
    pub striles_ready: bool,
    pub deferred_striles: bool,
    pub allow_eof_expand: bool,
    pub trailing_extent: Option<u64>,
}

/// Scanned TIFF/BigTIFF header and main-chain directory links.
#[derive(Debug)]
pub struct ScannedChain {
    pub mode: WriteOpenMode,
    pub first_link_pos: u64,
    pub entries: Vec<(u64, u64, u64, u64)>, // (link_pos, ifd_offset, next_link_pos, next_ifd_offset)
    pub has_cycle: bool,
    pub file_len: u64,
}

/// Active directory buffers for a sequentially written / updated TIFF file.
#[derive(Debug)]
pub struct TiffWriteState {
    pub mode: WriteOpenMode,
    /// Offset of the `next_ifd` link field that will receive the next appended IFD.
    pub prev_next_ifd_pos: u64,
    /// Current EOF append cursor.
    pub append_pos: u64,
    /// Directory index (0-based).
    pub dir_index: u32,
    /// Explicitly set tags on the current directory.
    pub tags: BTreeMap<u32, TagValue>,
    /// Whether tags or pixel chunks have been written to this directory.
    pub dirty: bool,
    /// Saved `next_ifd` link offset if the current new directory was flushed without advancing.
    pub flushed_link_pos: Option<u64>,
    /// Index into `dir_records` when editing an existing main-chain directory.
    pub active_existing_dir: Option<usize>,
    /// History of main-chain directories present on disk.
    pub dir_records: Vec<WrittenDirRecord>,
    /// Whether `TIFFDeferStrileArrayWriting` is active for this directory.
    pub deferred_striles: bool,
    /// Whether we are building an isolated EXIF/GPS/custom directory.
    pub custom_mode: bool,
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
    /// Active SubIFD slot patch state when writing SubIFDs after `TIFFTAG_SUBIFD`.
    pub pending_subifds: Option<PendingSubIfds>,
    /// True if existing IFD chain had a cycle detected on open.
    pub loop_detected: bool,
    /// Tracked `(slot_end, slot_bytes)` for standalone custom / EXIF / GPS / SubIFD offsets.
    pub custom_slots: std::collections::HashMap<u64, (u64, u64)>,
    /// Offset of custom directory loaded for in-place update (`TIFFReadEXIFDirectory` etc.).
    pub active_custom_offset: Option<u64>,
    /// Whether the loaded custom directory reached EOF on load (`td_dirdatasize_read == UINT64_MAX`).
    pub custom_allow_eof_expand: bool,
    /// Slot metadata `(off, slot_end, slot_bytes)` when positioned via `TIFFSetSubDirectory`
    /// on a non-main-chain IFD (in-place overwrite allowed, relocation rejected).
    pub active_sub_dir: Option<(u64, u64, u64)>,
}

#[derive(Debug, Clone)]
pub struct PendingSubIfds {
    pub parent_idx: usize,
    pub slot_file_offset: u64,
    pub total: usize,
    pub written: usize,
    pub offsets: Vec<u64>,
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
            dir_index: u32::MAX,
            tags: BTreeMap::new(),
            dirty: false,
            flushed_link_pos: None,
            active_existing_dir: None,
            dir_records: Vec::new(),
            deferred_striles: mode.defer_striles,
            custom_mode: false,
            striles_ready: false,
            strile_offsets: Vec::new(),
            strile_counts: Vec::new(),
            cur_strip_idx: None,
            cur_strip_data: Vec::new(),
            cur_strip_rows_written: 0,
            zip_quality: 6,
            jpeg_quality: 75,
            pending_subifds: None,
            loop_detected: false,
            custom_slots: std::collections::HashMap::new(),
            active_custom_offset: None,
            custom_allow_eof_expand: false,
            active_sub_dir: None,
        })
    }

    pub fn from_scanned(chain: &ScannedChain, start_new_dir: bool) -> Self {
        let dir_records: Vec<WrittenDirRecord> = chain
            .entries
            .iter()
            .map(|&(link_pos, ifd_offset, next_link_pos, next_ifd_offset)| WrittenDirRecord {
                link_pos,
                ifd_offset,
                next_link_pos,
                slot_end: next_link_pos,
                slot_bytes: 0,
                next_ifd_offset,
                tags: BTreeMap::new(),
                strile_offsets: Vec::new(),
                strile_counts: Vec::new(),
                striles_ready: false,
                deferred_striles: false,
                allow_eof_expand: false,
                trailing_extent: None,
            })
            .collect();
        let prev_next_ifd_pos = chain
            .entries
            .last()
            .map(|e| e.2)
            .unwrap_or(chain.first_link_pos);
        Self {
            mode: chain.mode,
            prev_next_ifd_pos,
            append_pos: chain.file_len,
            dir_index: if start_new_dir || dir_records.is_empty() {
                u32::MAX
            } else {
                0
            },
            tags: BTreeMap::new(),
            dirty: false,
            flushed_link_pos: None,
            active_existing_dir: if !start_new_dir && !dir_records.is_empty() {
                Some(0)
            } else {
                None
            },
            dir_records,
            deferred_striles: chain.mode.defer_striles,
            custom_mode: false,
            striles_ready: false,
            strile_offsets: Vec::new(),
            strile_counts: Vec::new(),
            cur_strip_idx: None,
            cur_strip_data: Vec::new(),
            cur_strip_rows_written: 0,
            zip_quality: 6,
            jpeg_quality: 75,
            pending_subifds: None,
            loop_detected: chain.has_cycle,
            custom_slots: std::collections::HashMap::new(),
            active_custom_offset: None,
            custom_allow_eof_expand: false,
            active_sub_dir: None,
        }
    }

    pub fn reset_for_next_dir(&mut self) {
        self.tags.clear();
        self.dirty = false;
        self.flushed_link_pos = None;
        self.active_existing_dir = None;
        self.deferred_striles = self.mode.defer_striles;
        self.custom_mode = false;
        self.striles_ready = false;
        self.strile_offsets.clear();
        self.strile_counts.clear();
        self.cur_strip_idx = None;
        self.cur_strip_data.clear();
        self.cur_strip_rows_written = 0;
        self.active_custom_offset = None;
        self.custom_allow_eof_expand = false;
        self.active_sub_dir = None;
    }
}

pub(crate) fn scan_ifd_chain<R: Read + Seek>(reader: &mut R) -> CoreResult<ScannedChain> {
    let file_len = reader.seek(SeekFrom::End(0))?;
    reader.seek(SeekFrom::Start(0))?;
    let mut hdr = [0u8; 4];
    reader.read_exact(&mut hdr)?;
    let be = match &hdr[..2] {
        b"II" => false,
        b"MM" => true,
        _ => {
            return Err(TiffCoreError::InvalidArgument(
                "not a TIFF file (invalid byte order mark)".to_string(),
            ))
        }
    };
    let magic = if be {
        u16::from_be_bytes([hdr[2], hdr[3]])
    } else {
        u16::from_le_bytes([hdr[2], hdr[3]])
    };
    let bigtiff = match magic {
        42 => false,
        43 => true,
        other => {
            return Err(TiffCoreError::InvalidArgument(format!(
                "invalid TIFF version magic {other}"
            )))
        }
    };
    let (first_link_pos, cur_ifd) = if bigtiff {
        let mut b = [0u8; 12];
        reader.read_exact(&mut b)?;
        let ptr = read_u64_endian(&b[4..12], be);
        (8u64, ptr)
    } else {
        let mut b = [0u8; 4];
        reader.read_exact(&mut b)?;
        (4u64, u64::from(read_u32_endian(&b, be)))
    };
    let mut seen = std::collections::HashSet::new();
    let (entries, _, has_cycle) =
        scan_chain_links(reader, be, bigtiff, first_link_pos, cur_ifd, &mut seen);
    Ok(ScannedChain {
        mode: WriteOpenMode {
            big_endian: be,
            bigtiff,
            defer_striles: false,
        },
        first_link_pos,
        entries,
        has_cycle,
        file_len,
    })
}

/// Walk on-disk IFD `NextIFD` links from `(link_pos, cur_ifd)` without failing
/// when a corrupt tail link hits EOF; also returns the first unreadable target
/// offset and whether a cycle was encountered.
pub(crate) fn scan_chain_links<R: Read + Seek>(
    reader: &mut R,
    be: bool,
    bigtiff: bool,
    mut link_pos: u64,
    mut cur_ifd: u64,
    seen: &mut std::collections::HashSet<u64>,
) -> (Vec<(u64, u64, u64, u64)>, Option<u64>, bool) {
    let mut entries = Vec::new();
    let mut broken_target = None;
    let mut has_cycle = false;
    while cur_ifd != 0 {
        if !seen.insert(cur_ifd) {
            has_cycle = true;
            break;
        }
        if reader.seek(SeekFrom::Start(cur_ifd)).is_err() {
            broken_target = Some(cur_ifd);
            break;
        }
        let next_pair = if bigtiff {
            let mut nb = [0u8; 8];
            if reader.read_exact(&mut nb).is_err() {
                broken_target = Some(cur_ifd);
                break;
            }
            let cnt = read_u64_endian(&nb, be);
            let Some(mul) = cnt.checked_mul(20) else {
                broken_target = Some(cur_ifd);
                break;
            };
            let Some(next_pos) = cur_ifd.checked_add(8).and_then(|v| v.checked_add(mul)) else {
                broken_target = Some(cur_ifd);
                break;
            };
            if reader.seek(SeekFrom::Start(next_pos)).is_err() {
                broken_target = Some(cur_ifd);
                break;
            }
            let mut pb = [0u8; 8];
            if reader.read_exact(&mut pb).is_err() {
                broken_target = Some(cur_ifd);
                break;
            }
            (next_pos, read_u64_endian(&pb, be))
        } else {
            let mut nb = [0u8; 2];
            if reader.read_exact(&mut nb).is_err() {
                broken_target = Some(cur_ifd);
                break;
            }
            let cnt = u64::from(read_u16_endian(&nb, be));
            let next_pos = cur_ifd + 2 + cnt * 12;
            if reader.seek(SeekFrom::Start(next_pos)).is_err() {
                broken_target = Some(cur_ifd);
                break;
            }
            let mut pb = [0u8; 4];
            if reader.read_exact(&mut pb).is_err() {
                broken_target = Some(cur_ifd);
                break;
            }
            (next_pos, u64::from(read_u32_endian(&pb, be)))
        };
        entries.push((link_pos, cur_ifd, next_pair.0, next_pair.1));
        link_pos = next_pair.0;
        cur_ifd = next_pair.1;
    }
    (entries, broken_target, has_cycle)
}

pub(crate) fn read_link_target<R: Read + Seek>(
    reader: &mut R,
    link_pos: u64,
    be: bool,
    bigtiff: bool,
) -> Option<u64> {
    reader.seek(SeekFrom::Start(link_pos)).ok()?;
    if bigtiff {
        let mut pb = [0u8; 8];
        reader.read_exact(&mut pb).ok()?;
        Some(read_u64_endian(&pb, be))
    } else {
        let mut pb = [0u8; 4];
        reader.read_exact(&mut pb).ok()?;
        Some(u64::from(read_u32_endian(&pb, be)))
    }
}

pub(crate) fn write_link<W: Write + Seek>(
    writer: &mut W,
    link_pos: u64,
    target: u64,
    be: bool,
    bigtiff: bool,
) -> CoreResult<()> {
    writer.seek(SeekFrom::Start(link_pos))?;
    if bigtiff {
        writer.write_all(&u64_bytes(target, be))?;
    } else {
        let off32 = u32::try_from(target).map_err(|_| {
            TiffCoreError::LimitsExceeded("IFD offset exceeds 32-bit TIFF range".to_string())
        })?;
        writer.write_all(&u32_bytes(off32, be))?;
    }
    Ok(())
}

fn sync_live_eof<W: Seek>(writer: &mut W, state: &mut TiffWriteState) -> CoreResult<()> {
    let live_end = writer.seek(SeekFrom::End(0))?;
    if state.append_pos < live_end {
        state.append_pos = live_end;
    }
    Ok(())
}

pub(crate) fn write_chunk_at<W: Read + Write + Seek>(
    writer: &mut W,
    state: &mut TiffWriteState,
    data: &[u8],
) -> CoreResult<(u64, u64)> {
    sync_live_eof(writer, state)?;
    let offset = state.append_pos;
    writer.seek(SeekFrom::Start(offset))?;
    writer.write_all(data)?;
    let count = data.len() as u64;
    state.append_pos = offset.checked_add(count).ok_or_else(|| {
        TiffCoreError::LimitsExceeded("TIFF file offset overflow".to_string())
    })?;
    Ok((offset, count))
}

/// Codec tuning options used when encoding or decoding chunks.
#[derive(Debug, Clone, Copy)]
pub struct EncodeCodecOptions {
    pub zip_quality: i32,
    pub jpeg_quality: i32,
    pub jpeg_color_mode: i32,
    pub lzma_preset: i32,
    pub zstd_level: i32,
    pub pixarlog_quality: i32,
    pub pixarlog_datafmt: i32,
    pub sgilog_datafmt: i32,
    pub lerc_version: u32,
    pub lerc_add_comp: u32,
    pub lerc_max_z_error: f64,
}

impl Default for EncodeCodecOptions {
    fn default() -> Self {
        Self {
            zip_quality: 6,
            jpeg_quality: 75,
            jpeg_color_mode: 0,
            lzma_preset: 6,
            zstd_level: 3,
            pixarlog_quality: 6,
            pixarlog_datafmt: -1,
            sgilog_datafmt: 1,
            lerc_version: 4,
            lerc_add_comp: 0,
            lerc_max_z_error: 0.0,
        }
    }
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
    opts: &EncodeCodecOptions,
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

    if predictor != 3 && !matches!(compression, 32909 | 34676 | 34677 | 34887) {
        // Re-use host<->file byte swap (swap is self-inverse).
        swap_to_host(&mut work, bps, big_endian);
    }

    let width_bits = chunk_w.saturating_mul(u32::from(max1(spp_chunk)));
    let spp_c = max1(spp_chunk);
    let mut compressed = match compression {
        1 => work,
        2 => crate::codecs_ext::encode_ccitt_rle(&work, width_bits, chunk_h, bps)?,
        32771 => crate::codecs_ext::encode_ccitt_rlew(&work, width_bits, chunk_h, bps)?,
        3 => {
            if info.group3_options & 0x1 != 0 {
                crate::codecs_ext::encode_fax3_2d(
                    &work,
                    width_bits,
                    chunk_h,
                    bps,
                    info.group3_options & 0x4 != 0,
                )?
            } else {
                crate::codecs_ext::encode_fax3_with_options(
                    &work,
                    width_bits,
                    chunk_h,
                    bps,
                    info.group3_options & 0x4 != 0,
                )?
            }
        }
        32766 => crate::codecs_more::encode_next(&work, chunk_w, chunk_h, bps)?,
        32773 => encode_packbits(&work, row_len),
        5 => encode_lzw_msb(&work)?,
        8 | 32946 => encode_deflate(&work, opts.zip_quality)?,
        50000 => zstd::stream::encode_all(work.as_slice(), opts.zstd_level.clamp(1, 22))
            .map_err(|e| TiffCoreError::Decode(format!("zstd encode failed: {e}")))?,
        50001 => crate::codecs_ext::encode_webp(&work, chunk_w, chunk_h, spp_c, bps)?,
        4 => encode_fax4(&work, width_bits, chunk_h, bps)?,
        34661 => crate::codecs_jbig::encode_jbig(&work, width_bits, chunk_h, bps, info.fill_order)?,
        7 => {
            let convert_rgb_to_ycbcr = info.photometric == Some(6) && opts.jpeg_color_mode == 1;
            crate::jpeg_encode::encode_jpeg(
                &work,
                chunk_w,
                chunk_h,
                spp_c,
                bps,
                opts.jpeg_quality,
                convert_rgb_to_ycbcr,
            )?
        }
        32909 => {
            let (eff_bps, eff_sf) = match opts.pixarlog_datafmt {
                0 => (8, 1),
                4 => (16, 1),
                5 => (32, 3),
                _ => (bps, sample_format),
            };
            crate::codecs_more::encode_pixarlog(
                &work,
                chunk_w,
                chunk_h,
                spp_c,
                eff_bps,
                eff_sf,
                big_endian,
                opts.pixarlog_quality,
            )?
        }
        34676 => crate::codecs_ext::encode_logluv32(
            &work,
            chunk_w,
            chunk_h,
            spp_c,
            opts.sgilog_datafmt,
        )?,
        34677 => {
            crate::codecs_ext::encode_logluv24(&work, chunk_w, chunk_h, opts.sgilog_datafmt)?
        }
        34925 => crate::codecs_more::encode_lzma(&work, opts.lzma_preset)?,
        34887 => crate::codecs_more::encode_lerc(
            &work,
            chunk_w,
            chunk_h,
            spp_c,
            bps,
            sample_format,
            opts.lerc_max_z_error,
            opts.lerc_add_comp,
            opts.zip_quality,
            opts.zstd_level,
        )?,
        other => return Err(TiffCoreError::UnsupportedCompression(other)),
    };

    if info.fill_order == 2 && !matches!(compression, 7 | 34661) {
        reverse_bits_bytes(&mut compressed);
    }
    Ok(compressed)
}

fn effective_write_predictor(compression: u16, predictor: Option<u16>) -> u16 {
    if crate::codec_query::is_predictor_capable(compression) {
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

/// Return the TIFF field element size in bytes for IFD slot probing.
fn tiff_type_byte_len(ty: u16) -> u64 {
    match ty {
        1 | 2 | 6 | 7 => 1,
        3 | 8 => 2,
        4 | 9 | 11 | 13 => 4,
        5 | 10 | 12 | 16 | 17 | 18 => 8,
        _ => 1,
    }
}

/// Probe `(slot_end, total_bytes)` for an existing on-disk IFD at `offset`.
pub(crate) fn probe_ifd_slot<R: Read + Seek>(
    reader: &mut R,
    offset: u64,
    be: bool,
    bigtiff: bool,
) -> CoreResult<(u64, u64)> {
    reader.seek(SeekFrom::Start(offset))?;
    let inline_cap = if bigtiff { 8u64 } else { 4u64 };
    let (count, hdr_sz, entry_sz) = if bigtiff {
        let mut nb = [0u8; 8];
        reader.read_exact(&mut nb)?;
        (read_u64_endian(&nb, be), 8u64, 20u64)
    } else {
        let mut nb = [0u8; 2];
        reader.read_exact(&mut nb)?;
        (u64::from(read_u16_endian(&nb, be)), 2u64, 12u64)
    };
    let table_bytes = hdr_sz + count.saturating_mul(entry_sz);
    let slot_end = offset.saturating_add(table_bytes);
    let mut external_bytes = 0u64;
    let mut eb = vec![0u8; entry_sz as usize];
    for _ in 0..count.min(4096) {
        reader.read_exact(&mut eb)?;
        let ty = read_u16_endian(&eb[2..4], be);
        let cnt = if bigtiff {
            read_u64_endian(&eb[4..12], be)
        } else {
            u64::from(read_u32_endian(&eb[4..8], be))
        };
        let byte_len = cnt.saturating_mul(tiff_type_byte_len(ty));
        if byte_len > inline_cap {
            external_bytes = external_bytes.saturating_add((byte_len + 1) & !1);
        }
    }
    let next_ptr_sz = if bigtiff { 8u64 } else { 4u64 };
    Ok((slot_end, table_bytes + next_ptr_sz + external_bytes))
}

/// Patch the StripOffsets/StripByteCounts or TileOffsets/TileByteCounts entries in an
/// already-written IFD in-place, appending external strile arrays to EOF without altering
/// the IFD's `slot_bytes` (for `TIFFForceStrileArrayWriting`).
pub(crate) fn patch_strile_arrays_in_ifd<W: Read + Write + Seek>(
    writer: &mut W,
    state: &mut TiffWriteState,
    idx: usize,
    is_tiled: bool,
) -> CoreResult<()> {
    let rec = &state.dir_records[idx];
    let ifd_off = rec.ifd_offset;
    let be = state.mode.big_endian;
    let bigtiff = state.mode.bigtiff;
    let inline_cap = if bigtiff { 8usize } else { 4usize };
    writer.seek(SeekFrom::Start(ifd_off))?;
    let count = if bigtiff {
        let mut nb = [0u8; 8];
        writer.read_exact(&mut nb)?;
        read_u64_endian(&nb, be)
    } else {
        let mut nb = [0u8; 2];
        writer.read_exact(&mut nb)?;
        u64::from(read_u16_endian(&nb, be))
    };
    let (offs_tag, cnts_tag) = if is_tiled { (324u16, 325u16) } else { (273u16, 279u16) };
    let mut entry_positions: Vec<(u16, u64)> = Vec::new();
    let hdr_sz = if bigtiff { 8u64 } else { 2u64 };
    let entry_sz = if bigtiff { 20u64 } else { 12u64 };
    for i in 0..count.min(4096) {
        let pos = ifd_off + hdr_sz + i * entry_sz;
        writer.seek(SeekFrom::Start(pos))?;
        let mut tb = [0u8; 2];
        writer.read_exact(&mut tb)?;
        let tag = read_u16_endian(&tb, be);
        if tag == offs_tag || tag == cnts_tag {
            entry_positions.push((tag, pos));
        }
    }
    let only_trailing_dir = state.dir_records.len() == 1;
    sync_live_eof(writer, state)?;
    for (tag, pos) in entry_positions {
        let vals = if tag == offs_tag {
            &state.strile_offsets
        } else {
            &state.strile_counts
        };
        let Some((ty, cnt, payload)) =
            encode_tag_payload_with_type(u32::from(tag), &TagValue::U64Slice(vals.clone()), TiffDataType::Any, be, bigtiff)
        else {
            continue;
        };
        let (is_inline, inline_bytes, val_off) = if payload.len() <= inline_cap {
            let mut padded = [0u8; 8];
            padded[..payload.len()].copy_from_slice(&payload);
            (true, padded, 0u64)
        } else {
            if state.append_pos % 2 == 1 {
                writer.seek(SeekFrom::Start(state.append_pos))?;
                writer.write_all(&[0])?;
                state.append_pos += 1;
            }
            let off = state.append_pos;
            writer.seek(SeekFrom::Start(off))?;
            writer.write_all(&payload)?;
            state.append_pos += payload.len() as u64;
            if state.append_pos % 2 == 1 {
                writer.seek(SeekFrom::Start(state.append_pos))?;
                writer.write_all(&[0])?;
                state.append_pos += 1;
            }
            (false, [0u8; 8], off)
        };
        writer.seek(SeekFrom::Start(pos + 2))?;
        writer.write_all(&u16_bytes(ty, be))?;
        if bigtiff {
            writer.write_all(&u64_bytes(cnt, be))?;
            if is_inline {
                writer.write_all(&inline_bytes)?;
            } else {
                writer.write_all(&u64_bytes(val_off, be))?;
            }
        } else {
            writer.write_all(&u32_bytes(cnt as u32, be))?;
            if is_inline {
                writer.write_all(&inline_bytes[..4])?;
            } else {
                writer.write_all(&u32_bytes(val_off as u32, be))?;
            }
        }
    }
    writer.flush()?;
    let rec_mut = &mut state.dir_records[idx];
    rec_mut.strile_offsets = state.strile_offsets.clone();
    rec_mut.strile_counts = state.strile_counts.clone();
    rec_mut.striles_ready = state.striles_ready;
    rec_mut.deferred_striles = false;
    if only_trailing_dir {
        rec_mut.allow_eof_expand = true;
        rec_mut.trailing_extent = Some(state.append_pos);
    }
    Ok(())
}

/// Serialize a tag map contiguously as `[IFD table][external values]` (reusing
/// `reuse_slot = Some((old_off, old_slot_end, old_slot_bytes))` when the serialized IFD fits).
#[allow(clippy::too_many_arguments)]
fn serialize_ifd_block<W: Read + Write + Seek>(
    writer: &mut W,
    state: &mut TiffWriteState,
    tags: &BTreeMap<u32, TagValue>,
    registry: &FieldRegistry,
    custom_fields: &[FieldInfo],
    next_ifd: u64,
    reuse_slot: Option<(u64, u64, u64)>,
    eof_expand: Option<Option<u64>>,
    require_in_place: bool,
) -> CoreResult<(u64, u64, Option<u64>, bool, u64)> {
    let bigtiff = state.mode.bigtiff;
    let be = state.mode.big_endian;
    let inline_cap = if bigtiff { 8usize } else { 4usize };

    let mut entries: Vec<(u16, u16, u64, Vec<u8>)> = Vec::with_capacity(tags.len());
    for (&tag_id, val) in tags {
        let Ok(tag_u16) = u16::try_from(tag_id) else {
            continue;
        };
        let field_ty = custom_fields
            .iter()
            .find(|f| f.tag == tag_id)
            .or_else(|| registry.field_with_tag(tag_id))
            .map(|f| f.field_type)
            .unwrap_or(TiffDataType::Any);
        if let Some((ty, count, payload)) = encode_tag_payload_with_type(tag_id, val, field_ty, be, bigtiff) {
            entries.push((tag_u16, ty, count, payload));
        }
    }
    entries.sort_by_key(|e| e.0);

    let count_hdr = if bigtiff { 8u64 } else { 2u64 };
    let entry_sz = if bigtiff { 20u64 } else { 12u64 };
    let new_table_bytes = count_hdr + (entries.len() as u64) * entry_sz;
    let next_ptr_sz = if bigtiff { 8u64 } else { 4u64 };
    let external_bytes: u64 = entries
        .iter()
        .filter(|e| e.3.len() > inline_cap)
        .map(|e| ((e.3.len() as u64) + 1) & !1)
        .sum();
    let total_bytes = new_table_bytes + next_ptr_sz + external_bytes;
    sync_live_eof(writer, state)?;
    let at_eof = !require_in_place
        && eof_expand.is_some()
        && reuse_slot.is_some_and(|(old_off, slot_end, old_total)| {
            let block_at_eof = old_off > 0
                && slot_end > old_off
                && ((old_total > 0 && old_off + old_total == state.append_pos)
                    || (old_total == 0 && slot_end + next_ptr_sz == state.append_pos));
            let trailing_ok = eof_expand
                .flatten()
                .is_some_and(|ext| ext == state.append_pos);
            block_at_eof || trailing_ok
        });
    let reused_off = reuse_slot
        .filter(|&(old_off, slot_end, old_total)| {
            old_off > 0
                && (at_eof
                    || (slot_end > old_off
                        && new_table_bytes <= slot_end - old_off
                        && (old_total == 0 || total_bytes <= old_total)))
        })
        .map(|(old_off, _, _)| old_off);
    if require_in_place && reused_off.is_none() {
        return Err(TiffCoreError::InvalidValue(
            "cannot relocate sub-directory without parent link",
        ));
    }

    let (ifd_offset, in_place) = match reused_off {
        Some(off) => (off, true),
        None => {
            if state.append_pos % 2 == 1 {
                writer.seek(SeekFrom::Start(state.append_pos))?;
                writer.write_all(&[0])?;
                state.append_pos += 1;
            }
            (state.append_pos, false)
        }
    };

    let mut ext_cursor = ifd_offset + new_table_bytes + next_ptr_sz;
    if ext_cursor % 2 == 1 {
        ext_cursor += 1;
    }
    let mut encoded_offsets = Vec::with_capacity(entries.len());
    for (_, _, _, payload) in &entries {
        if payload.len() <= inline_cap {
            let mut padded = [0u8; 8];
            padded[..payload.len()].copy_from_slice(payload);
            encoded_offsets.push((true, padded, 0u64));
        } else {
            let val_off = ext_cursor;
            writer.seek(SeekFrom::Start(val_off))?;
            writer.write_all(payload)?;
            ext_cursor += payload.len() as u64;
            if ext_cursor % 2 == 1 {
                writer.write_all(&[0])?;
                ext_cursor += 1;
            }
            encoded_offsets.push((false, [0u8; 8], val_off));
        }
    }
    if !in_place || at_eof {
        if state.append_pos < ext_cursor {
            state.append_pos = ext_cursor;
        }
    }
    let mut subifd_slot_offset: Option<u64> = None;
    writer.seek(SeekFrom::Start(ifd_offset))?;
    let next_pos = if bigtiff {
        writer.write_all(&u64_bytes(entries.len() as u64, be))?;
        for (i, ((tag, ty, count, _), (is_inline, inline_bytes, val_off))) in
            entries.iter().zip(encoded_offsets.iter()).enumerate()
        {
            if *tag == 330 {
                subifd_slot_offset = Some(if *is_inline {
                    ifd_offset + 8 + (i as u64) * 20 + 12
                } else {
                    *val_off
                });
            }
            writer.write_all(&u16_bytes(*tag, be))?;
            writer.write_all(&u16_bytes(*ty, be))?;
            writer.write_all(&u64_bytes(*count, be))?;
            if *is_inline {
                writer.write_all(inline_bytes)?;
            } else {
                writer.write_all(&u64_bytes(*val_off, be))?;
            }
        }
        let np = ifd_offset + 8 + (entries.len() as u64) * 20;
        writer.write_all(&u64_bytes(next_ifd, be))?;
        if !in_place {
            state.append_pos = state.append_pos.max(np + 8);
        }
        np
    } else {
        writer.write_all(&u16_bytes(entries.len() as u16, be))?;
        for (i, ((tag, ty, count, _), (is_inline, inline_bytes, val_off))) in
            entries.iter().zip(encoded_offsets.iter()).enumerate()
        {
            if *tag == 330 {
                subifd_slot_offset = Some(if *is_inline {
                    ifd_offset + 2 + (i as u64) * 12 + 8
                } else {
                    *val_off
                });
            }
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
        let np = ifd_offset + 2 + (entries.len() as u64) * 12;
        let next32 = u32::try_from(next_ifd).map_err(|_| {
            TiffCoreError::LimitsExceeded("next IFD offset exceeds 32-bit range".to_string())
        })?;
        writer.write_all(&u32_bytes(next32, be))?;
        if !in_place {
            state.append_pos = state.append_pos.max(np + 4);
        }
        np
    };
    Ok((ifd_offset, next_pos, subifd_slot_offset, in_place, total_bytes))
}

/// Estimate allocation sizes for an IFD write (`(table_bytes, per_tag_payload_bytes)`)
/// so `OpenOptions` single/cumulated memory limits apply cleanly to write paths.
pub(crate) fn estimate_ifd_alloc_sizes(
    state: &TiffWriteState,
    info: &DirectoryInfo,
    geometry: &ImageGeometry,
) -> (u64, Vec<u64>) {
    let mut tags = state.tags.clone();
    ensure_mandatory_tags(&mut tags, state, info, geometry);
    let bigtiff = state.mode.bigtiff;
    let be = state.mode.big_endian;
    let mut payloads = Vec::with_capacity(tags.len());
    for (&tag_id, val) in &tags {
        if let Some((_, _, payload)) = encode_tag_payload_with_type(tag_id, val, TiffDataType::Any, be, bigtiff) {
            payloads.push(payload.len() as u64);
        }
    }
    let table = (payloads.len() as u64).saturating_mul(if bigtiff { 20 } else { 12 });
    (table, payloads)
}

/// Serialize the current main directory and update the TIFF IFD chain.
#[allow(clippy::too_many_arguments)]
pub(crate) fn write_ifd<W: Read + Write + Seek>(
    writer: &mut W,
    state: &mut TiffWriteState,
    registry: &FieldRegistry,
    custom_fields: &[FieldInfo],
    info: &DirectoryInfo,
    geometry: &ImageGeometry,
    advance_dir: bool,
    allow_in_place: bool,
) -> CoreResult<()> {
    let bigtiff = state.mode.bigtiff;
    let be = state.mode.big_endian;

    if let Some((sub_off, sub_slot_end, sub_slot_bytes)) = state.active_sub_dir {
        if !allow_in_place {
            state.dirty = false;
            state.active_sub_dir = None;
            return Err(TiffCoreError::InvalidValue(
                "cannot relocate sub-directory without parent link",
            ));
        }
        let mut tags = state.tags.clone();
        ensure_mandatory_tags(&mut tags, state, info, geometry);
        let next_ifd = read_link_target(writer, sub_slot_end, be, bigtiff).unwrap_or(0);
        let res = serialize_ifd_block(
            writer,
            state,
            &tags,
            registry,
            custom_fields,
            next_ifd,
            Some((sub_off, sub_slot_end, sub_slot_bytes)),
            None,
            true,
        );
        let (ifd_offset, _next_pos, _, _, total_bytes) = match res {
            Ok(v) => v,
            Err(e) => {
                state.dirty = false;
                state.active_sub_dir = None;
                return Err(e);
            }
        };
        writer.flush()?;
        state.custom_slots.insert(ifd_offset, (sub_slot_end, total_bytes));
        if advance_dir {
            state.reset_for_next_dir();
            state.dir_index = u32::MAX;
        } else {
            state.active_sub_dir = Some((ifd_offset, sub_slot_end, total_bytes));
            state.dirty = false;
        }
        return Ok(());
    }

    if let Some(mut sub) = state.pending_subifds.take() {
        let mut tags = state.tags.clone();
        ensure_mandatory_tags(&mut tags, state, info, geometry);
        let (ifd_offset, next_pos, _, _, total_bytes) =
            serialize_ifd_block(writer, state, &tags, registry, custom_fields, 0, None, None, false)?;
        state.custom_slots.insert(ifd_offset, (next_pos, total_bytes));
        let stride = if bigtiff { 8u64 } else { 4u64 };
        let patch_pos = sub.slot_file_offset + (sub.written as u64) * stride;
        write_link(writer, patch_pos, ifd_offset, be, bigtiff)?;
        writer.flush()?;
        if sub.written < sub.offsets.len() {
            sub.offsets[sub.written] = ifd_offset;
        }
        if let Some(parent) = state.dir_records.get_mut(sub.parent_idx) {
            parent.tags.insert(330, TagValue::U64Slice(sub.offsets.clone()));
        }
        if advance_dir {
            sub.written += 1;
            if sub.written < sub.total {
                state.pending_subifds = Some(sub);
            }
            state.reset_for_next_dir();
        } else {
            state.pending_subifds = Some(sub);
            state.dirty = false;
        }
        state.dir_index = 0;
        return Ok(());
    }

    let (cur_link, preserved_next, existing_idx, reuse_slot, eof_expand, prev_allow_eof) =
        if let Some(idx) = state.active_existing_dir {
            let rec = &state.dir_records[idx];
            let reuse = allow_in_place.then_some((rec.ifd_offset, rec.slot_end, rec.slot_bytes));
            let expand = (rec.allow_eof_expand && allow_in_place).then_some(rec.trailing_extent);
            let live_next = if rec.next_ifd_offset == 0 && rec.slot_end > 0 {
                read_link_target(writer, rec.slot_end, be, bigtiff).unwrap_or(0)
            } else {
                rec.next_ifd_offset
            };
            (
                rec.link_pos,
                live_next,
                Some(idx),
                reuse,
                expand,
                rec.allow_eof_expand,
            )
        } else if let Some(old_link) = state.flushed_link_pos.take() {
            (old_link, 0, None, None, None, false)
        } else {
            (state.prev_next_ifd_pos, 0, None, None, None, false)
        };

    let mut tags = state.tags.clone();
    ensure_mandatory_tags(&mut tags, state, info, geometry);

    let (ifd_offset, next_pos, subifd_slot_opt, in_place, total_bytes) = serialize_ifd_block(
        writer,
        state,
        &tags,
        registry,
        custom_fields,
        preserved_next,
        reuse_slot,
        eof_expand,
        false,
    )?;
    if !in_place {
        write_link(writer, cur_link, ifd_offset, be, bigtiff)?;
    }
    writer.flush()?;

    let slot_end = match existing_idx {
        Some(idx) if in_place => state.dir_records[idx].slot_end.max(next_pos),
        _ => next_pos,
    };
    state.custom_slots.insert(ifd_offset, (slot_end, total_bytes));
    let keep_eof_expand = existing_idx.is_some()
        && advance_dir
        && in_place
        && prev_allow_eof
        && (ifd_offset + total_bytes == state.append_pos);
    let new_rec = WrittenDirRecord {
        link_pos: cur_link,
        ifd_offset,
        next_link_pos: next_pos,
        slot_end,
        slot_bytes: total_bytes,
        next_ifd_offset: preserved_next,
        tags: state.tags.clone(),
        strile_offsets: state.strile_offsets.clone(),
        strile_counts: state.strile_counts.clone(),
        striles_ready: state.striles_ready,
        deferred_striles: state.deferred_striles,
        allow_eof_expand: keep_eof_expand,
        trailing_extent: None,
    };

    let written_dir_idx = if let Some(idx) = existing_idx {
        if !in_place && idx > 0 {
            state.dir_records[idx - 1].next_ifd_offset = ifd_offset;
        }
        state.dir_records[idx] = new_rec;
        if idx + 1 < state.dir_records.len() {
            state.dir_records[idx + 1].link_pos = next_pos;
        } else {
            state.prev_next_ifd_pos = next_pos;
        }
        idx
    } else {
        let idx = state.dir_records.len();
        if idx > 0 {
            state.dir_records[idx - 1].next_ifd_offset = ifd_offset;
        }
        state.dir_records.push(new_rec);
        state.prev_next_ifd_pos = next_pos;
        if !advance_dir {
            state.active_existing_dir = Some(idx);
        }
        idx
    };

    if advance_dir {
        if let (Some(slot_off), Some(sub_vals)) =
            (subifd_slot_opt, tags.get(&330).and_then(TagValue::as_u64_slice))
        {
            if existing_idx.is_none() && !sub_vals.is_empty() {
                state.pending_subifds = Some(PendingSubIfds {
                    parent_idx: written_dir_idx,
                    slot_file_offset: slot_off,
                    total: sub_vals.len(),
                    written: 0,
                    offsets: vec![0; sub_vals.len()],
                });
            }
        }
        state.reset_for_next_dir();
        state.dir_index = written_dir_idx as u32;
    } else {
        state.dir_index = written_dir_idx as u32;
        state.flushed_link_pos = Some(cur_link);
        state.dirty = false;
    }
    Ok(())
}

/// Serialize a standalone custom / EXIF / GPS directory (no main-chain link
/// update, no mandatory image tags) and return its file offset.
pub(crate) fn write_custom_ifd<W: Read + Write + Seek>(
    writer: &mut W,
    state: &mut TiffWriteState,
    registry: &FieldRegistry,
    custom_fields: &[FieldInfo],
) -> CoreResult<u64> {
    let tags = state.tags.clone();
    let reuse_slot = state.active_custom_offset.map(|off| {
        let (slot_end, slot_bytes) = state.custom_slots.get(&off).copied().unwrap_or((0, 0));
        (off, slot_end, slot_bytes)
    });
    let eof_expand = (state.custom_allow_eof_expand && reuse_slot.is_some()).then_some(None);
    let (ifd_offset, next_pos, _, in_place, total_bytes) =
        serialize_ifd_block(writer, state, &tags, registry, custom_fields, 0, reuse_slot, eof_expand, false)?;
    let slot_end = if in_place {
        reuse_slot.map(|r| r.1.max(next_pos)).unwrap_or(next_pos)
    } else {
        next_pos
    };
    state.custom_slots.insert(ifd_offset, (slot_end, total_bytes));
    writer.flush()?;
    state.reset_for_next_dir();
    state.dir_index = u32::MAX;
    Ok(ifd_offset)
}

fn ensure_mandatory_tags(
    tags: &mut BTreeMap<u32, TagValue>,
    state: &TiffWriteState,
    info: &DirectoryInfo,
    geometry: &ImageGeometry,
) {
    let spp = info.samples_per_pixel.max(1);
    if matches!(info.compression, 34676 | 34677) {
        let log_spp = if info.photometric == Some(32844) { 1usize } else { 3usize };
        tags.insert(258, TagValue::U16Slice(vec![16; log_spp]));
        tags.insert(277, TagValue::U16(log_spp as u16));
        tags.insert(339, TagValue::U16Slice(vec![2; log_spp]));
    } else if info.compression == 32909 {
        tags.insert(258, TagValue::U16Slice(vec![8; spp as usize]));
        tags.insert(339, TagValue::U16Slice(vec![1; spp as usize]));
    } else if !tags.contains_key(&258) {
        tags.insert(258, TagValue::U16Slice(vec![info.bits_per_sample_scalar(); spp as usize]));
    } else if spp > 1 {
        if let Some(TagValue::U16(b)) = tags.get(&258).cloned() {
            tags.insert(258, TagValue::U16Slice(vec![b; spp as usize]));
        }
    }
    if !matches!(info.compression, 32909 | 34676 | 34677) && spp > 1 {
        if let Some(TagValue::U16(sf)) = tags.get(&339).cloned() {
            tags.insert(339, TagValue::U16Slice(vec![sf; spp as usize]));
        }
    }
    tags.entry(259).or_insert(TagValue::U16(info.compression));
    if tags.contains_key(&256) && tags.contains_key(&257) && !tags.contains_key(&262) {
        tags.insert(262, TagValue::U16(if spp >= 3 { 2 } else { 1 }));
    }
    if !tags.contains_key(&277) {
        tags.insert(277, TagValue::U16(spp));
    }
    if !tags.contains_key(&284) && spp > 1 {
        tags.insert(284, TagValue::U16(info.planar_config));
    }
    if info.compression == 7 && info.photometric == Some(6) && !tags.contains_key(&530) {
        tags.insert(530, TagValue::U16Slice(vec![1, 1]));
    }

    let has_tile_dims = tags.contains_key(&322) || tags.contains_key(&323);
    let defer_dummy = state.deferred_striles && state.strile_offsets.iter().all(|&x| x == 0);
    if has_tile_dims {
        let (offs, cnts) = if defer_dummy {
            (Vec::new(), Vec::new())
        } else {
            let expected = geometry.number_of_tiles() as usize;
            sized_striles(&state.strile_offsets, &state.strile_counts, expected)
        };
        tags.insert(324, TagValue::U64Slice(offs));
        tags.insert(325, TagValue::U64Slice(cnts));
        tags.remove(&273);
        tags.remove(&278);
        tags.remove(&279);
    } else {
        if info.rows_per_strip != u32::MAX {
            tags.entry(278).or_insert(TagValue::U32(info.rows_per_strip));
        }
        let (offs, cnts) = if defer_dummy {
            (Vec::new(), Vec::new())
        } else {
            let expected = geometry.number_of_strips().max(1) as usize;
            sized_striles(&state.strile_offsets, &state.strile_counts, expected)
        };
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

fn encode_tag_payload_with_type(
    tag: u32,
    val: &TagValue,
    field_ty: TiffDataType,
    be: bool,
    bigtiff: bool,
) -> Option<(u16, u64, Vec<u8>)> {

    // Strile offsets/counts: deferred dummy `(0, 0, 0)`, SHORT/LONG when values fit
    // (matching C libtiff's WriteAsLong4/16 behavior so 2-strip/tile BigTIFF arrays fit inline),
    // or LONG8 for BigTIFF offsets / > u32::MAX counts.
    if matches!(tag, 273 | 279 | 324 | 325) {
        let vals = val.as_u64_slice().unwrap_or_default();
        if vals.is_empty() {
            return Some((0, 0, Vec::new()));
        }
        if matches!(tag, 279 | 325) {
            if vals.iter().all(|&x| x <= u64::from(u16::MAX)) {
                let mut buf = Vec::with_capacity(vals.len() * 2);
                for &x in &vals {
                    buf.extend_from_slice(&u16_bytes(x as u16, be));
                }
                return Some((3, vals.len() as u64, buf));
            }
            if vals.iter().all(|&x| x <= u64::from(u32::MAX)) {
                let mut buf = Vec::with_capacity(vals.len() * 4);
                for &x in &vals {
                    buf.extend_from_slice(&u32_bytes(x as u32, be));
                }
                return Some((4, vals.len() as u64, buf));
            }
        }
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

fn read_u16_endian(b: &[u8], be: bool) -> u16 {
    let a: [u8; 2] = [b[0], b[1]];
    if be { u16::from_be_bytes(a) } else { u16::from_le_bytes(a) }
}

fn read_u32_endian(b: &[u8], be: bool) -> u32 {
    let a: [u8; 4] = [b[0], b[1], b[2], b[3]];
    if be { u32::from_be_bytes(a) } else { u32::from_le_bytes(a) }
}

fn read_u64_endian(b: &[u8], be: bool) -> u64 {
    let a: [u8; 8] = [b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]];
    if be { u64::from_be_bytes(a) } else { u64::from_le_bytes(a) }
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

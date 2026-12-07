//! RGBA conversion (`TIFFReadRGBAImage[Oriented]`, `TIFFReadRGBAStrip`,
//! `TIFFReadRGBATile`) producing libtiff's packed `u32` pixels:
//! `u32::from_le_bytes([r, g, b, a])` (little-endian bytes `[R, G, B, A]`,
//! i.e. `0xAABBGGRR`), exactly as in C `tif_getimage.c` memory layout.
//!
//! Conversions follow upstream `tif_getimage.c` / `tif_color.c`:
//! grey scaling/inversion, 16-to-8 mapping `(v + 128) / 257` for colour
//! samples (grey-16 uses the high byte), palette colour-map entries
//! shifted by 8, CMYK `(255-c)*(255-k)/255`, BT.601 YCbCr via libtiff's
//! fixed-point tables, and unassociated-alpha premultiplication
//! `(c * a + 127) / 255` (associated/unspecified alpha passes through,
//! matching the C oracle). 32-bit samples (beyond C's
//! `TIFFRGBAImageOK`) are scaled by `v * 255 / u32::MAX`.
//!
//! Orientation follows C `setorientation`: requested orientation groups
//! 5-8 (`LEFTTOP` etc.) behave as 1-4, and the flip applied is the XOR
//! between the file's orientation corner and the requested corner.

use std::io::{Read, Seek};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

use crate::decode::{decode_chunk_with_spec, unpack_packed_ycbcr, ChunkMode, TiffDocument};
use crate::error::{CoreResult, TiffCoreError};

/// `ORIENTATION_TOPLEFT`.
pub const ORIENTATION_TOPLEFT: u16 = 1;
/// `ORIENTATION_TOPRIGHT`.
pub const ORIENTATION_TOPRIGHT: u16 = 2;
/// `ORIENTATION_BOTRIGHT`.
pub const ORIENTATION_BOTRIGHT: u16 = 3;
/// `ORIENTATION_BOTLEFT` (the `TIFFReadRGBAImage` default).
pub const ORIENTATION_BOTLEFT: u16 = 4;
/// `ORIENTATION_LEFTTOP`.
pub const ORIENTATION_LEFTTOP: u16 = 5;
/// `ORIENTATION_RIGHTTOP`.
pub const ORIENTATION_RIGHTTOP: u16 = 6;
/// `ORIENTATION_RIGHTBOT`.
pub const ORIENTATION_RIGHTBOT: u16 = 7;
/// `ORIENTATION_LEFTBOT`.
pub const ORIENTATION_LEFTBOT: u16 = 8;

/// Whether the current directory can be read through the RGBA API
/// (C `TIFFRGBAImageOK`).
pub fn rgba_image_ok<R: Read + Seek>(doc: &TiffDocument<R>) -> Result<(), String> {
    let info = doc.info();
    if info.width == 0 || info.height == 0 {
        return Err("image has zero width or height".to_string());
    }
    if !matches!(info.planar_config, 1 | 2) {
        return Err(format!(
            "unsupported planar configuration {}",
            info.planar_config
        ));
    }
    let bps = info.bits_per_sample_scalar();
    if bps == 0 || bps > 32 {
        return Err(format!("unsupported bits per sample {bps}"));
    }
    let spp = info.samples_per_pixel;
    match info.photometric.unwrap_or(1) {
        0 | 1 => {
            if spp == 0 {
                return Err("gray image with no samples".to_string());
            }
        }
        2 => {
            if spp < 3 {
                return Err(format!("RGB image with {spp} samples per pixel"));
            }
        }
        3 => {
            if spp == 0 {
                return Err("palette image with no samples".to_string());
            }
            if info.colormap.is_empty() {
                return Err("palette image without a ColorMap".to_string());
            }
            if bps > 16 {
                return Err("palette index wider than 16 bits".to_string());
            }
        }
        5 => {
            if spp < 4 {
                return Err(format!("CMYK image with {spp} samples per pixel"));
            }
        }
        6 => {
            if spp < 3 {
                return Err(format!("YCbCr image with {spp} samples per pixel"));
            }
        }
        32844 => {
            if spp == 0 {
                return Err("LogL image with no samples".to_string());
            }
        }
        32845 => {
            if spp < 3 {
                return Err(format!("LogLuv image with {spp} samples per pixel"));
            }
        }
        other => return Err(format!("unsupported photometric interpretation {other}")),
    }
    Ok(())
}

struct Ctx {
    photometric: u16,
    spp: usize,
    bps: Vec<u16>,
    sample_format: Vec<u16>,
    colormap: Vec<u16>,
    color_channels: usize,
    /// First `ExtraSamples` value, when the tag is present.
    extras_first: Option<u16>,
    /// Whether an alpha sample is present in `samples` (per C put
    /// routine selection; see `convert_pixel`).
    has_alpha: bool,
    ycbcr: Option<YcbcrTables>,
}

impl Ctx {
    fn from_doc<R: Read + Seek>(doc: &TiffDocument<R>) -> Self {
        let info = doc.info();
        let photometric = info.photometric.unwrap_or(1);
        let color_channels = match photometric {
            2 | 6 | 32845 => 3,
            5 => 4,
            _ => 1,
        };
        let extras_first = info.extra_samples.first().copied();
        // Alpha-sample recognition follows libtiff's per-photometric put
        // routines (verified against the C oracle with crafted files):
        // grey uses alpha only for ExtraSamples 1/2, RGB uses the fourth
        // sample whenever present, palette and CMYK ignore extra samples.
        let has_alpha = match photometric {
            0 | 1 => matches!(extras_first, Some(1) | Some(2)) && info.samples_per_pixel > 1,
            2 | 6 => info.samples_per_pixel as usize > color_channels,
            _ => false,
        };
        let luma = match doc.get_field(529) {
            Some(crate::tags::TagValue::F32Slice(v)) if v.len() >= 3 => [v[0], v[1], v[2]],
            Some(crate::tags::TagValue::F64Slice(v)) if v.len() >= 3 => {
                [v[0] as f32, v[1] as f32, v[2] as f32]
            }
            _ => [0.299, 0.587, 0.114],
        };
        Ctx {
            photometric,
            spp: info.samples_per_pixel as usize,
            bps: info.bits_per_sample.clone(),
            sample_format: info.sample_format.clone(),
            colormap: info.colormap.clone(),
            color_channels,
            extras_first,
            has_alpha,
            ycbcr: if photometric == 6 {
                Some(YcbcrTables::new(
                    info.reference_black_white
                        .unwrap_or([0.0, 255.0, 128.0, 255.0, 128.0, 255.0]),
                    luma,
                ))
            } else {
                None
            },
        }
    }

    fn bps_at(&self, sample: usize) -> u16 {
        self.bps
            .get(sample)
            .copied()
            .or_else(|| self.bps.first().copied())
            .unwrap_or(1)
    }

    fn format_at(&self, sample: usize) -> u16 {
        self.sample_format
            .get(sample)
            .copied()
            .or_else(|| self.sample_format.first().copied())
            .unwrap_or(1)
    }

    fn scale_color(&self, raw: u64, sample: usize) -> u32 {
        scale_sample(raw, self.bps_at(sample), self.format_at(sample), false)
    }

    fn scale_gray(&self, raw: u64, sample: usize) -> u32 {
        scale_sample(raw, self.bps_at(sample), self.format_at(sample), true)
    }
}

/// Scale one raw sample to 8 bits following libtiff's maps.
fn scale_sample(raw: u64, bps: u16, sample_format: u16, gray: bool) -> u32 {
    match sample_format {
        3 => {
            let v = match bps {
                16 => f64::from(half::f16::from_bits(raw as u16).to_f32()),
                64 => f64::from_bits(raw),
                _ => f64::from(f32::from_bits(raw as u32)),
            };
            let v = v.clamp(0.0, 1.0) * 255.0;
            (v + 0.5) as u32
        }
        2 => {
            // Signed integer samples are treated by libtiff's put
            // routines as their raw bit patterns (the 8/16-bit maps are
            // built over the unsigned range), so fall through to the
            // unsigned scaling below.
            scale_unsigned(raw, bps, gray)
        }
        _ => scale_unsigned(raw, bps, gray),
    }
}

fn scale_unsigned(raw: u64, bps: u16, gray: bool) -> u32 {
    match bps {
        0 => 0,
        1..=8 => {
            let range = ((1u64 << bps) - 1).max(1);
            ((raw * 255) / range) as u32
        }
        16 => {
            if gray {
                (raw >> 8) as u32
            } else {
                ((raw + 128) / 257) as u32
            }
        }
        32 => ((raw * 255) / u64::from(u32::MAX)) as u32,
        64 => ((raw as u128 * 255) / u128::from(u64::MAX)) as u32,
        _ => {
            if bps < 32 {
                let range = (1u64 << bps) - 1;
                ((raw * 255) / range.max(1)) as u32
            } else {
                ((raw as u128 * 255) / ((1u128 << bps) - 1)) as u32
            }
        }
    }
}

fn premult(c: u32, a: u32) -> u32 {
    (c * a + 127) / 255
}

/// Fixed-point YCbCr tables mirroring `TIFFYCbCrToRGBInit`/`TIFFYCbCrtoRGB`.
struct YcbcrTables {
    cr_r: [i32; 256],
    cb_b: [i32; 256],
    cr_g: [i32; 256],
    cb_g: [i32; 256],
    y_tab: [i32; 256],
}

fn code2v(c: i32, rb: f32, rw: f32, cr: f32) -> f32 {
    let denom = if (rw - rb).abs() < f32::EPSILON {
        1.0f32
    } else {
        rw - rb
    };
    ((c - rb as i32) as f32 * cr) / denom
}

fn clampw(v: f32, lo: f32, hi: f32) -> f32 {
    if v < lo {
        lo
    } else if v > hi {
        hi
    } else {
        v
    }
}

impl YcbcrTables {
    fn new(ref_black_white: [f32; 6], luma: [f32; 3]) -> Self {
        const SHIFT: u32 = 16;
        fn fix(x: f32) -> i32 {
            (f64::from(x) * f64::from(1u32 << SHIFT) + 0.5) as i32
        }
        // Luma coefficients from TIFFTAG_YCBCRCOEFFICIENTS (529) when
        // present, else the BT.601 defaults used by libtiff.
        let (luma_red, luma_green, luma_blue) = (luma[0], luma[1], luma[2]);
        let f1 = 2.0 - 2.0 * luma_red;
        let d1 = fix(clampw(f1, 0.0, 2.0));
        let f2 = luma_red * f1 / luma_green;
        let d2 = -fix(clampw(f2, 0.0, 2.0));
        let f3 = 2.0 - 2.0 * luma_blue;
        let d3 = fix(clampw(f3, 0.0, 2.0));
        let f4 = luma_blue * f3 / luma_green;
        let d4 = -fix(clampw(f4, 0.0, 2.0));
        let rbw = ref_black_white;
        let mut t = YcbcrTables {
            cr_r: [0; 256],
            cb_b: [0; 256],
            cr_g: [0; 256],
            cb_g: [0; 256],
            y_tab: [0; 256],
        };
        for (i, slot) in t.cr_r.iter_mut().enumerate() {
            let x = i as i32 - 128;
            let cr = clampw(code2v(x, rbw[4] - 128.0, rbw[5] - 128.0, 127.0), -4096.0, 4096.0) as i32;
            let cb = clampw(code2v(x, rbw[2] - 128.0, rbw[3] - 128.0, 127.0), -4096.0, 4096.0) as i32;
            *slot = (d1 * cr + 32768) >> SHIFT;
            t.cb_b[i] = (d3 * cb + 32768) >> SHIFT;
            t.cr_g[i] = d2 * cr;
            t.cb_g[i] = d4 * cb + 32768;
            t.y_tab[i] = clampw(code2v(x + 128, rbw[0], rbw[1], 255.0), -4096.0, 4096.0) as i32;
        }
        t
    }

    fn convert(&self, y: u32, cb: u32, cr: u32) -> (u32, u32, u32) {
        let clamp = |v: i32| v.clamp(0, 255) as u32;
        let r = clamp(self.y_tab[y as usize] + self.cr_r[cr as usize]);
        let g = clamp(
            self.y_tab[y as usize]
                + ((self.cb_g[cb as usize] + self.cr_g[cr as usize]) >> 16),
        );
        let b = clamp(self.y_tab[y as usize] + self.cb_b[cb as usize]);
        (r, g, b)
    }
}

/// Convert interleaved 8-bit `YCbCr` triples in place to `RGB`.
pub(crate) fn ycbcr_to_rgb_in_place(buf: &mut [u8], ref_black_white: [f32; 6], luma: [f32; 3]) {
    let tables = YcbcrTables::new(ref_black_white, luma);
    for px in buf.chunks_exact_mut(3) {
        let (r, g, b) = tables.convert(u32::from(px[0]), u32::from(px[1]), u32::from(px[2]));
        px[0] = r as u8;
        px[1] = g as u8;
        px[2] = b as u8;
    }
}

fn pack(r: u32, g: u32, b: u32, a: u32) -> u32 {
    u32::from_le_bytes([
        r as u8,
        g as u8,
        b as u8,
        a as u8,
    ])
}

fn convert_pixel(ctx: &Ctx, samples: &[u64]) -> CoreResult<u32> {
    let get = |i: usize| -> u64 { samples.get(i).copied().unwrap_or(0) };
    let alpha = |ctx: &Ctx| -> u32 {
        if ctx.has_alpha {
            ctx.scale_color(get(ctx.color_channels), ctx.color_channels)
        } else {
            255
        }
    };
    let finish = |ctx: &Ctx, mut rgb: (u32, u32, u32)| -> u32 {
        let a = alpha(ctx);
        // Unassociated alpha (ExtraSamples=2) premultiplies in the C
        // RGB/YCbCr put routines; grey alpha routines pass through.
        if ctx.has_alpha && ctx.extras_first == Some(2) && ctx.photometric != 0 && ctx.photometric != 1 {
            rgb.0 = premult(rgb.0, a);
            rgb.1 = premult(rgb.1, a);
            rgb.2 = premult(rgb.2, a);
        }
        pack(rgb.0, rgb.1, rgb.2, a)
    };
    match ctx.photometric {
        0 | 1 => {
            let mut gray = ctx.scale_gray(get(0), 0);
            if ctx.photometric == 0 {
                gray = 255 - gray;
            }
            Ok(finish(ctx, (gray, gray, gray)))
        }
        2 => {
            let r = ctx.scale_color(get(0), 0);
            let g = ctx.scale_color(get(1), 1);
            let b = ctx.scale_color(get(2), 2);
            Ok(finish(ctx, (r, g, b)))
        }
        3 => {
            let bps = ctx.bps_at(0);
            let ncolors = if bps >= 16 { 65536usize } else { 1usize << bps };
            let idx = get(0) as usize;
            if idx >= ncolors || ctx.colormap.len() < 3 * ncolors {
                return Err(TiffCoreError::Decode(format!(
                    "palette index {idx} out of range (colormap has {} entries)",
                    ctx.colormap.len() / 3
                )));
            }
            let r = u32::from(ctx.colormap[idx] >> 8);
            let g = u32::from(ctx.colormap[ncolors + idx] >> 8);
            let b = u32::from(ctx.colormap[2 * ncolors + idx] >> 8);
            Ok(finish(ctx, (r, g, b)))
        }
        5 => {
            let c = ctx.scale_color(get(0), 0);
            let m = ctx.scale_color(get(1), 1);
            let y = ctx.scale_color(get(2), 2);
            let k = ctx.scale_color(get(3), 3);
            let r = (255 - c) * (255 - k) / 255;
            let g = (255 - m) * (255 - k) / 255;
            let b = (255 - y) * (255 - k) / 255;
            Ok(finish(ctx, (r, g, b)))
        }
        6 => {
            let y = ctx.scale_color(get(0), 0);
            let cb = ctx.scale_color(get(1), 1);
            let cr = ctx.scale_color(get(2), 2);
            let tables = ctx
                .ycbcr
                .as_ref()
                .ok_or_else(|| TiffCoreError::Decode("missing YCbCr tables".to_string()))?;
            let rgb = tables.convert(y, cb, cr);
            Ok(finish(ctx, rgb))
        }
        32844 => {
            let lum = crate::codecs_ext::logl16_to_y(i32::from((get(0) as u16) as i16));
            let g = if lum <= 0.0 {
                0
            } else if lum >= 1.0 {
                255
            } else {
                (256.0 * lum.sqrt()) as u32
            };
            Ok(finish(ctx, (g, g, g)))
        }
        32845 => {
            let l16 = (get(0) as u16) as i16;
            let u15 = (get(1) as u16) as i16;
            let v15 = (get(2) as u16) as i16;
            let [r, g, b] = crate::codecs_ext::luv48_to_rgb24(l16, u15, v15);
            Ok(finish(ctx, (u32::from(r), u32::from(g), u32::from(b))))
        }
        other => Err(TiffCoreError::Decode(format!(
            "unsupported photometric interpretation {other}"
        ))),
    }
}

/// Corner of an orientation value: (is_bottom, is_right). Groups 5-8
/// share the corners of 1-4, as in C `setorientation`.
fn orientation_corner(o: u16) -> Option<(bool, bool)> {
    match o {
        1 | 5 => Some((false, false)),
        2 | 6 => Some((false, true)),
        3 | 7 => Some((true, true)),
        4 | 8 => Some((true, false)),
        _ => None,
    }
}

/// Extract raw samples (one u64 per sample) from a decoded chunk.
fn extract_samples(
    data: &[u8],
    chunk_w: u32,
    chunk_h: u32,
    spp_chunk: usize,
    bps: u16,
) -> CoreResult<Vec<u64>> {
    let npix = chunk_w as usize * chunk_h as usize;
    let mut out = vec![0u64; npix * spp_chunk];
    if bps < 8 {
        // Rows are padded to a byte boundary in the encoded data.
        let row_bits = (chunk_w as usize * spp_chunk * bps as usize).div_ceil(8) * 8;
        let mask = ((1u32 << bps) - 1) as u64;
        for y in 0..chunk_h as usize {
            for i in 0..(chunk_w as usize * spp_chunk) {
                let bitpos = y * row_bits + i * bps as usize;
                let byte = bitpos / 8;
                let Some(&b) = data.get(byte) else { continue };
                let shift = 8 - bps as usize - (bitpos % 8);
                out[y * chunk_w as usize * spp_chunk + i] =
                    ((u32::from(b) >> shift) as u64) & mask;
            }
        }
        return Ok(out);
    }
    if bps % 8 != 0 {
        return Err(TiffCoreError::Decode(format!(
            "unsupported bits per sample {bps} for RGBA"
        )));
    }
    let bytes_per = (bps / 8) as usize;
    for (i, slot) in out.iter_mut().enumerate() {
        let off = i * bytes_per;
        if off + bytes_per > data.len() {
            break;
        }
        let mut v: u64 = 0;
        for (j, &byte) in data[off..off + bytes_per].iter().enumerate() {
            v |= u64::from(byte) << (8 * j);
        }
        *slot = v;
    }
    Ok(out)
}

struct ChunkGeom {
    chunk_w: u32,
    chunk_h: u32,
    spp_chunk: usize,
}

fn chunk_geom<R: Read + Seek>(doc: &TiffDocument<R>, chunk_index: u32, is_tile: bool) -> CoreResult<ChunkGeom> {
    let info = doc.info();
    let spp_chunk = if info.planar_config == 2 {
        1
    } else {
        info.samples_per_pixel as usize
    };
    if is_tile {
        Ok(ChunkGeom {
            chunk_w: info.tile_width,
            chunk_h: info.tile_length,
            spp_chunk,
        })
    } else {
        let eff = info.effective_rows_per_strip();
        if eff == 0 {
            return Err(TiffCoreError::InvalidArgument(
                "rowsperstrip is zero".to_string(),
            ));
        }
        let per_plane = strips_per_plane_of(info);
        let in_plane = if per_plane == 0 {
            chunk_index
        } else {
            chunk_index % per_plane
        };
        let start = in_plane.saturating_mul(eff);
        let rows = eff.min(info.height.saturating_sub(start));
        Ok(ChunkGeom {
            chunk_w: info.width,
            chunk_h: rows,
            spp_chunk,
        })
    }
}

fn strips_per_plane_of(info: &crate::decode::DirectoryInfo) -> u32 {
    let eff = info.effective_rows_per_strip();
    if eff == 0 || info.height == 0 {
        0
    } else {
        info.height.div_ceil(eff)
    }
}

/// Decode one chunk and extract its samples (handling packed YCbCr).
fn chunk_samples<R: Read + Seek>(
    doc: &mut TiffDocument<R>,
    chunk_index: u32,
    is_tile: bool,
) -> CoreResult<Vec<u64>> {
    let geom = chunk_geom(doc, chunk_index, is_tile)?;
    let info = doc.info().clone();
    let bps = info.bits_per_sample_scalar();
    let packed_ycbcr = info.photometric == Some(6)
        && info.planar_config == 1
        && info.samples_per_pixel == 3
        && info.ycbcr_subsampling != [1, 1]
        && info.ycbcr_subsampling[0] != 0
        && info.ycbcr_subsampling[1] != 0;
    let mut data = doc.decode_encoded_chunk(chunk_index, is_tile, ChunkMode::RgbaSamples)?;
    let spp_chunk = geom.spp_chunk;
    if packed_ycbcr && info.compression != 7 {
        if bps != 8 {
            return Err(TiffCoreError::Decode(
                "packed YCbCr RGBA requires 8-bit samples".to_string(),
            ));
        }
        data = unpack_packed_ycbcr(
            &data,
            geom.chunk_w,
            geom.chunk_h,
            info.ycbcr_subsampling[0],
            info.ycbcr_subsampling[1],
        );
    }
    extract_samples(&data, geom.chunk_w, geom.chunk_h, spp_chunk.max(1), bps)
}

/// Collect all chunk samples into a flat `w*h*spp` array (source order,
/// row 0 = first stored row).
fn collect_all_samples<R: Read + Seek>(
    doc: &mut TiffDocument<R>,
    stop_on_error: bool,
) -> CoreResult<Vec<u64>> {
    let info = doc.info().clone();
    let spp = info.samples_per_pixel as usize;
    let total = u64::from(info.width)
        .checked_mul(u64::from(info.height))
        .and_then(|n| n.checked_mul(spp as u64))
        .and_then(|n| n.checked_mul(8))
        .ok_or_else(|| TiffCoreError::LimitsExceeded("sample buffer overflow".to_string()))?;
    doc.check_alloc(total)?;
    let mut samples = vec![0u64; info.width as usize * info.height as usize * spp];
    let is_tile = info.is_tiled;
    let nchunks = if is_tile {
        info.tile_offsets.len()
    } else {
        info.strip_offsets.len()
    };
    let planar = info.planar_config == 2;
    let eff = info.effective_rows_per_strip();
    let per_plane_strips = strips_per_plane_of(&info);
    let tiles_across = if info.tile_width > 0 {
        info.width.div_ceil(info.tile_width)
    } else {
        1
    };
    let tiles_down = if info.tile_length > 0 {
        info.height.div_ceil(info.tile_length)
    } else {
        1
    };
    let tiles_per_plane = tiles_across * tiles_down;
    for idx in 0..nchunks as u32 {
        let res = chunk_samples(doc, idx, is_tile);
        let chunk = match res {
            Ok(c) => c,
            Err(e) => {
                if stop_on_error {
                    return Err(e);
                }
                continue;
            }
        };
        let geom = chunk_geom(doc, idx, is_tile)?;
        let spp_chunk = geom.spp_chunk.max(1);
        let (plane, x0, y0) = if is_tile {
            let plane = if planar && tiles_per_plane > 0 {
                idx / tiles_per_plane
            } else {
                0
            };
            let in_plane = if tiles_per_plane > 0 {
                idx % tiles_per_plane
            } else {
                idx
            };
            let tx = in_plane % tiles_across.max(1);
            let ty = in_plane / tiles_across.max(1);
            (
                plane as usize,
                tx.saturating_mul(info.tile_width),
                ty.saturating_mul(info.tile_length),
            )
        } else {
            let plane = if planar && per_plane_strips > 0 {
                idx / per_plane_strips
            } else {
                0
            };
            let in_plane = if per_plane_strips > 0 {
                idx % per_plane_strips
            } else {
                idx
            };
            (plane as usize, 0, in_plane.saturating_mul(eff))
        };
        for cy in 0..geom.chunk_h {
            let y = y0 + cy;
            if y >= info.height {
                break;
            }
            for cx in 0..geom.chunk_w {
                let x = x0 + cx;
                if x >= info.width {
                    break;
                }
                let src_base = (cy * geom.chunk_w + cx) as usize * spp_chunk;
                let dst_base = (y * info.width + x) as usize * spp;
                for s in 0..spp_chunk {
                    let dst_sample = plane + s;
                    if dst_sample < spp {
                        if let Some(&v) = chunk.get(src_base + s) {
                            samples[dst_base + dst_sample] = v;
                        }
                    }
                }
            }
        }
    }
    Ok(samples)
}

#[derive(Clone, Copy)]
struct RgbaWindow {
    rw: u32,
    rh: u32,
    col0: u32,
    row0: u32,
    rwmin: u32,
    rhmin: u32,
    flip_v: bool,
    flip_h: bool,
}

/// Read the image into a caller-supplied `raster` buffer (`rw * rh` pixels),
/// honouring `col_offset`, `row_offset`, cropping/padding alignment, and
/// preserving raster elements outside the copied image rectangle.
#[allow(clippy::too_many_arguments)]
pub fn read_rgba_raster_oriented<R: Read + Seek>(
    doc: &mut TiffDocument<R>,
    raster: &mut [u32],
    width: u32,
    height: u32,
    col_offset: i32,
    row_offset: i32,
    orientation: u16,
    stop_on_error: bool,
) -> CoreResult<()> {
    rgba_image_ok(doc).map_err(TiffCoreError::Decode)?;
    if width == 0 || height == 0 {
        return Ok(());
    }
    let needed = usize::try_from(width)
        .ok()
        .and_then(|w| usize::try_from(height).ok().and_then(|h| w.checked_mul(h)))
        .ok_or_else(|| TiffCoreError::LimitsExceeded("RGBA buffer overflow".to_string()))?;
    if raster.len() < needed {
        return Err(TiffCoreError::InsufficientBuffer {
            needed,
            provided: raster.len(),
        });
    }
    let info = doc.info().clone();
    if col_offset < 0
        || row_offset < 0
        || (col_offset as u64) >= u64::from(info.width)
        || (row_offset as u64) >= u64::from(info.height)
    {
        return Err(TiffCoreError::InvalidArgument(format!(
            "RGBA window offset ({col_offset}, {row_offset}) out of bounds for {}x{}",
            info.width, info.height
        )));
    }
    let col0 = col_offset as u32;
    let row0 = row_offset as u32;
    let rwmin = width.min(info.width.saturating_sub(col0));
    let rhmin = height.min(info.height.saturating_sub(row0));
    if rwmin == 0 || rhmin == 0 {
        return Ok(());
    }
    let ctx = Ctx::from_doc(doc);
    let (flip_v, flip_h) = match (orientation_corner(info.orientation), orientation_corner(orientation)) {
        (Some(file), Some(req)) => (file.0 != req.0, file.1 != req.1),
        _ => (false, false),
    };
    let win = RgbaWindow {
        rw: width,
        rh: height,
        col0,
        row0,
        rwmin,
        rhmin,
        flip_v,
        flip_h,
    };
    if info.planar_config == 1 {
        return read_rgba_contig_streaming(doc, &ctx, &info, raster, win, stop_on_error);
    }
    let spp = ctx.spp.max(1);
    let samples = collect_all_samples(doc, stop_on_error)?;
    let y_base = win.rh - win.rhmin;
    for rel_y in 0..win.rhmin {
        let sy = win.row0 + rel_y;
        let oy = if win.flip_v { win.rh - 1 - rel_y } else { y_base + rel_y };
        for rel_x in 0..win.rwmin {
            let sx = win.col0 + rel_x;
            let ox = if win.flip_h { win.rwmin - 1 - rel_x } else { rel_x };
            let px = (sy * info.width + sx) as usize;
            let slice = &samples[px * spp..(px + 1) * spp];
            match convert_pixel(&ctx, slice) {
                Ok(v) => raster[(oy * win.rw + ox) as usize] = v,
                Err(e) => {
                    if stop_on_error {
                        return Err(e);
                    }
                }
            }
        }
    }
    Ok(())
}

/// Read the whole image as packed ABGR `u32`s in the requested
/// orientation (C `TIFFReadRGBAImageOriented`).  `width`/`height` are the
/// image dimensions; the returned buffer has `width * height` entries.
pub fn read_rgba_image_oriented<R: Read + Seek>(
    doc: &mut TiffDocument<R>,
    width: u32,
    height: u32,
    orientation: u16,
    stop_on_error: bool,
) -> CoreResult<Vec<u32>> {
    rgba_image_ok(doc).map_err(TiffCoreError::Decode)?;
    if width == 0 || height == 0 {
        return Ok(Vec::new());
    }
    let out_bytes = u64::from(width)
        .checked_mul(u64::from(height))
        .and_then(|n| n.checked_mul(4))
        .ok_or_else(|| TiffCoreError::LimitsExceeded("RGBA buffer overflow".to_string()))?;
    doc.check_alloc(out_bytes)?;
    let mut out = vec![0u32; width as usize * height as usize];
    read_rgba_raster_oriented(doc, &mut out, width, height, 0, 0, orientation, stop_on_error)?;
    Ok(out)
}

#[allow(clippy::too_many_arguments)]
#[allow(clippy::too_many_arguments)]
fn write_chunk_samples(
    ctx: &Ctx,
    geom: &ChunkGeom,
    chunk: &[u64],
    x0: u32,
    y0: u32,
    win: RgbaWindow,
    stop_on_error: bool,
    out: &mut [u32],
) -> CoreResult<()> {
    let spp = geom.spp_chunk.max(1);
    let x_end = win.col0.saturating_add(win.rwmin);
    let y_end = win.row0.saturating_add(win.rhmin);
    let y_base = win.rh - win.rhmin;
    let cy_start = win.row0.saturating_sub(y0);
    let cy_end = geom.chunk_h.min(y_end.saturating_sub(y0));
    let cx_start = win.col0.saturating_sub(x0);
    let cx_end = geom.chunk_w.min(x_end.saturating_sub(x0));
    for cy in cy_start..cy_end {
        let rel_y = (y0 + cy) - win.row0;
        let oy = if win.flip_v { win.rh - 1 - rel_y } else { y_base + rel_y };
        for cx in cx_start..cx_end {
            let rel_x = (x0 + cx) - win.col0;
            let ox = if win.flip_h { win.rwmin - 1 - rel_x } else { rel_x };
            let base = (cy * geom.chunk_w + cx) as usize * spp;
            match convert_pixel(ctx, &chunk[base..base + spp]) {
                Ok(v) => out[(oy * win.rw + ox) as usize] = v,
                Err(e) => {
                    if stop_on_error {
                        return Err(e);
                    }
                }
            }
        }
    }
    Ok(())
}

enum DecodedRgbaChunk {
    Bytes(Vec<u8>),
    Samples(Vec<u64>),
}

struct ParallelChunkJob {
    idx: u32,
    x0: u32,
    y0: u32,
    geom: ChunkGeom,
    expected_usize: usize,
    doc_packed_ycbcr: bool,
    raw: Mutex<Vec<u8>>,
}

#[allow(clippy::too_many_arguments)]
fn run_parallel_decode_batch(
    spec: &crate::decode::ChunkDecodeSpec<'_>,
    info: &crate::decode::DirectoryInfo,
    jobs: &[ParallelChunkJob],
    need_samples: bool,
    packed_ycbcr_non_jpeg: bool,
    bps: u16,
    threads: usize,
) -> Vec<CoreResult<DecodedRgbaChunk>> {
    let n = jobs.len();
    let results: Vec<Mutex<Option<CoreResult<DecodedRgbaChunk>>>> =
        (0..n).map(|_| Mutex::new(None)).collect();
    let next = AtomicUsize::new(0);
    let workers = threads.min(n).max(1);

    std::thread::scope(|s| {
        for _ in 0..workers {
            s.spawn(|| {
                let mut zlib = flate2::Decompress::new(true);
                loop {
                    let slot = next.fetch_add(1, Ordering::Relaxed);
                    if slot >= n {
                        break;
                    }
                    let job = &jobs[slot];
                    let raw = {
                        let mut guard = job.raw.lock().unwrap_or_else(|e| e.into_inner());
                        std::mem::take(&mut *guard)
                    };
                    let res = decode_chunk_with_spec(
                        spec,
                        &mut zlib,
                        raw,
                        job.idx,
                        job.geom.chunk_w,
                        job.geom.chunk_h,
                        job.geom.spp_chunk as u16,
                        job.expected_usize,
                        job.doc_packed_ycbcr,
                        ChunkMode::RgbaSamples,
                    )
                    .and_then(|mut data| {
                        if packed_ycbcr_non_jpeg {
                            if bps != 8 {
                                return Err(TiffCoreError::Decode(
                                    "packed YCbCr RGBA requires 8-bit samples".to_string(),
                                ));
                            }
                            data = unpack_packed_ycbcr(
                                &data,
                                job.geom.chunk_w,
                                job.geom.chunk_h,
                                info.ycbcr_subsampling[0],
                                info.ycbcr_subsampling[1],
                            );
                        }
                        if need_samples {
                            extract_samples(
                                &data,
                                job.geom.chunk_w,
                                job.geom.chunk_h,
                                job.geom.spp_chunk.max(1),
                                bps,
                            )
                            .map(DecodedRgbaChunk::Samples)
                        } else {
                            Ok(DecodedRgbaChunk::Bytes(data))
                        }
                    });
                    *results[slot].lock().unwrap_or_else(|e| e.into_inner()) = Some(res);
                }
            });
        }
    });

    results
        .into_iter()
        .map(|slot| {
            slot.into_inner()
                .unwrap_or_else(|e| e.into_inner())
                .expect("every job slot must be populated")
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn flush_parallel_batch<R: Read + Seek>(
    doc: &TiffDocument<R>,
    ctx: &Ctx,
    info: &crate::decode::DirectoryInfo,
    jobs: &[ParallelChunkJob],
    uint_fast8: bool,
    uint_sub8: bool,
    bps: u16,
    win: RgbaWindow,
    stop_on_error: bool,
    threads: usize,
    out: &mut [u32],
) -> CoreResult<()> {
    if jobs.is_empty() {
        return Ok(());
    }
    let need_samples = !uint_fast8 && !uint_sub8;
    let packed_ycbcr_non_jpeg = info.photometric == Some(6)
        && info.samples_per_pixel == 3
        && info.ycbcr_subsampling != [1, 1]
        && info.ycbcr_subsampling[0] != 0
        && info.ycbcr_subsampling[1] != 0
        && info.compression != 7;
    let decoded = {
        let spec = doc.chunk_decode_spec();
        run_parallel_decode_batch(spec_ref(&spec), info, jobs, need_samples, packed_ycbcr_non_jpeg, bps, threads)
    };
    for (job, res) in jobs.iter().zip(decoded) {
        let payload = match res {
            Ok(p) => p,
            Err(e) => {
                if stop_on_error {
                    return Err(e);
                }
                continue;
            }
        };
        match payload {
            DecodedRgbaChunk::Bytes(bytes) => {
                if uint_fast8 {
                    write_chunk_u8(ctx, info, &job.geom, &bytes, job.x0, job.y0, win, stop_on_error, out)?;
                } else {
                    write_chunk_sub8(ctx, &job.geom, bps, &bytes, job.x0, job.y0, win, stop_on_error, out)?;
                }
            }
            DecodedRgbaChunk::Samples(samples) => {
                write_chunk_samples(ctx, &job.geom, &samples, job.x0, job.y0, win, stop_on_error, out)?;
            }
        }
    }
    Ok(())
}

#[inline]
fn spec_ref<'a>(s: &'a crate::decode::ChunkDecodeSpec<'a>) -> &'a crate::decode::ChunkDecodeSpec<'a> {
    s
}

#[allow(clippy::too_many_arguments)]
fn read_rgba_contig_streaming_parallel<R: Read + Seek>(
    doc: &mut TiffDocument<R>,
    ctx: &Ctx,
    info: &crate::decode::DirectoryInfo,
    out: &mut [u32],
    win: RgbaWindow,
    stop_on_error: bool,
    threads: usize,
) -> CoreResult<()> {
    let is_tile = info.is_tiled;
    let nchunks = if is_tile { info.tile_offsets.len() } else { info.strip_offsets.len() };
    let eff = info.effective_rows_per_strip();
    let tiles_across = if info.tile_width > 0 { info.width.div_ceil(info.tile_width) } else { 1 };
    let bps = info.bits_per_sample_scalar();
    let packed_ycbcr = info.photometric == Some(6)
        && info.samples_per_pixel == 3
        && info.ycbcr_subsampling != [1, 1]
        && info.ycbcr_subsampling[0] != 0
        && info.ycbcr_subsampling[1] != 0;
    let uint_fast8 = bps == 8 && info.sample_format_scalar() == 1 && (!packed_ycbcr || info.compression == 7);
    let uint_sub8 = matches!(bps, 1 | 2 | 4) && info.sample_format_scalar() == 1 && !packed_ycbcr;

    let x_end = win.col0.saturating_add(win.rwmin);
    let y_end = win.row0.saturating_add(win.rhmin);
    let batch_cap = (threads * 4).clamp(8, 64);
    const MAX_BATCH_RAW: usize = 32 * 1024 * 1024;

    let mut jobs: Vec<ParallelChunkJob> = Vec::with_capacity(batch_cap);
    let mut batch_raw_bytes = 0usize;

    for idx in 0..nchunks as u32 {
        let geom = chunk_geom(doc, idx, is_tile)?;
        let (x0, y0) = if is_tile {
            let tx = idx % tiles_across.max(1);
            let ty = idx / tiles_across.max(1);
            (tx.saturating_mul(info.tile_width), ty.saturating_mul(info.tile_length))
        } else {
            (0, idx.saturating_mul(eff))
        };
        if x0.saturating_add(geom.chunk_w) <= win.col0
            || x0 >= x_end
            || y0.saturating_add(geom.chunk_h) <= win.row0
            || y0 >= y_end
        {
            continue;
        }
        let (_cw, _ch, _spp_c, expected, doc_packed_ycbcr) = doc.prepare_chunk_params(idx, is_tile)?;
        let expected_usize = usize::try_from(expected)
            .map_err(|_| TiffCoreError::LimitsExceeded("chunk too large".to_string()))?;
        doc.check_alloc(expected)?;
        let raw = match doc.read_raw_chunk_vec(idx, is_tile) {
            Ok(r) => r,
            Err(e) => {
                if stop_on_error {
                    flush_parallel_batch(doc, ctx, info, &jobs, uint_fast8, uint_sub8, bps, win, true, threads, out)?;
                    return Err(e);
                }
                continue;
            }
        };
        batch_raw_bytes = batch_raw_bytes.saturating_add(raw.len());
        jobs.push(ParallelChunkJob {
            idx,
            x0,
            y0,
            geom,
            expected_usize,
            doc_packed_ycbcr,
            raw: Mutex::new(raw),
        });
        if jobs.len() >= batch_cap || batch_raw_bytes >= MAX_BATCH_RAW {
            flush_parallel_batch(doc, ctx, info, &jobs, uint_fast8, uint_sub8, bps, win, stop_on_error, threads, out)?;
            jobs.clear();
            batch_raw_bytes = 0;
        }
    }

    flush_parallel_batch(doc, ctx, info, &jobs, uint_fast8, uint_sub8, bps, win, stop_on_error, threads, out)
}

fn read_rgba_contig_streaming<R: Read + Seek>(
    doc: &mut TiffDocument<R>,
    ctx: &Ctx,
    info: &crate::decode::DirectoryInfo,
    out: &mut [u32],
    win: RgbaWindow,
    stop_on_error: bool,
) -> CoreResult<()> {
    let is_tile = info.is_tiled;
    let nchunks = if is_tile {
        info.tile_offsets.len()
    } else {
        info.strip_offsets.len()
    };
    let threads = doc.effective_threads();
    if threads > 1
        && nchunks >= 4
        && info.compression != 1
        && u64::from(win.rwmin).saturating_mul(u64::from(win.rhmin)) >= 64 * 1024
    {
        return read_rgba_contig_streaming_parallel(
            doc, ctx, info, out, win, stop_on_error, threads,
        );
    }
    let eff = info.effective_rows_per_strip();
    let tiles_across = if info.tile_width > 0 {
        info.width.div_ceil(info.tile_width)
    } else {
        1
    };
    let bps = info.bits_per_sample_scalar();
    let packed_ycbcr = info.photometric == Some(6)
        && info.samples_per_pixel == 3
        && info.ycbcr_subsampling != [1, 1]
        && info.ycbcr_subsampling[0] != 0
        && info.ycbcr_subsampling[1] != 0;
    let uint_fast8 = bps == 8
        && info.sample_format_scalar() == 1
        && (!packed_ycbcr || info.compression == 7);
    let uint_sub8 = matches!(bps, 1 | 2 | 4)
        && info.sample_format_scalar() == 1
        && !packed_ycbcr;

    let x_end = win.col0.saturating_add(win.rwmin);
    let y_end = win.row0.saturating_add(win.rhmin);
    let mut chunk_buf: Vec<u8> = Vec::new();

    for idx in 0..nchunks as u32 {
        let geom = chunk_geom(doc, idx, is_tile)?;
        let (x0, y0) = if is_tile {
            let tx = idx % tiles_across.max(1);
            let ty = idx / tiles_across.max(1);
            (
                tx.saturating_mul(info.tile_width),
                ty.saturating_mul(info.tile_length),
            )
        } else {
            (0, idx.saturating_mul(eff))
        };
        if x0.saturating_add(geom.chunk_w) <= win.col0
            || x0 >= x_end
            || y0.saturating_add(geom.chunk_h) <= win.row0
            || y0 >= y_end
        {
            continue;
        }
        if uint_fast8 {
            let row_bytes = (geom.chunk_w as usize).saturating_mul(geom.spp_chunk.max(1));
            let strip_bytes = row_bytes.saturating_mul(geom.chunk_h as usize);
            if !is_tile
                && info.compression == 1
                && info.fill_order == 1
                && !packed_ycbcr
                && strip_bytes > 96 * 1024
                && row_bytes > 0
            {
                let cy_start = win.row0.saturating_sub(y0);
                let cy_end = geom.chunk_h.min(y_end.saturating_sub(y0));
                let batch_rows = ((64 * 1024) / row_bytes).max(1) as u32;
                let mut cy = cy_start;
                while cy < cy_end {
                    let take = batch_rows.min(cy_end - cy);
                    if let Err(e) = doc.read_uncompressed_strip_rows(idx, cy, take, &mut chunk_buf) {
                        if stop_on_error {
                            return Err(e);
                        }
                        break;
                    }
                    let batch_geom = ChunkGeom {
                        chunk_w: geom.chunk_w,
                        chunk_h: take,
                        spp_chunk: geom.spp_chunk,
                    };
                    write_chunk_u8(
                        ctx,
                        info,
                        &batch_geom,
                        &chunk_buf,
                        x0,
                        y0 + cy,
                        win,
                        stop_on_error,
                        out,
                    )?;
                    cy += take;
                }
                continue;
            }
            if let Err(e) = doc.decode_encoded_chunk_into(idx, is_tile, ChunkMode::RgbaSamples, &mut chunk_buf) {
                if stop_on_error {
                    return Err(e);
                }
                continue;
            }
            write_chunk_u8(ctx, info, &geom, &chunk_buf, x0, y0, win, stop_on_error, out)?;
        } else if uint_sub8 {
            let data = match doc.decode_encoded_chunk(idx, is_tile, ChunkMode::RgbaSamples) {
                Ok(d) => d,
                Err(e) => {
                    if stop_on_error {
                        return Err(e);
                    }
                    continue;
                }
            };
            write_chunk_sub8(ctx, &geom, bps, &data, x0, y0, win, stop_on_error, out)?;
        } else {
            let chunk = match chunk_samples(doc, idx, is_tile) {
                Ok(c) => c,
                Err(e) => {
                    if stop_on_error {
                        return Err(e);
                    }
                    continue;
                }
            };
            write_chunk_samples(ctx, &geom, &chunk, x0, y0, win, stop_on_error, out)?;
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn write_chunk_u8(
    ctx: &Ctx,
    info: &crate::decode::DirectoryInfo,
    geom: &ChunkGeom,
    data: &[u8],
    x0: u32,
    y0: u32,
    win: RgbaWindow,
    stop_on_error: bool,
    out: &mut [u32],
) -> CoreResult<()> {
    let spp = geom.spp_chunk.max(1);
    let x_end = win.col0.saturating_add(win.rwmin);
    let y_end = win.row0.saturating_add(win.rhmin);
    let y_base = win.rh - win.rhmin;
    let cy_start = win.row0.saturating_sub(y0);
    let cy_end = geom.chunk_h.min(y_end.saturating_sub(y0));
    let cx_start = win.col0.saturating_sub(x0);
    let cx_end = geom.chunk_w.min(x_end.saturating_sub(x0));
    let _ = info;
    let premul = ctx.has_alpha
        && ctx.extras_first == Some(2)
        && ctx.photometric != 0
        && ctx.photometric != 1;
    let fast_rgb = ctx.photometric == 2 && !ctx.has_alpha && spp >= 3;
    let fast_rgba = ctx.photometric == 2 && ctx.has_alpha && !premul && spp >= 4;
    let fast_gray = matches!(ctx.photometric, 0 | 1) && !ctx.has_alpha && spp == 1;
    let fast_ycbcr = ctx.photometric == 6 && !ctx.has_alpha && spp == 3 && ctx.ycbcr.is_some();

    for cy in cy_start..cy_end {
        let rel_y = (y0 + cy) - win.row0;
        let oy = if win.flip_v { win.rh - 1 - rel_y } else { y_base + rel_y };
        let row_src = (cy * geom.chunk_w) as usize * spp;
        let row_dst = (oy * win.rw) as usize;
        let x_dst_base = (x0 + cx_start - win.col0) as usize;
        if fast_gray && !win.flip_h {
            let need = row_src + cx_end as usize;
            let n_px = (cx_end - cx_start) as usize;
            let dst_off = row_dst + x_dst_base;
            if need <= data.len() && dst_off + n_px <= out.len() {
                let src = &data[row_src + cx_start as usize..need];
                let dst = &mut out[dst_off..dst_off + n_px];
                if ctx.photometric == 1 {
                    for (d, &v) in dst.iter_mut().zip(src.iter()) {
                        *d = u32::from_le_bytes([v, v, v, 255]);
                    }
                } else {
                    for (d, &v) in dst.iter_mut().zip(src.iter()) {
                        let g = 255u8 - v;
                        *d = u32::from_le_bytes([g, g, g, 255]);
                    }
                }
                continue;
            }
        }
        if fast_ycbcr && !win.flip_h {
            let need = row_src + cx_end as usize * 3;
            let n_px = (cx_end - cx_start) as usize;
            let dst_off = row_dst + x_dst_base;
            if need <= data.len() && dst_off + n_px <= out.len() {
                if let Some(ref ycbcr) = ctx.ycbcr {
                    let src = &data[row_src + cx_start as usize * 3..need];
                    let dst = &mut out[dst_off..dst_off + n_px];
                    for (d, s) in dst.iter_mut().zip(src.chunks_exact(3)) {
                        let (r, g, b) = ycbcr.convert(u32::from(s[0]), u32::from(s[1]), u32::from(s[2]));
                        *d = u32::from_le_bytes([r as u8, g as u8, b as u8, 255]);
                    }
                    continue;
                }
            }
        }
        if fast_rgb && !win.flip_h && spp == 3 {
            let need = row_src + cx_end as usize * 3;
            let n_px = (cx_end - cx_start) as usize;
            let dst_off = row_dst + x_dst_base;
            if need <= data.len() && dst_off + n_px <= out.len() {
                let src = &data[row_src + cx_start as usize * 3..need];
                let dst = &mut out[dst_off..dst_off + n_px];
                for (d, s) in dst.iter_mut().zip(src.chunks_exact(3)) {
                    *d = u32::from_le_bytes([s[0], s[1], s[2], 255]);
                }
                continue;
            }
        }
        if fast_rgb && !win.flip_h {
            let need = row_src + cx_end as usize * spp;
            if need <= data.len() {
                for (i, cx) in (cx_start..cx_end).enumerate() {
                    let s = row_src + cx as usize * spp;
                    out[row_dst + x_dst_base + i] =
                        u32::from_le_bytes([data[s], data[s + 1], data[s + 2], 255]);
                }
                continue;
            }
        }
        if fast_rgba && !win.flip_h && spp == 4 {
            let need = row_src + cx_end as usize * 4;
            let n_px = (cx_end - cx_start) as usize;
            let dst_off = row_dst + x_dst_base;
            if need <= data.len() && dst_off + n_px <= out.len() {
                let src = &data[row_src + cx_start as usize * 4..need];
                let dst = &mut out[dst_off..dst_off + n_px];
                for (d, s) in dst.iter_mut().zip(src.chunks_exact(4)) {
                    *d = u32::from_le_bytes([s[0], s[1], s[2], s[3]]);
                }
                continue;
            }
        }
        if fast_rgba && !win.flip_h {
            let need = row_src + cx_end as usize * spp;
            if need <= data.len() {
                for (i, cx) in (cx_start..cx_end).enumerate() {
                    let s = row_src + cx as usize * spp;
                    out[row_dst + x_dst_base + i] =
                        u32::from_le_bytes([data[s], data[s + 1], data[s + 2], data[s + 3]]);
                }
                continue;
            }
        }
        let mut tmp = [0u64; 8];
        for cx in cx_start..cx_end {
            let rel_x = (x0 + cx) - win.col0;
            let ox = if win.flip_h { win.rwmin - 1 - rel_x } else { rel_x };
            let base = row_src + cx as usize * spp;
            let n = spp.min(tmp.len());
            for i in 0..n {
                tmp[i] = u64::from(data.get(base + i).copied().unwrap_or(0));
            }
            match convert_pixel(ctx, &tmp[..n]) {
                Ok(v) => out[row_dst + ox as usize] = v,
                Err(e) => {
                    if stop_on_error {
                        return Err(e);
                    }
                }
            }
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn write_chunk_sub8(
    ctx: &Ctx,
    geom: &ChunkGeom,
    bps: u16,
    data: &[u8],
    x0: u32,
    y0: u32,
    win: RgbaWindow,
    stop_on_error: bool,
    out: &mut [u32],
) -> CoreResult<()> {
    let spp = geom.spp_chunk.max(1);
    let bps_u = bps as usize;
    let x_end = win.col0.saturating_add(win.rwmin);
    let y_end = win.row0.saturating_add(win.rhmin);
    let y_base = win.rh - win.rhmin;
    let cy_start = win.row0.saturating_sub(y0);
    let cy_end = geom.chunk_h.min(y_end.saturating_sub(y0));
    let cx_start = win.col0.saturating_sub(x0);
    let cx_end = geom.chunk_w.min(x_end.saturating_sub(x0));
    let row_bytes = (geom.chunk_w as usize)
        .checked_mul(spp)
        .and_then(|n| n.checked_mul(bps_u))
        .map(|bits| bits.div_ceil(8))
        .ok_or_else(|| TiffCoreError::LimitsExceeded("row bit width overflow".to_string()))?;
    let mask = ((1u32 << bps_u) - 1) as u64;
    let mut tmp = [0u64; 8];

    for cy in cy_start..cy_end {
        let rel_y = (y0 + cy) - win.row0;
        let oy = if win.flip_v { win.rh - 1 - rel_y } else { y_base + rel_y };
        let row_byte_off = (cy as usize).saturating_mul(row_bytes);
        let row_dst = (oy * win.rw) as usize;
        for cx in cx_start..cx_end {
            let rel_x = (x0 + cx) - win.col0;
            let ox = if win.flip_h { win.rwmin - 1 - rel_x } else { rel_x };
            let n = spp.min(tmp.len());
            let sample_base = (cx as usize).saturating_mul(spp);
            for (i, slot) in tmp[..n].iter_mut().enumerate() {
                let bitpos = (sample_base + i) * bps_u;
                let byte_idx = row_byte_off + (bitpos >> 3);
                let b = data.get(byte_idx).copied().unwrap_or(0);
                let shift = 8 - bps_u - (bitpos & 7);
                *slot = (u64::from(b) >> shift) & mask;
            }
            match convert_pixel(ctx, &tmp[..n]) {
                Ok(v) => out[row_dst + ox as usize] = v,
                Err(e) => {
                    if stop_on_error {
                        return Err(e);
                    }
                }
            }
        }
    }
    Ok(())
}

/// Read the whole image as packed ABGR `u32`s, bottom-left origin
/// (C `TIFFReadRGBAImage`, orientation = `ORIENTATION_BOTLEFT` = 4).
pub fn read_rgba_image<R: Read + Seek>(
    doc: &mut TiffDocument<R>,
    width: u32,
    height: u32,
    stop_on_error: bool,
) -> CoreResult<Vec<u32>> {
    read_rgba_image_oriented(doc, width, height, ORIENTATION_BOTLEFT, stop_on_error)
}

/// Collect samples for one strip region (all planes), source order.
fn collect_strip_samples<R: Read + Seek>(
    doc: &mut TiffDocument<R>,
    strip_in_plane: u32,
) -> CoreResult<(Vec<u64>, u32, u32)> {
    let info = doc.info().clone();
    let spp = info.samples_per_pixel as usize;
    let per_plane = strips_per_plane_of(&info);
    let eff = info.effective_rows_per_strip();
    let y0 = strip_in_plane.saturating_mul(eff);
    let rows = eff.min(info.height.saturating_sub(y0));
    let sample_bytes = u64::from(info.width)
        .checked_mul(u64::from(rows))
        .and_then(|n| n.checked_mul(spp as u64))
        .and_then(|n| n.checked_mul(8))
        .ok_or_else(|| TiffCoreError::LimitsExceeded("RGBA strip buffer overflow".to_string()))?;
    doc.check_alloc(sample_bytes)?;
    let mut samples = vec![0u64; info.width as usize * rows as usize * spp];
    let planes = if info.planar_config == 2 { spp } else { 1 };
    for plane in 0..planes {
        let idx = if info.planar_config == 2 {
            plane as u32 * per_plane + strip_in_plane
        } else {
            strip_in_plane
        };
        let chunk = chunk_samples(doc, idx, false)?;
        let geom = chunk_geom(doc, idx, false)?;
        let spp_chunk = geom.spp_chunk.max(1);
        for cy in 0..rows.min(geom.chunk_h) {
            for cx in 0..info.width.min(geom.chunk_w) {
                let src_base = (cy * geom.chunk_w + cx) as usize * spp_chunk;
                let dst_base = (cy * info.width + cx) as usize * spp;
                for s in 0..spp_chunk {
                    let ds = plane + s;
                    if ds < spp {
                        if let Some(&v) = chunk.get(src_base + s) {
                            samples[dst_base + ds] = v;
                        }
                    }
                }
            }
        }
    }
    Ok((samples, info.width, rows))
}

/// Read one strip as packed ABGR pixels (`TIFFReadRGBAStrip`): rows are
/// bottom-up within the strip. `strip` is the strile index; for planar
/// images it is reduced modulo strips-per-plane.
pub fn read_rgba_strip<R: Read + Seek>(doc: &mut TiffDocument<R>, strip: u32) -> CoreResult<Vec<u32>> {
    rgba_image_ok(doc).map_err(TiffCoreError::Decode)?;
    if doc.info().is_tiled {
        return Err(TiffCoreError::InvalidArgument(
            "TIFFReadRGBAStrip: Can not read scanlines from a tiled image".to_string(),
        ));
    }
    let ctx = Ctx::from_doc(doc);
    let per_plane = strips_per_plane_of(doc.info());
    let in_plane = if per_plane == 0 { strip } else { strip % per_plane };
    let (samples, w, rows) = collect_strip_samples(doc, in_plane)?;
    let spp = ctx.spp.max(1);
    let out_bytes = u64::from(w)
        .checked_mul(u64::from(rows))
        .and_then(|n| n.checked_mul(4))
        .ok_or_else(|| TiffCoreError::LimitsExceeded("RGBA strip overflow".to_string()))?;
    doc.check_alloc(out_bytes)?;
    let mut out = vec![0u32; w as usize * rows as usize];
    // TIFFReadRGBAStrip uses the default requested orientation
    // (BotLeft): rows are flipped only when the file orientation's
    // vertical component differs, likewise for columns.
    let (flip_v, flip_h) = match orientation_corner(doc.info().orientation) {
        Some((bottom, right)) => (!bottom, right),
        _ => (true, false),
    };
    for row in 0..rows {
        let src_row = if flip_v { rows - 1 - row } else { row };
        for x in 0..w {
            let src_x = if flip_h { w - 1 - x } else { x };
            let base = (src_row * w + src_x) as usize * spp;
            out[(row * w + x) as usize] = convert_pixel(&ctx, &samples[base..base + spp])?;
        }
    }
    Ok(out)
}

/// Read one tile as packed ABGR pixels (`TIFFReadRGBATile`): the full
/// padded tile, rows bottom-up within the tile. `tile` is the strile
/// index; for planar images it is reduced modulo tiles-per-plane.
pub fn read_rgba_tile<R: Read + Seek>(doc: &mut TiffDocument<R>, tile: u32) -> CoreResult<Vec<u32>> {
    rgba_image_ok(doc).map_err(TiffCoreError::Decode)?;
    let info = doc.info().clone();
    if !info.is_tiled {
        return Err(TiffCoreError::InvalidArgument(
            "TIFFReadRGBATile: Can not read tiles from a striped image".to_string(),
        ));
    }
    let ctx = Ctx::from_doc(doc);
    let spp = ctx.spp.max(1);
    let tw = info.tile_width;
    let tl = info.tile_length;
    let tiles_across = if tw > 0 { info.width.div_ceil(tw) } else { 1 };
    let tiles_down = if tl > 0 { info.height.div_ceil(tl) } else { 1 };
    let per_plane = tiles_across * tiles_down;
    let in_plane = if per_plane == 0 { tile } else { tile % per_plane };
    let tx = in_plane % tiles_across.max(1);
    let ty = in_plane / tiles_across.max(1);
    let x0 = tx.saturating_mul(tw);
    let y0 = ty.saturating_mul(tl);
    let sample_bytes = u64::from(tw)
        .checked_mul(u64::from(tl))
        .and_then(|n| n.checked_mul(spp as u64))
        .and_then(|n| n.checked_mul(8))
        .ok_or_else(|| TiffCoreError::LimitsExceeded("RGBA tile buffer overflow".to_string()))?;
    doc.check_alloc(sample_bytes)?;
    let mut samples = vec![0u64; tw as usize * tl as usize * spp];
    let planes = if info.planar_config == 2 { spp } else { 1 };
    for plane in 0..planes {
        let idx = if info.planar_config == 2 {
            plane as u32 * per_plane + in_plane
        } else {
            in_plane
        };
        let chunk = chunk_samples(doc, idx, true)?;
        let geom = chunk_geom(doc, idx, true)?;
        let spp_chunk = geom.spp_chunk.max(1);
        for cy in 0..tl.min(geom.chunk_h) {
            for cx in 0..tw.min(geom.chunk_w) {
                let src_base = (cy * geom.chunk_w + cx) as usize * spp_chunk;
                let dst_base = (cy * tw + cx) as usize * spp;
                for s in 0..spp_chunk {
                    let ds = plane + s;
                    if ds < spp {
                        if let Some(&v) = chunk.get(src_base + s) {
                            samples[dst_base + ds] = v;
                        }
                    }
                }
            }
        }
    }
    let mut out = vec![0u32; tw as usize * tl as usize];
    // TIFFReadRGBATile: default requested orientation is BotLeft. The
    // valid sub-rectangle is flipped within itself, then bottom-aligned
    // in the full-tile raster by the C fix-up (zero padding elsewhere).
    let (flip_v, flip_h) = match orientation_corner(info.orientation) {
        Some((bottom, right)) => (!bottom, right),
        _ => (true, false),
    };
    let rw = tw.min(info.width.saturating_sub(x0));
    let rh = tl.min(info.height.saturating_sub(y0));
    for fy in 0..rh {
        for fx in 0..rw {
            let dx = if flip_h { rw - 1 - fx } else { fx };
            let dy_sub = if flip_v { rh - 1 - fy } else { fy };
            let dy = (tl - rh) + dy_sub;
            let base = (fy * tw + fx) as usize * spp;
            out[(dy * tw + dx) as usize] = convert_pixel(&ctx, &samples[base..base + spp])?;
        }
    }
    Ok(out)
}

impl<R: Read + Seek> TiffDocument<R> {
    /// Whether the current directory passes the RGBA checks.
    pub fn rgba_image_ok(&self) -> Result<(), String> {
        rgba_image_ok(self)
    }

    /// Whole-image packed ABGR read in `orientation` (see free function).
    pub fn read_rgba_raster_oriented(
        &mut self,
        raster: &mut [u32],
        width: u32,
        height: u32,
        col_offset: i32,
        row_offset: i32,
        orientation: u16,
        stop_on_error: bool,
    ) -> CoreResult<()> {
        read_rgba_raster_oriented(
            self,
            raster,
            width,
            height,
            col_offset,
            row_offset,
            orientation,
            stop_on_error,
        )
    }

    /// Whole-image packed ABGR read in `orientation` (see free function).
    pub fn read_rgba_image_oriented(
        &mut self,
        width: u32,
        height: u32,
        orientation: u16,
        stop_on_error: bool,
    ) -> CoreResult<Vec<u32>> {
        read_rgba_image_oriented(self, width, height, orientation, stop_on_error)
    }

    /// Whole-image packed ABGR read, bottom-left origin.
    pub fn read_rgba_image(
        &mut self,
        width: u32,
        height: u32,
        stop_on_error: bool,
    ) -> CoreResult<Vec<u32>> {
        read_rgba_image(self, width, height, stop_on_error)
    }

    /// One strip as packed ABGR pixels (bottom-up within the strip).
    pub fn read_rgba_strip(&mut self, strip: u32) -> CoreResult<Vec<u32>> {
        read_rgba_strip(self, strip)
    }

    /// One tile as packed ABGR pixels (full padded tile, bottom-up).
    pub fn read_rgba_tile(&mut self, tile: u32) -> CoreResult<Vec<u32>> {
        read_rgba_tile(self, tile)
    }
}

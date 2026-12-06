//! Image geometry: exact ports of the size/index formulas in
//! libtiff's `tif_strip.c` and `tif_tile.c`.
//!
//! All `_64` methods mirror the C `uint64_t` functions, including their
//! error convention of returning `0` on invalid input or overflow
//! (`_TIFFMultiply64`/`_TIFFAdd64` report and yield `0`).  The plain
//! (non-`_64`) wrappers saturate at `u32::MAX`; the `*_checked` wrappers
//! return `None` when the `u64` value does not fit in a `u32`.

/// `PLANARCONFIG_CONTIG`.
pub const PLANARCONFIG_CONTIG: u16 = 1;
/// `PLANARCONFIG_SEPARATE`.
pub const PLANARCONFIG_SEPARATE: u16 = 2;
/// `PHOTOMETRIC_YCBCR`.
pub const PHOTOMETRIC_YCBCR: u16 = 6;
/// `STRIP_SIZE_DEFAULT` from `tiffiop.h`.
pub const STRIP_SIZE_DEFAULT: u64 = 8192;

/// `TIFFhowmany_32(x, y) == (x + (y - 1)) / y` for `y != 0`.
fn howmany_32(x: u32, y: u32) -> u32 {
    debug_assert!(y != 0);
    x.div_ceil(y)
}

/// `TIFFhowmany_64(x, y)`.
fn howmany_64(x: u64, y: u64) -> u64 {
    debug_assert!(y != 0);
    x.div_ceil(y)
}

/// `TIFFhowmany8_64(x)`.
fn howmany8_64(x: u64) -> u64 {
    howmany_64(x, 8)
}

/// Checked multiply mirroring `_TIFFMultiply64`: `0` on overflow.
fn mul64(a: u64, b: u64) -> u64 {
    a.checked_mul(b).unwrap_or(0)
}

/// Checked multiply mirroring `_TIFFMultiply32`: `0` on overflow.
fn mul32(a: u32, b: u32) -> u32 {
    a.checked_mul(b).unwrap_or(0)
}

/// Geometry inputs needed by the strip/tile size formulas.
///
/// Field names follow libtiff's `TIFFDirectory` members.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImageGeometry {
    /// `td_imagewidth`.
    pub image_width: u32,
    /// `td_imagelength`.
    pub image_length: u32,
    /// `td_bitspersample`.
    pub bits_per_sample: u16,
    /// `td_samplesperpixel`.
    pub samples_per_pixel: u16,
    /// `td_planarconfig` (`1` = contig, `2` = separate).
    pub planar_config: u16,
    /// `td_photometric`.
    pub photometric: u16,
    /// `td_rowsperstrip` (`u32::MAX` means "one strip").
    pub rows_per_strip: u32,
    /// `td_tilewidth` (`u32::MAX` means "image width").
    pub tile_width: u32,
    /// `td_tilelength` (`u32::MAX` means "image length").
    pub tile_length: u32,
    /// `td_tiledepth` (`u32::MAX` means "image depth").
    pub tile_depth: u32,
    /// `td_imagedepth` (usually `1`).
    pub image_depth: u32,
    /// `YCbCrSubsampling`: (horizontal, vertical). `(0, 0)` is treated
    /// as the `TIFFGetFieldDefaulted` default `(2, 2)`.
    pub ycbcr_subsampling: (u16, u16),
    /// Whether packed YCbCr data is upsampled (`isUpSampled(tif)`),
    /// in which case the packed-YCbCr size special cases do not apply.
    pub upsampled: bool,
}

impl Default for ImageGeometry {
    fn default() -> Self {
        Self {
            image_width: 0,
            image_length: 0,
            bits_per_sample: 1,
            samples_per_pixel: 1,
            planar_config: PLANARCONFIG_CONTIG,
            photometric: 1,
            rows_per_strip: 0,
            tile_width: 0,
            tile_length: 0,
            tile_depth: 0,
            image_depth: 1,
            ycbcr_subsampling: (2, 2),
            upsampled: false,
        }
    }
}

impl ImageGeometry {
    /// Convenience constructor for the fields most size formulas need.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        image_width: u32,
        image_length: u32,
        bits_per_sample: u16,
        samples_per_pixel: u16,
        planar_config: u16,
        photometric: u16,
        rows_per_strip: u32,
    ) -> Self {
        Self {
            image_width,
            image_length,
            bits_per_sample,
            samples_per_pixel,
            planar_config,
            photometric,
            rows_per_strip,
            ..Self::default()
        }
    }

    /// Effective YCbCr subsampling after defaulting `(0, 0)` to `(2, 2)`.
    fn subsampling(&self) -> (u16, u16) {
        if self.ycbcr_subsampling == (0, 0) {
            (2, 2)
        } else {
            self.ycbcr_subsampling
        }
    }

    fn subsampling_valid(&self) -> Option<(u16, u16)> {
        let (h, v) = self.subsampling();
        let ok = |x: u16| matches!(x, 1 | 2 | 4);
        if ok(h) && ok(v) {
            Some((h, v))
        } else {
            None
        }
    }

    fn is_packed_ycbcr(&self) -> bool {
        self.planar_config == PLANARCONFIG_CONTIG
            && self.photometric == PHOTOMETRIC_YCBCR
            && !self.upsampled
    }

    /// `_TIFFStrileSize64(nrows, isStrip)`.
    fn strile_size_64(&self, mut nrows: u32, is_strip: bool) -> u64 {
        if is_strip {
            if nrows == u32::MAX {
                nrows = self.image_length;
            }
        } else if self.tile_length == 0 || self.tile_width == 0 || self.tile_depth == 0 {
            return 0;
        }

        if self.is_packed_ycbcr() {
            if self.samples_per_pixel != 3 {
                return 0;
            }
            let Some((h, v)) = self.subsampling_valid() else {
                return 0;
            };
            let samplingblock_samples = u64::from(h) * u64::from(v) + 2;
            let width = if is_strip {
                self.image_width
            } else {
                self.tile_width
            };
            let samplingblocks_hor = u64::from(howmany_32(width, u32::from(h)));
            let samplingblocks_ver = u64::from(howmany_32(nrows, u32::from(v)));
            let samplingrow_samples = mul64(samplingblocks_hor, samplingblock_samples);
            let samplingrow_size =
                howmany8_64(mul64(samplingrow_samples, u64::from(self.bits_per_sample)));
            mul64(samplingrow_size, samplingblocks_ver)
        } else {
            let row = if is_strip {
                self.scanline_size_64()
            } else {
                self.tile_row_size_64()
            };
            mul64(u64::from(nrows), row)
        }
    }

    /// `TIFFScanlineSize64`.
    pub fn scanline_size_64(&self) -> u64 {
        let scanline_size;
        if self.planar_config == PLANARCONFIG_CONTIG {
            if self.photometric == PHOTOMETRIC_YCBCR
                && self.samples_per_pixel == 3
                && !self.upsampled
            {
                let Some((h, v)) = self.subsampling_valid() else {
                    return 0;
                };
                let samplingblock_samples = u64::from(h) * u64::from(v) + 2;
                let samplingblocks_hor = u64::from(howmany_32(self.image_width, u32::from(h)));
                let samplingrow_samples = mul64(samplingblocks_hor, samplingblock_samples);
                let samplingrow_size = howmany_64(
                    mul64(samplingrow_samples, u64::from(self.bits_per_sample)),
                    8,
                );
                scanline_size = samplingrow_size / u64::from(v);
            } else {
                let scanline_samples = mul64(
                    u64::from(self.image_width),
                    u64::from(self.samples_per_pixel),
                );
                scanline_size = howmany_64(
                    mul64(scanline_samples, u64::from(self.bits_per_sample)),
                    8,
                );
            }
        } else {
            scanline_size = howmany_64(
                mul64(
                    u64::from(self.image_width),
                    u64::from(self.bits_per_sample),
                ),
                8,
            );
        }
        if scanline_size == 0 {
            0
        } else {
            scanline_size
        }
    }

    /// `TIFFRasterScanlineSize64`.
    pub fn raster_scanline_size_64(&self) -> u64 {
        let mut scanline = mul64(
            u64::from(self.bits_per_sample),
            u64::from(self.image_width),
        );
        if self.planar_config == PLANARCONFIG_CONTIG {
            scanline = mul64(scanline, u64::from(self.samples_per_pixel));
            howmany8_64(scanline)
        } else {
            mul64(howmany8_64(scanline), u64::from(self.samples_per_pixel))
        }
    }

    /// `TIFFVStripSize64(nrows)`.
    pub fn vstrip_size_64(&self, nrows: u32) -> u64 {
        self.strile_size_64(nrows, true)
    }

    /// `TIFFStripSize64`: rows-per-strip truncated to the image length.
    pub fn strip_size_64(&self) -> u64 {
        let rps = self.rows_per_strip.min(self.image_length);
        self.vstrip_size_64(rps)
    }

    /// `TIFFRawStripSize64(strip)` given the strip byte-count array.
    ///
    /// Mirrors C: a zero or out-of-range byte count yields `u64::MAX`.
    pub fn raw_strip_size_64(&self, strip: u32, bytecounts: &[u64]) -> u64 {
        let bytecount = bytecounts.get(strip as usize).copied().unwrap_or(0);
        if bytecount == 0 {
            u64::MAX
        } else {
            bytecount
        }
    }

    /// `TIFFTileRowSize64`.
    pub fn tile_row_size_64(&self) -> u64 {
        if self.tile_length == 0 || self.tile_width == 0 {
            return 0;
        }
        let mut rowsize = mul64(
            u64::from(self.bits_per_sample),
            u64::from(self.tile_width),
        );
        if self.planar_config == PLANARCONFIG_CONTIG {
            if self.samples_per_pixel == 0 {
                return 0;
            }
            rowsize = mul64(rowsize, u64::from(self.samples_per_pixel));
        }
        let tilerowsize = howmany8_64(rowsize);
        if tilerowsize == 0 {
            0
        } else {
            tilerowsize
        }
    }

    /// `TIFFVTileSize64(nrows)`.
    pub fn vtile_size_64(&self, nrows: u32) -> u64 {
        self.strile_size_64(nrows, false)
    }

    /// `TIFFTileSize64`.
    pub fn tile_size_64(&self) -> u64 {
        self.vtile_size_64(self.tile_length)
    }

    /// `TIFFNumberOfStrips`.
    pub fn number_of_strips(&self) -> u32 {
        if self.rows_per_strip == 0 {
            return 0;
        }
        let mut nstrips = if self.rows_per_strip == u32::MAX {
            1
        } else {
            howmany_32(self.image_length, self.rows_per_strip)
        };
        if self.planar_config == PLANARCONFIG_SEPARATE {
            nstrips = mul32(nstrips, u32::from(self.samples_per_pixel));
        }
        nstrips
    }

    /// Strips per plane (the `td_stripsperimage` used by `TIFFComputeStrip`).
    fn strips_per_image(&self) -> u32 {
        if self.rows_per_strip == 0 {
            0
        } else if self.rows_per_strip == u32::MAX {
            1
        } else {
            howmany_32(self.image_length, self.rows_per_strip)
        }
    }

    /// `TIFFNumberOfTiles`.
    pub fn number_of_tiles(&self) -> u32 {
        let dx = self.tile_dim(self.tile_width, self.image_width);
        let dy = self.tile_dim(self.tile_length, self.image_length);
        let dz = self.tile_dim(self.tile_depth, self.image_depth);
        let mut ntiles = if dx == 0 || dy == 0 || dz == 0 {
            0
        } else {
            mul32(
                mul32(
                    howmany_32(self.image_width, dx),
                    howmany_32(self.image_length, dy),
                ),
                howmany_32(self.image_depth, dz),
            )
        };
        if self.planar_config == PLANARCONFIG_SEPARATE {
            ntiles = mul32(ntiles, u32::from(self.samples_per_pixel));
        }
        ntiles
    }

    fn tile_dim(&self, dim: u32, full: u32) -> u32 {
        if dim == u32::MAX {
            full
        } else {
            dim
        }
    }

    /// `TIFFComputeStrip(row, sample)`.
    pub fn compute_strip(&self, row: u32, sample: u16) -> u32 {
        if self.rows_per_strip == 0 {
            return 0;
        }
        let strip = row / self.rows_per_strip;
        if self.planar_config == PLANARCONFIG_SEPARATE {
            if sample >= self.samples_per_pixel {
                return 0;
            }
            let sample_offset = u64::from(sample) * u64::from(self.strips_per_image());
            let Some(strip64) = sample_offset.checked_add(u64::from(strip)) else {
                return 0;
            };
            return u32::try_from(strip64).unwrap_or(0);
        }
        strip
    }

    /// `TIFFComputeTile(x, y, z, sample)`.
    pub fn compute_tile(&self, x: u32, y: u32, z: u32, sample: u16) -> u32 {
        let dx = self.tile_dim(self.tile_width, self.image_width);
        let dy = self.tile_dim(self.tile_length, self.image_length);
        let dz = self.tile_dim(self.tile_depth, self.image_depth);
        let z = if self.image_depth == 1 { 0 } else { z };
        let mut tile: u32 = 1;
        if dx != 0 && dy != 0 && dz != 0 {
            let xpt = howmany_32(self.image_width, dx);
            let ypt = howmany_32(self.image_length, dy);
            let zpt = howmany_32(self.image_depth, dz);
            let xpt_ypt = mul32(xpt, ypt);
            let xpt_ypt_zpt = mul32(xpt_ypt, zpt);
            if (xpt_ypt == 0 && xpt != 0 && ypt != 0)
                || (xpt_ypt_zpt == 0 && xpt_ypt != 0 && zpt != 0)
            {
                return 0;
            }
            let Some(z_offset) = u64::from(xpt_ypt).checked_mul(u64::from(z / dz)) else {
                return 0;
            };
            let Some(y_offset) = u64::from(xpt).checked_mul(u64::from(y / dy)) else {
                return 0;
            };
            let Some(mut tile64) = z_offset
                .checked_add(y_offset)
                .and_then(|t| t.checked_add(u64::from(x / dx)))
            else {
                return 0;
            };
            if self.planar_config == PLANARCONFIG_SEPARATE {
                if sample >= self.samples_per_pixel {
                    return 0;
                }
                let sample_offset = mul64(u64::from(xpt_ypt_zpt), u64::from(sample));
                if sample_offset == 0 && xpt_ypt_zpt != 0 && sample != 0 {
                    return 0;
                }
                let Some(v) = sample_offset.checked_add(tile64) else {
                    return 0;
                };
                tile64 = v;
            }
            tile = u32::try_from(tile64).unwrap_or(0);
        }
        tile
    }

    /// `TIFFCheckTile(x, y, z, sample)`.
    pub fn check_tile(&self, x: u32, y: u32, z: u32, sample: u16) -> bool {
        if x >= self.image_width {
            return false;
        }
        if y >= self.image_length {
            return false;
        }
        if z >= self.image_depth {
            return false;
        }
        if self.planar_config == PLANARCONFIG_SEPARATE && sample >= self.samples_per_pixel {
            return false;
        }
        true
    }

    /// `_TIFFDefaultStripSize(requested)`.
    pub fn default_strip_size(&self, requested: u32) -> u32 {
        if (requested as i32) < 1 {
            let mut scanlinesize = self.scanline_size_64();
            if scanlinesize == 0 {
                scanlinesize = 1;
            }
            let mut rows = STRIP_SIZE_DEFAULT / scanlinesize;
            if rows == 0 {
                rows = 1;
            } else if rows > u64::from(u32::MAX) {
                rows = u64::from(u32::MAX);
            }
            rows as u32
        } else {
            requested
        }
    }

    /// `_TIFFDefaultTileSize(tw, th)`: returns the adjusted `(width, height)`.
    ///
    /// Values `< 1` (as `i32`) become `256`; both are then rounded up to a
    /// multiple of 16.
    pub fn default_tile_size(&self, tw: u32, th: u32) -> (u32, u32) {
        let _ = self;
        let mut tw = tw;
        let mut th = th;
        if (tw as i32) < 1 {
            tw = 256;
        }
        if (th as i32) < 1 {
            th = 256;
        }
        if tw & 0xf != 0 {
            tw = tw.wrapping_add(15) & !0xf;
        }
        if th & 0xf != 0 {
            th = th.wrapping_add(15) & !0xf;
        }
        (tw, th)
    }
}

// ---------------------------------------------------------------------------
// 32-bit wrappers: saturating (plain) and checked (`None` on overflow).
// ---------------------------------------------------------------------------

fn sat32(v: u64) -> u32 {
    u32::try_from(v).unwrap_or(u32::MAX)
}

fn chk32(v: u64) -> Option<u32> {
    u32::try_from(v).ok()
}

impl ImageGeometry {
    /// `TIFFScanlineSize` (saturating).
    pub fn scanline_size(&self) -> u32 {
        sat32(self.scanline_size_64())
    }
    /// Checked `TIFFScanlineSize`.
    pub fn scanline_size_checked(&self) -> Option<u32> {
        chk32(self.scanline_size_64())
    }

    /// `TIFFRasterScanlineSize` (saturating).
    pub fn raster_scanline_size(&self) -> u32 {
        sat32(self.raster_scanline_size_64())
    }
    /// Checked `TIFFRasterScanlineSize`.
    pub fn raster_scanline_size_checked(&self) -> Option<u32> {
        chk32(self.raster_scanline_size_64())
    }

    /// `TIFFStripSize` (saturating).
    pub fn strip_size(&self) -> u32 {
        sat32(self.strip_size_64())
    }
    /// Checked `TIFFStripSize`.
    pub fn strip_size_checked(&self) -> Option<u32> {
        chk32(self.strip_size_64())
    }

    /// `TIFFVStripSize` (saturating).
    pub fn vstrip_size(&self, nrows: u32) -> u32 {
        sat32(self.vstrip_size_64(nrows))
    }
    /// Checked `TIFFVStripSize`.
    pub fn vstrip_size_checked(&self, nrows: u32) -> Option<u32> {
        chk32(self.vstrip_size_64(nrows))
    }

    /// `TIFFTileSize` (saturating).
    pub fn tile_size(&self) -> u32 {
        sat32(self.tile_size_64())
    }
    /// Checked `TIFFTileSize`.
    pub fn tile_size_checked(&self) -> Option<u32> {
        chk32(self.tile_size_64())
    }

    /// `TIFFVTileSize` (saturating).
    pub fn vtile_size(&self, nrows: u32) -> u32 {
        sat32(self.vtile_size_64(nrows))
    }
    /// Checked `TIFFVTileSize`.
    pub fn vtile_size_checked(&self, nrows: u32) -> Option<u32> {
        chk32(self.vtile_size_64(nrows))
    }

    /// `TIFFTileRowSize` (saturating).
    pub fn tile_row_size(&self) -> u32 {
        sat32(self.tile_row_size_64())
    }
    /// Checked `TIFFTileRowSize`.
    pub fn tile_row_size_checked(&self) -> Option<u32> {
        chk32(self.tile_row_size_64())
    }

    /// `TIFFRawStripSize` (saturating; `u64::MAX` sentinel saturates too).
    pub fn raw_strip_size(&self, strip: u32, bytecounts: &[u64]) -> u32 {
        sat32(self.raw_strip_size_64(strip, bytecounts))
    }
    /// Checked `TIFFRawStripSize`.
    pub fn raw_strip_size_checked(&self, strip: u32, bytecounts: &[u64]) -> Option<u32> {
        chk32(self.raw_strip_size_64(strip, bytecounts))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn contig(w: u32, h: u32, bps: u16, spp: u16) -> ImageGeometry {
        ImageGeometry {
            image_width: w,
            image_length: h,
            bits_per_sample: bps,
            samples_per_pixel: spp,
            rows_per_strip: 8,
            ..ImageGeometry::default()
        }
    }

    #[test]
    fn contig_sizes() {
        let g = contig(100, 50, 8, 3);
        assert_eq!(g.scanline_size_64(), 300);
        assert_eq!(g.raster_scanline_size_64(), 300);
        assert_eq!(g.vstrip_size_64(8), 2400);
        assert_eq!(g.strip_size_64(), 2400);
        assert_eq!(g.number_of_strips(), 7);
        assert_eq!(g.compute_strip(0, 0), 0);
        assert_eq!(g.compute_strip(9, 0), 1);
        assert_eq!(g.compute_strip(49, 2), 6);
    }

    #[test]
    fn planar_sizes_and_strips() {
        let mut g = contig(100, 50, 8, 3);
        g.planar_config = PLANARCONFIG_SEPARATE;
        assert_eq!(g.scanline_size_64(), 100);
        assert_eq!(g.raster_scanline_size_64(), 300);
        assert_eq!(g.number_of_strips(), 21);
        assert_eq!(g.compute_strip(9, 2), 15);
        assert_eq!(g.compute_strip(9, 3), 0);
    }

    #[test]
    fn low_bit_depths() {
        let g1 = contig(100, 10, 1, 1);
        assert_eq!(g1.scanline_size_64(), 13);
        assert_eq!(g1.raster_scanline_size_64(), 13);
        assert_eq!(contig(100, 10, 2, 1).scanline_size_64(), 25);
        assert_eq!(contig(100, 10, 4, 1).scanline_size_64(), 50);
        assert_eq!(contig(100, 10, 4, 3).scanline_size_64(), 150);
        assert_eq!(contig(100, 10, 16, 1).scanline_size_64(), 200);
        assert_eq!(contig(7, 10, 1, 1).scanline_size_64(), 1);
    }

    #[test]
    fn ycbcr_subsampled() {
        let mut g = contig(100, 50, 8, 3);
        g.photometric = PHOTOMETRIC_YCBCR;
        g.ycbcr_subsampling = (2, 2);
        assert_eq!(g.scanline_size_64(), 150);
        assert_eq!(g.vstrip_size_64(8), 1200);
        assert_eq!(g.vstrip_size_64(5), 900);
        g.ycbcr_subsampling = (1, 1);
        assert_eq!(g.scanline_size_64(), 300);
        assert_eq!(g.vstrip_size_64(8), 2400);
        g.ycbcr_subsampling = (4, 1);
        assert_eq!(g.scanline_size_64(), 150);
        g.ycbcr_subsampling = (3, 2);
        assert_eq!(g.scanline_size_64(), 0);
        assert_eq!(g.vstrip_size_64(8), 0);
        g.ycbcr_subsampling = (2, 2);
        g.upsampled = true;
        assert_eq!(g.scanline_size_64(), 300);
        let mut g4 = contig(100, 50, 8, 4);
        g4.photometric = PHOTOMETRIC_YCBCR;
        assert_eq!(g4.scanline_size_64(), 400);
        assert_eq!(g4.vstrip_size_64(8), 0);
    }

    #[test]
    fn tiled_sizes() {
        let mut g = contig(1000, 600, 8, 3);
        g.tile_width = 256;
        g.tile_length = 256;
        g.tile_depth = 1;
        g.image_depth = 1;
        assert_eq!(g.tile_row_size_64(), 768);
        assert_eq!(g.tile_size_64(), 196608);
        assert_eq!(g.vtile_size_64(10), 7680);
        assert_eq!(g.number_of_tiles(), 12);
        assert_eq!(g.compute_tile(0, 0, 0, 0), 0);
        assert_eq!(g.compute_tile(257, 0, 0, 0), 1);
        assert_eq!(g.compute_tile(0, 257, 0, 0), 4);
        assert_eq!(g.compute_tile(999, 599, 0, 0), 11); // x:3 + y:2*4
        assert!(g.check_tile(999, 599, 0, 0));
        assert!(!g.check_tile(1000, 0, 0, 0));
        assert!(!g.check_tile(0, 600, 0, 0));
        assert!(!g.check_tile(0, 0, 1, 0));
        g.planar_config = PLANARCONFIG_SEPARATE;
        assert_eq!(g.number_of_tiles(), 36);
        assert_eq!(g.compute_tile(257, 257, 0, 1), 17);
        assert_eq!(g.compute_tile(0, 0, 0, 3), 0);
        assert!(!g.check_tile(0, 0, 0, 3));
        assert_eq!(g.tile_row_size_64(), 256);
    }

    #[test]
    fn tiled_ycbcr() {
        let mut g = contig(100, 100, 8, 3);
        g.photometric = PHOTOMETRIC_YCBCR;
        g.ycbcr_subsampling = (2, 2);
        g.tile_width = 32;
        g.tile_length = 32;
        g.tile_depth = 1;
        assert_eq!(g.tile_size_64(), 1536);
        assert_eq!(g.vtile_size_64(2), 96);
    }

    #[test]
    fn defaults_and_raw() {
        let g = contig(100, 50, 8, 1);
        assert_eq!(g.default_strip_size(16), 16);
        assert_eq!(g.default_strip_size(0), 81);
        assert_eq!(g.default_strip_size(u32::MAX), 81);
        assert_eq!(g.default_tile_size(0, 0), (256, 256));
        assert_eq!(g.default_tile_size(100, 17), (112, 32));
        assert_eq!(g.default_tile_size(256, 256), (256, 256));
        let mut g2 = contig(10, 7, 8, 1);
        g2.rows_per_strip = u32::MAX;
        assert_eq!(g2.number_of_strips(), 1);
        assert_eq!(g2.strip_size_64(), 70);
        let mut g3 = contig(10, 7, 8, 1);
        g3.rows_per_strip = 0;
        assert_eq!(g3.number_of_strips(), 0);
        assert_eq!(g3.compute_strip(0, 0), 0);
        assert_eq!(g3.strip_size_64(), 0);
        let counts = [100u64, 0, 42];
        assert_eq!(g.raw_strip_size_64(0, &counts), 100);
        assert_eq!(g.raw_strip_size_64(1, &counts), u64::MAX);
        assert_eq!(g.raw_strip_size_64(9, &counts), u64::MAX);
        assert_eq!(g.raw_strip_size(2, &counts), 42);
        assert_eq!(g.raw_strip_size_checked(2, &counts), Some(42));
    }

    #[test]
    fn wrapping_wrappers() {
        let g = contig(u32::MAX, 10, 16, 3);
        assert_eq!(g.scanline_size(), u32::MAX);
        assert_eq!(g.scanline_size_checked(), None);
        let small = contig(10, 10, 8, 1);
        assert_eq!(small.scanline_size(), 10);
        assert_eq!(small.scanline_size_checked(), Some(10));
        assert_eq!(
            small.strip_size_checked(),
            small.strip_size_64().try_into().ok()
        );
    }

    #[test]
    fn tile_dimension_sentinels() {
        let mut g = contig(64, 32, 8, 1);
        g.tile_width = u32::MAX;
        g.tile_length = u32::MAX;
        g.tile_depth = u32::MAX;
        assert_eq!(g.number_of_tiles(), 1);
        assert_eq!(g.compute_tile(63, 31, 0, 0), 0);
        let gfull = ImageGeometry {
            tile_width: 64,
            tile_length: 32,
            tile_depth: 1,
            ..g
        };
        assert_eq!(gfull.tile_size_64(), 64 * 32);
        let mut g2 = contig(64, 32, 8, 1);
        g2.tile_width = 0;
        assert_eq!(g2.number_of_tiles(), 0);
        assert_eq!(g2.compute_tile(0, 0, 0, 0), 1);
        assert_eq!(g2.tile_row_size_64(), 0);
        assert_eq!(g2.tile_size_64(), 0);
    }
}

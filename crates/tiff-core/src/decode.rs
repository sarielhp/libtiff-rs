//! Document handling: directory navigation, raw/encoded strip and tile
//! reading, and scanline access, with libtiff (`TIFFRead*`) semantics.
//!
//! Key semantic points (matching C libtiff, verified against a C oracle
//! linked to the system `libtiff.so.6`):
//! * `read_raw_*` returns the stored compressed bytes verbatim.
//! * `read_encoded_*` / `read_scanline` / `read_tile` decompress, apply
//!   the predictor and the host-endian swap, but do **not** apply
//!   WhiteIsZero inversion (libtiff does not invert there).
//! * All samples per pixel are preserved (extra samples are not dropped).
//! * Tiled encoded reads return the full padded tile buffer.
//! * `FillOrder = 2` (LSB-to-MSB): libtiff bit-reverses the compressed
//!   strip/tile bytes before decompression for every codec except JPEG
//!   (which sets `TIFF_NOBITREV`); fax codecs accomplish the same inside
//!   their decoders.  We do the same.
//!
//! Encoded chunks are decoded through the `image-tiff` crate by way of a
//! synthetic one-chunk TIFF (photometric = BlackIsZero, so no
//! WhiteIsZero inversion can occur, and SamplesPerPixel = every sample
//! in the chunk, so nothing is compacted away).  Compression schemes
//! `None`, `PackBits`, `CCITTRLE` and CCITT Group 3 fax are decoded
//! directly; Group 4 fax and the other schemes go through the synthetic
//! image.

use std::collections::{BTreeMap, HashSet};
use std::io::{Cursor, Read, Seek, SeekFrom};

use tiff::decoder::ifd::Value as IfdValue;
use tiff::decoder::Decoder;
use tiff::tags::{ByteOrder, IfdPointer};

use crate::codec_query::is_predictor_capable;
use crate::error::{CoreResult, OpenOptions, TiffCoreError};
use crate::fields::{FieldInfo, FieldRegistry};
use crate::geometry::ImageGeometry;
use crate::tags::{IfdTagMap, TagValue};

// Tag numbers used internally (TIFFTAG_*).
const T_SUBFILETYPE: u32 = 254;
const T_IMAGEWIDTH: u32 = 256;
const T_IMAGELENGTH: u32 = 257;
const T_BITSPERSAMPLE: u32 = 258;
const T_COMPRESSION: u32 = 259;
const T_PHOTOMETRIC: u32 = 262;
const T_THRESHHOLDING: u32 = 263;
const T_FILLORDER: u32 = 266;
const T_STRIPOFFSETS: u32 = 273;
const T_ORIENTATION: u32 = 274;
const T_SAMPLESPERPIXEL: u32 = 277;
const T_ROWSPERSTRIP: u32 = 278;
const T_STRIPBYTECOUNTS: u32 = 279;
const T_MINIMUMVALUE: u32 = 280;
const T_PLANARCONFIG: u32 = 284;
const T_WHITEPOINT: u32 = 318;
const T_PREDICTOR: u32 = 317;
const T_COLORMAP: u32 = 320;
const T_TILEWIDTH: u32 = 322;
const T_TILELENGTH: u32 = 323;
const T_TILEOFFSETS: u32 = 324;
const T_TILEBYTECOUNTS: u32 = 325;
const T_EXTRASAMPLES: u32 = 338;
const T_SAMPLEFORMAT: u32 = 339;
const T_GROUP3OPTIONS: u32 = 292;
const T_JPEGTABLES: u32 = 347;
const T_YCBCRSUBSAMPLING: u32 = 530;
const T_YCBCRPOSITIONING: u32 = 531;
const T_REFERENCEBLACKWHITE: u32 = 532;
const T_EXIFIFD: u32 = 34665;
const T_GPSIFD: u32 = 34853;
const T_SUBIFD: u32 = 330;

/// Names of standard fields that libtiff registers with `FIELD_CUSTOM`
/// (used for `TIFFGetTagListCount`/`TIFFGetTagListEntry` semantics).
const CUSTOM_FIELD_NAMES: &[&str] = &[
    "CellWidth", "CellLength", "DocumentName", "ImageDescription", "Make", "Model",
    "PageName", "Software", "DateTime", "Artist", "HostComputer", "WhitePoint",
    "PrimaryChromaticities", "InkSet", "DotRange", "TargetPrinter", "ClipPath",
    "XClipPathUnits", "YClipPathUnits", "YCbCrCoefficients", "XMLPacket",
    "ImageFullWidth", "ImageFullLength", "TextureFormat", "TextureWrapModes",
    "FieldOfViewCotangent", "MatrixWorldToScreen", "MatrixWorldToCamera",
    "Copyright", "RichTIFFIPTC", "Photoshop", "EXIFIFDOffset", "ICC Profile",
    "GPSIFDOffset", "FaxRecvParams", "FaxSubAddress", "FaxRecvTime", "FaxDcs",
    "StoNits", "Adobe Photoshop Document Data Block", "InteroperabilityIFDOffset",
    "DNGVersion", "UniqueCameraModel", "LocalizedCameraModel", "CFAPlaneColor",
    "CFALayout", "LinearizationTable", "BlackLevelRepeatDim", "BlackLevel",
    "BlackLevelDeltaH", "BlackLevelDeltaV", "WhiteLevel", "DefaultScale",
    "BestQualityScale", "DefaultCropOrigin", "DefaultCropSize", "ColorMatrix1",
    "ColorMatrix2", "CameraCalibration1", "CameraCalibration2", "ReductionMatrix1",
    "ReductionMatrix2", "AnalogBalance", "AsShotNeutral", "AsShotWhiteXY",
    "BaselineExposure", "BaselineNoise", "BaselineSharpness", "BayerGreenSplit",
    "LinearResponseLimits", "CameraSerialNumber", "LensInfo", "ChromaBlurRadius",
    "AntialiasStrength", "ShadowScale", "DNGPrivateData", "MakerNoteSafety",
    "CalibrationIlluminant1", "CalibrationIlluminant2", "BestQualityScale",
    "RawDataUniqueID", "OriginalRawFileName", "AnalogBalanceTag",
];

/// Parsed snapshot of one directory (main IFD or a custom/sub directory).
#[derive(Debug, Clone, PartialEq)]
pub struct DirectoryInfo {
    /// File offset of this directory.
    pub offset: u64,
    /// File offset of the next directory in the main chain, if any.
    pub next_offset: Option<u64>,
    /// `ImageWidth` (256) as stored, 0 when absent.
    pub width: u32,
    /// `ImageLength` (257) as stored, 0 when absent.
    pub height: u32,
    /// `SubfileType` defaulted (254).
    pub subfile_type: u32,
    /// `Threshholding` defaulted (263).
    pub threshholding: u16,
    /// `BitsPerSample` values as stored (258); `[1]` when absent.
    pub bits_per_sample: Vec<u16>,
    /// `SamplesPerPixel` defaulted (277).
    pub samples_per_pixel: u16,
    /// `ExtraSamples` values as stored (338), empty when absent.
    pub extra_samples: Vec<u16>,
    /// `PhotometricInterpretation` (262), `None` when absent.
    pub photometric: Option<u16>,
    /// `PlanarConfiguration` defaulted (284).
    pub planar_config: u16,
    /// `Compression` defaulted (259).
    pub compression: u16,
    /// `RowsPerStrip` defaulted (278); `u32::MAX` when absent.
    pub rows_per_strip: u32,
    /// `TileWidth` (322).
    pub tile_width: u32,
    /// `TileLength` (323).
    pub tile_length: u32,
    /// `TileDepth` defaulted (32998).
    pub tile_depth: u32,
    /// `ImageDepth` defaulted (32997).
    pub image_depth: u32,
    /// `Predictor` (317) when present.
    pub predictor: Option<u16>,
    /// `FillOrder` defaulted (266).
    pub fill_order: u16,
    /// `Orientation` defaulted (274).
    pub orientation: u16,
    /// `SampleFormat` values as stored (339); `[1]` when absent.
    pub sample_format: Vec<u16>,
    /// `MinSampleValue` defaulted (280).
    pub min_sample_value: u16,
    /// `ResolutionUnit` defaulted (296).
    pub resolution_unit: u16,
    /// `YCbCrSubsampling` defaulted (530).
    pub ycbcr_subsampling: [u16; 2],
    /// `YCbCrPositioning` defaulted (531).
    pub ycbcr_positioning: u16,
    /// `ColorMap` (320) as stored (three concatenated planes), empty when absent.
    pub colormap: Vec<u16>,
    /// `WhitePoint` (318) when present.
    pub white_point: Option<[f32; 2]>,
    /// `ReferenceBlackWhite` (532) when present.
    pub reference_black_white: Option<[f32; 6]>,
    /// `StripOffsets` (273).
    pub strip_offsets: Vec<u64>,
    /// `StripByteCounts` (279).
    pub strip_byte_counts: Vec<u64>,
    /// `TileOffsets` (324).
    pub tile_offsets: Vec<u64>,
    /// `TileByteCounts` (325).
    pub tile_byte_counts: Vec<u64>,
    /// Whether tile offsets are present.
    pub is_tiled: bool,
    /// Tag numbers present in this directory, ascending.
    pub present_tags: Vec<u32>,
}

impl DirectoryInfo {
    /// First `BitsPerSample` value (libtiff uses a single scalar).
    pub fn bits_per_sample_scalar(&self) -> u16 {
        self.bits_per_sample.first().copied().unwrap_or(1)
    }

    /// BitsPerSample for `sample` (scalar when the tag stored one value).
    pub fn bits_per_sample_at(&self, sample: usize) -> u16 {
        self.bits_per_sample
            .get(sample)
            .copied()
            .unwrap_or_else(|| self.bits_per_sample_scalar())
    }

    /// First `SampleFormat` value (1 = uint when absent).
    pub fn sample_format_scalar(&self) -> u16 {
        self.sample_format.first().copied().unwrap_or(1)
    }

    /// `SampleFormat` for `sample` (scalar when the tag stored one value).
    pub fn sample_format_at(&self, sample: usize) -> u16 {
        self.sample_format
            .get(sample)
            .copied()
            .unwrap_or_else(|| self.sample_format_scalar())
    }

    /// Number of extra samples (`td_extrasamples`).
    pub fn extra_samples_count(&self) -> u16 {
        self.extra_samples.len() as u16
    }

    /// Colour channels: samples per pixel minus extra samples (saturating).
    pub fn color_channels(&self) -> u16 {
        self.samples_per_pixel
            .saturating_sub(self.extra_samples_count())
    }

    /// Effective rows per strip: `RowsPerStrip` capped at image length.
    pub fn effective_rows_per_strip(&self) -> u32 {
        if self.rows_per_strip == 0 {
            0
        } else {
            self.rows_per_strip.min(self.height)
        }
    }

    /// Convert to the geometry view used by [`crate::geometry`].
    pub fn geometry(&self) -> ImageGeometry {
        let (tile_width, tile_length) = if self.is_tiled {
            (self.tile_width, self.tile_length)
        } else {
            let tl = if self.rows_per_strip == u32::MAX {
                self.height
            } else {
                self.rows_per_strip
            };
            (self.width, tl)
        };
        ImageGeometry {
            image_width: self.width,
            image_length: self.height,
            image_depth: self.image_depth,
            tile_width,
            tile_length,
            tile_depth: self.tile_depth,
            bits_per_sample: self.bits_per_sample_scalar(),
            samples_per_pixel: self.samples_per_pixel,
            planar_config: self.planar_config,
            photometric: self.photometric.unwrap_or(1),
            rows_per_strip: self.rows_per_strip,
            ycbcr_subsampling: (self.ycbcr_subsampling[0], self.ycbcr_subsampling[1]),
            upsampled: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DirMode {
    Main,
    Custom { offset: u64 },
}

#[derive(Debug)]
struct CachedStrip {
    strip: u32,
    data: Vec<u8>,
}

/// A TIFF document: a seekable reader, its directory snapshots, a field
/// registry and open options.  Construct with [`TiffDocument::open`].
#[derive(Debug)]
pub struct TiffDocument<R: Read + Seek> {
    decoder: Decoder<R>,
    options: OpenOptions,
    registry: FieldRegistry,
    info: DirectoryInfo,
    geometry: ImageGeometry,
    tag_map: IfdTagMap,
    values: BTreeMap<u32, IfdValue>,
    main_index: u32,
    first_offset: u64,
    main_offsets: Option<Vec<u64>>,
    mode: DirMode,
    decoder_matches: bool,
    cumulated_alloc: u64,
    scanline_cache: Option<CachedStrip>,
    big_endian_file: bool,
    bigtiff_file: bool,
    jpeg_color_mode: i32,
    /// Tags that arrived via `read_custom_directory` field info.
    custom_tags: HashSet<u32>,
}

impl<R: Read + Seek> TiffDocument<R> {
    /// Open a document with default options. Reads the first directory.
    pub fn open(reader: R) -> CoreResult<Self> {
        Self::open_with_options(reader, OpenOptions::default())
    }

    /// Alias for [`Self::open`] (C `TIFFOpen`).
    pub fn new(reader: R) -> CoreResult<Self> {
        Self::open(reader)
    }

    /// Open a document with the given options.
    pub fn open_with_options(mut reader: R, options: OpenOptions) -> CoreResult<Self> {
        let bigtiff_file = peek_bigtiff(&mut reader);
        let mut decoder = Decoder::new(reader)?;
        let mut limits = tiff::decoder::Limits::default();
        if options.max_single_mem_alloc > 0 {
            let cap = usize::try_from(options.max_single_mem_alloc).unwrap_or(usize::MAX);
            if cap < limits.decoding_buffer_size {
                limits.decoding_buffer_size = cap;
            }
            if cap < limits.intermediate_buffer_size {
                limits.intermediate_buffer_size = cap;
            }
        }
        decoder = decoder.with_limits(limits);
        let big_endian_file = matches!(decoder.byte_order(), ByteOrder::BigEndian);
        let first_offset = decoder.ifd_pointer().map(|p| p.0).unwrap_or(0);
        let mut doc = TiffDocument {
            decoder,
            options,
            registry: FieldRegistry::standard(),
            info: empty_info(first_offset),
            geometry: ImageGeometry::default(),
            tag_map: IfdTagMap::new(),
            values: BTreeMap::new(),
            main_index: 0,
            first_offset,
            main_offsets: None,
            mode: DirMode::Main,
            decoder_matches: true,
            cumulated_alloc: 0,
            scanline_cache: None,
            big_endian_file,
            bigtiff_file,
            jpeg_color_mode: 0,
            custom_tags: HashSet::new(),
        };
        doc.rebuild_main_snapshot();
        let ifd_alloc = (doc.info.present_tags.len() as u64)
            .saturating_mul(12)
            .max(12);
        doc.check_alloc(ifd_alloc)?;
        Ok(doc)
    }

    /// Alias for [`Self::open_with_options`].
    pub fn with_options(reader: R, options: OpenOptions) -> CoreResult<Self> {
        Self::open_with_options(reader, options)
    }

    /// The open options this document was created with.
    pub fn options(&self) -> &OpenOptions {
        &self.options
    }

    /// The field registry in effect for this document.
    pub fn field_registry(&self) -> &FieldRegistry {
        &self.registry
    }

    /// Alias for [`Self::field_registry`].
    pub fn registry(&self) -> &FieldRegistry {
        &self.registry
    }

    /// Mutable access to the field registry.
    pub fn field_registry_mut(&mut self) -> &mut FieldRegistry {
        &mut self.registry
    }

    /// Alias for [`Self::field_registry_mut`].
    pub fn registry_mut(&mut self) -> &mut FieldRegistry {
        &mut self.registry
    }

    /// Merge additional field definitions into the registry
    /// (C `TIFFMergeFieldInfo`).
    pub fn merge_field_info(&mut self, fields: &[FieldInfo]) {
        self.registry.merge_field_info(fields);
    }

    /// Install and immediately apply a tag extender
    /// (C `TIFFSetTagExtender`): the callback receives the registry
    /// and typically merges custom fields into it.
    pub fn set_tag_extender<F>(&mut self, extender: F)
    where
        F: Fn(&mut FieldRegistry) + Send + Sync + 'static,
    {
        self.registry.set_tag_extender(extender);
        self.registry.apply_tag_extender();
    }

    /// Current directory snapshot.
    pub fn info(&self) -> &DirectoryInfo {
        &self.info
    }

    /// Alias for [`Self::info`].
    pub fn directory_info(&self) -> &DirectoryInfo {
        &self.info
    }

    /// Current directory tags as an [`IfdTagMap`] (shaped values).
    pub fn tag_map(&self) -> &IfdTagMap {
        &self.tag_map
    }

    /// `(width, height)` of the current directory.
    pub fn dimensions(&self) -> (u32, u32) {
        (self.info.width, self.info.height)
    }

    /// Whether the file is big-endian (`MM`).
    pub fn is_big_endian(&self) -> bool {
        self.big_endian_file
    }

    /// Whether the file byte order differs from the host byte order.
    pub fn is_byte_swapped(&self) -> bool {
        cfg!(target_endian = "little") == self.big_endian_file
    }

    /// Whether the file is a BigTIFF.
    pub fn is_big_tiff(&self) -> bool {
        self.bigtiff_file
    }

    /// Whether the current image is tiled.
    pub fn is_tiled(&self) -> bool {
        self.info.is_tiled
    }

    /// Access the underlying reader (position is unspecified).
    pub fn inner(&mut self) -> &mut R {
        self.decoder.inner()
    }

    /// Geometry view of the current directory.
    pub fn geometry(&self) -> &ImageGeometry {
        &self.geometry
    }

    /// Set `TIFFTAG_JPEGCOLORMODE` (`0` = raw YCbCr, `1` = `JPEGCOLORMODE_RGB`).
    pub fn set_jpeg_color_mode(&mut self, mode: i32) {
        self.jpeg_color_mode = mode;
        self.geometry.upsampled =
            mode == 1 && self.info.compression == 7 && self.info.photometric == Some(6);
        self.scanline_cache = None;
    }

    /// Current `TIFFTAG_JPEGCOLORMODE` value.
    pub fn jpeg_color_mode(&self) -> i32 {
        self.jpeg_color_mode
    }

    // ---- geometry conveniences (delegate to crate::geometry) ----

    /// `TIFFScanlineSize64`.
    pub fn scanline_size_64(&self) -> u64 {
        self.geometry.scanline_size_64()
    }
    /// `TIFFScanlineSize`.
    pub fn scanline_size(&self) -> u32 {
        self.geometry.scanline_size()
    }
    /// `TIFFRasterScanlineSize64`.
    pub fn raster_scanline_size_64(&self) -> u64 {
        self.geometry.raster_scanline_size_64()
    }
    /// `TIFFRasterScanlineSize`.
    pub fn raster_scanline_size(&self) -> u32 {
        self.geometry.raster_scanline_size()
    }
    /// `TIFFStripSize64`.
    pub fn strip_size_64(&self) -> u64 {
        self.geometry.strip_size_64()
    }
    /// `TIFFStripSize`.
    pub fn strip_size(&self) -> u32 {
        self.geometry.strip_size()
    }
    /// `TIFFVStripSize64`.
    pub fn vstrip_size_64(&self, nrows: u32) -> u64 {
        self.geometry.vstrip_size_64(nrows)
    }
    /// `TIFFRawStripSize64` for `strip` (from `StripByteCounts`, or
    /// `TileByteCounts` when tiled, mirroring `TIFFGetStrileByteCount`).
    pub fn raw_strip_size_64(&self, strip: u32) -> u64 {
        let counts = if self.info.is_tiled {
            &self.info.tile_byte_counts
        } else {
            &self.info.strip_byte_counts
        };
        self.geometry.raw_strip_size_64(strip, counts)
    }
    /// `TIFFTileSize64`.
    pub fn tile_size_64(&self) -> u64 {
        self.geometry.tile_size_64()
    }
    /// `TIFFTileSize`.
    pub fn tile_size(&self) -> u32 {
        self.geometry.tile_size()
    }
    /// `TIFFVTileSize64`.
    pub fn vtile_size_64(&self, nrows: u32) -> u64 {
        self.geometry.vtile_size_64(nrows)
    }
    /// `TIFFTileRowSize64`.
    pub fn tile_row_size_64(&self) -> u64 {
        self.geometry.tile_row_size_64()
    }
    /// `TIFFNumberOfStrips`.
    pub fn number_of_strips(&self) -> u32 {
        self.geometry.number_of_strips()
    }
    /// `TIFFNumberOfTiles`.
    pub fn number_of_tiles(&self) -> u32 {
        self.geometry.number_of_tiles()
    }
    /// `TIFFComputeStrip`.
    pub fn compute_strip(&self, row: u32, sample: u16) -> u32 {
        self.geometry.compute_strip(row, sample)
    }
    /// `TIFFComputeTile`.
    pub fn compute_tile(&self, x: u32, y: u32, z: u32, sample: u16) -> u32 {
        self.geometry.compute_tile(x, y, z, sample)
    }
    /// `TIFFCheckTile`.
    pub fn check_tile(&self, x: u32, y: u32, z: u32, sample: u16) -> bool {
        self.geometry.check_tile(x, y, z, sample)
    }
    /// `TIFFGetStrileOffset` (0 if out of range).
    pub fn get_strile_offset(&self, strile: u32) -> u64 {
        if self.info.is_tiled {
            self.info.tile_offsets.get(strile as usize).copied().unwrap_or(0)
        } else {
            self.info.strip_offsets.get(strile as usize).copied().unwrap_or(0)
        }
    }
    /// `TIFFGetStrileByteCount` (0 if out of range).
    pub fn get_strile_byte_count(&self, strile: u32) -> u64 {
        if self.info.is_tiled {
            self.info.tile_byte_counts.get(strile as usize).copied().unwrap_or(0)
        } else {
            self.info.strip_byte_counts.get(strile as usize).copied().unwrap_or(0)
        }
    }

    // ---- directory navigation ----

    /// Index (0-based) of the current main-chain directory.
    /// In a custom directory this is the last main-chain index visited.
    pub fn current_directory(&self) -> u32 {
        self.main_index
    }

    /// File offset of the current directory (`TIFFCurrentDirOffset`).
    pub fn current_dir_offset(&self) -> u64 {
        match self.mode {
            DirMode::Custom { offset } => offset,
            DirMode::Main => self.info.offset,
        }
    }

    /// Number of directories in the main IFD chain
    /// (`TIFFNumberOfDirectories`), following `NextIFD` links with cycle
    /// protection.
    pub fn number_of_directories(&mut self) -> CoreResult<u32> {
        Ok(self.ensure_main_offsets()?.len() as u32)
    }

    /// Whether the current directory is the last main-chain directory
    /// (`TIFFLastDirectory`).
    pub fn is_last_directory(&self) -> bool {
        self.info.next_offset.is_none()
    }

    /// Position on the last main-chain directory (`TIFFLastDirectory` seek helper).
    /// Returns the new current directory index.
    pub fn last_directory(&mut self) -> CoreResult<u32> {
        let offsets = self.ensure_main_offsets()?;
        if offsets.is_empty() {
            return Err(TiffCoreError::InvalidDirectory(0));
        }
        let last = (offsets.len() - 1) as u32;
        self.set_directory(last)?;
        Ok(last)
    }

    /// Position on main-chain directory `n` (`TIFFSetDirectory`).
    pub fn set_directory(&mut self, n: u32) -> CoreResult<()> {
        let offsets = self.ensure_main_offsets()?;
        let Some(&offset) = offsets.get(n as usize) else {
            return Err(TiffCoreError::InvalidDirectory(n));
        };
        match self.decoder.seek_to_image(n as usize) {
            Ok(()) => {
                self.main_index = n;
                self.decoder_matches = true;
                self.rebuild_main_snapshot();
                Ok(())
            }
            Err(_) => {
                // The directory exists in the chain but image-tiff's
                // strict image parser rejects it as an image. Fall back
                // to a lenient custom snapshot so its tags stay readable.
                self.load_custom_snapshot(offset, &[])?;
                self.main_index = n;
                Ok(())
            }
        }
    }

    /// Whether another main-chain directory follows the current one.
    pub fn more_images(&self) -> bool {
        self.info.next_offset.is_some()
    }

    /// Advance to the next main-chain directory (`TIFFReadDirectory`
    /// semantics). Returns `Ok(true)` when a directory was loaded and
    /// `Ok(false)` when there is no next directory.
    pub fn read_directory(&mut self) -> CoreResult<bool> {
        self.next_image()
    }

    /// Advance to the next main-chain directory. See [`Self::read_directory`].
    pub fn next_image(&mut self) -> CoreResult<bool> {
        if !self.decoder_matches {
            if self.decoder.seek_to_image(self.main_index as usize).is_ok() {
                self.decoder_matches = true;
            }
        }
        match self.decoder.next_image() {
            Ok(()) => {
                self.main_index += 1;
                self.decoder_matches = true;
                self.rebuild_main_snapshot();
                Ok(true)
            }
            Err(_) => {
                // Fall back to the offset chain (directories image-tiff
                // cannot parse as images still advance leniently).
                let offsets = self.ensure_main_offsets()?;
                let next_idx = self.main_index as usize + 1;
                if next_idx < offsets.len() {
                    let offset = offsets[next_idx];
                    self.load_custom_snapshot(offset, &[])?;
                    self.main_index = next_idx as u32;
                    Ok(true)
                } else {
                    Ok(false)
                }
            }
        }
    }

    /// Read the directory at `offset` as the current (sub) directory
    /// (`TIFFSetSubDirectory`). Main-chain offsets position on that
    /// directory; other offsets load a lenient custom snapshot.
    pub fn set_sub_directory(&mut self, offset: u64) -> CoreResult<()> {
        if offset == 0 {
            return Err(TiffCoreError::InvalidArgument(
                "TIFFSetSubDirectory: offset 0".to_string(),
            ));
        }
        let offsets = self.ensure_main_offsets()?;
        if let Some(pos) = offsets.iter().position(|o| *o == offset) {
            return self.set_directory(pos as u32);
        }
        self.load_custom_snapshot(offset, &[])
    }

    /// Read an EXIF directory at `offset` (`TIFFReadEXIFDirectory`):
    /// the directory's tags become the current tag set.
    pub fn read_exif_directory(&mut self, offset: u64) -> CoreResult<()> {
        self.load_custom_snapshot(offset, &[])
    }

    /// Read a GPS directory at `offset` (`TIFFReadGPSDirectory`).
    pub fn read_gps_directory(&mut self, offset: u64) -> CoreResult<()> {
        self.load_custom_snapshot(offset, &[])
    }

    /// Read an arbitrary directory at `offset` with caller-supplied field
    /// definitions (`TIFFReadCustomDirectory`): its tags become the
    /// current tag set, and tags named by `fields` count as custom tags
    /// for the tag-list queries while this directory is current.
    pub fn read_custom_directory(&mut self, offset: u64, fields: &[FieldInfo]) -> CoreResult<()> {
        self.load_custom_snapshot(offset, fields)
    }

    /// The main-chain directory following the current one, if it is a
    /// sub-directory offset stored in the current directory (tag 330).
    pub fn sub_directory_offsets(&self) -> Vec<u64> {
        match self.values.get(&T_SUBIFD) {
            Some(v) => v.clone().into_u64_vec().unwrap_or_default(),
            None => Vec::new(),
        }
    }

    /// Offset of the EXIF directory referenced by the current directory.
    pub fn exif_directory_offset(&self) -> Option<u64> {
        self.values.get(&T_EXIFIFD).and_then(|v| v.clone().into_u64().ok())
    }

    /// Offset of the GPS directory referenced by the current directory.
    pub fn gps_directory_offset(&self) -> Option<u64> {
        self.values.get(&T_GPSIFD).and_then(|v| v.clone().into_u64().ok())
    }

    // ---- tag access ----

    /// Whether `tag` is present in the current directory.
    pub fn has_tag(&self, tag: u32) -> bool {
        self.values.contains_key(&tag)
    }

    /// Tags present in the current directory, ascending.
    pub fn present_tags(&self) -> &[u32] {
        &self.info.present_tags
    }

    /// Shaped value of a present tag (`TIFFGetField` out-parameter form),
    /// or `None` when absent.  `ColorMap` (320) is returned as
    /// [`TagValue::ThreeU16`] with three planes of `1 << bps` entries.
    pub fn get_field(&self, tag: u32) -> Option<TagValue> {
        let t16 = u16::try_from(tag).ok()?;
        self.tag_map.get(t16).cloned()
    }

    /// Shaped value of a present tag, or [`TiffCoreError::TagNotFound`].
    pub fn get_tag(&self, tag: u32) -> CoreResult<TagValue> {
        self.get_field(tag).ok_or(TiffCoreError::TagNotFound(tag))
    }

    /// Value of a tag with libtiff `TIFFGetFieldDefaulted` semantics:
    /// the present value if any, otherwise the directory default.
    /// `Predictor` (317) yields `None` for codecs that are not
    /// predictor-capable, and `Some(1)` for capable codecs when absent.
    pub fn get_field_defaulted(&self, tag: u32) -> Option<TagValue> {
        if tag == T_PREDICTOR {
            if !is_predictor_capable(self.info.compression) {
                return None;
            }
            return Some(self.get_field(tag).unwrap_or(TagValue::U16(1)));
        }
        let t16 = u16::try_from(tag).ok()?;
        self.tag_map.get_defaulted(t16)
    }

    /// [`Self::get_field_defaulted`] returning an error when absent.
    pub fn get_tag_defaulted(&self, tag: u32) -> CoreResult<TagValue> {
        self.get_field_defaulted(tag)
            .ok_or(TiffCoreError::TagNotFound(tag))
    }

    /// Number of custom tags in the current directory
    /// (`TIFFGetTagListCount`): tags whose field is registered `FIELD_CUSTOM`
    /// in libtiff, tags with no standard field, and tags supplied through
    /// [`Self::read_custom_directory`].
    pub fn get_tag_list_count(&self) -> usize {
        self.tag_list().len()
    }

    /// Tag number at position `index` in the custom tag list
    /// (`TIFFGetTagListEntry`); `u32::MAX` when out of range, as in C.
    pub fn get_tag_list_entry(&self, index: usize) -> u32 {
        self.tag_list().get(index).copied().unwrap_or(u32::MAX)
    }

    /// Checked [`Self::get_tag_list_entry`].
    pub fn get_tag_list_entry_checked(&self, index: usize) -> Option<u32> {
        self.tag_list().get(index).copied()
    }

    fn tag_list(&self) -> Vec<u32> {
        self.info
            .present_tags
            .iter()
            .copied()
            .filter(|&tag| self.is_custom_tag(tag))
            .collect()
    }

    fn is_custom_tag(&self, tag: u32) -> bool {
        if self.custom_tags.contains(&tag) {
            return true;
        }
        match self.registry.field_with_tag(tag) {
            None => true,
            Some(field) => {
                CUSTOM_FIELD_NAMES.contains(&field.name)
                    || crate::fields::field_with_tag(tag).is_none()
            }
        }
    }

    // ---- raw chunk access ----

    /// Read exact raw (compressed) strip bytes (`TIFFReadRawStrip`).
    /// Returns the number of bytes copied.
    pub fn read_raw_strip(&mut self, strip: u32, out: &mut [u8]) -> CoreResult<usize> {
        if self.info.is_tiled {
            return Err(TiffCoreError::InvalidArgument(
                "TIFFReadRawStrip: Can not read scanlines from a tiled image".to_string(),
            ));
        }
        self.read_raw_chunk(strip, false, out)
    }

    /// Read exact raw (compressed) tile bytes (`TIFFReadRawTile`).
    /// Returns the number of bytes copied.
    pub fn read_raw_tile(&mut self, tile: u32, out: &mut [u8]) -> CoreResult<usize> {
        if !self.info.is_tiled {
            return Err(TiffCoreError::InvalidArgument(
                "TIFFReadRawTile: Can not read tiles from a striped image".to_string(),
            ));
        }
        self.read_raw_chunk(tile, true, out)
    }

    fn read_raw_chunk(&mut self, index: u32, is_tile: bool, out: &mut [u8]) -> CoreResult<usize> {
        let (offset, bytecount) = self.strile_range(index, is_tile)?;
        let n = usize::try_from(bytecount)
            .map_err(|_| TiffCoreError::LimitsExceeded("raw chunk too large".to_string()))?;
        if out.len() < n {
            return Err(TiffCoreError::InsufficientBuffer {
                needed: n,
                provided: out.len(),
            });
        }
        self.check_alloc(bytecount)?;
        let reader = self.decoder.inner();
        reader.seek(SeekFrom::Start(offset))?;
        reader.read_exact(&mut out[..n])?;
        Ok(n)
    }

    fn read_raw_chunk_vec(&mut self, index: u32, is_tile: bool) -> CoreResult<Vec<u8>> {
        let (offset, bytecount) = self.strile_range(index, is_tile)?;
        self.check_alloc(bytecount)?;
        let n = usize::try_from(bytecount)
            .map_err(|_| TiffCoreError::LimitsExceeded("raw chunk too large".to_string()))?;
        let reader = self.decoder.inner();
        let file_len = reader.seek(SeekFrom::End(0))?;
        if offset > file_len || bytecount > file_len - offset {
            return Err(TiffCoreError::Io(std::io::Error::from(
                std::io::ErrorKind::UnexpectedEof,
            )));
        }
        let mut buf = vec![0u8; n];
        reader.seek(SeekFrom::Start(offset))?;
        reader.read_exact(&mut buf)?;
        Ok(buf)
    }

    fn strile_range(&self, index: u32, is_tile: bool) -> CoreResult<(u64, u64)> {
        let (offsets, counts): (&[u64], &[u64]) = if is_tile {
            (&self.info.tile_offsets, &self.info.tile_byte_counts)
        } else {
            (&self.info.strip_offsets, &self.info.strip_byte_counts)
        };
        let Some((&offset, &count)) = offsets
            .get(index as usize)
            .zip(counts.get(index as usize))
        else {
            return Err(if is_tile {
                TiffCoreError::TileOutOfRange(index)
            } else {
                TiffCoreError::StripOutOfRange(index)
            });
        };
        Ok((offset, count))
    }

    // ---- encoded chunk access ----

    /// Read and decode a strip (`TIFFReadEncodedStrip`): decompression,
    /// predictor and host-endian swap are applied; WhiteIsZero inversion
    /// is **not** applied. Returns bytes written (the strip's decoded
    /// size for this strip, short for the last strip).
    pub fn read_encoded_strip(&mut self, strip: u32, out: &mut [u8]) -> CoreResult<usize> {
        if self.info.is_tiled {
            return Err(TiffCoreError::InvalidArgument(
                "TIFFReadEncodedStrip: Can not read scanlines from a tiled image".to_string(),
            ));
        }
        if (strip as usize) >= self.info.strip_offsets.len() {
            return Err(TiffCoreError::StripOutOfRange(strip));
        }
        let data = self.decode_encoded_chunk(strip, false, ChunkMode::Encoded)?;
        copy_to_out(&data, out)
    }

    /// Read and decode a tile (`TIFFReadEncodedTile`): full padded tile
    /// buffer, no WhiteIsZero inversion. Returns bytes written.
    pub fn read_encoded_tile(&mut self, tile: u32, out: &mut [u8]) -> CoreResult<usize> {
        if !self.info.is_tiled {
            return Err(TiffCoreError::InvalidArgument(
                "TIFFReadEncodedTile: Can not read tiles from a striped image".to_string(),
            ));
        }
        if (tile as usize) >= self.info.tile_offsets.len() {
            return Err(TiffCoreError::TileOutOfRange(tile));
        }
        let data = self.decode_encoded_chunk(tile, true, ChunkMode::Encoded)?;
        copy_to_out(&data, out)
    }

    /// Read one scanline (`TIFFReadScanline`) with strip caching:
    /// each strip is decoded once and rows are sliced from it.
    /// `sample` selects the plane for separate-planar images.
    pub fn read_scanline(&mut self, out: &mut [u8], row: u32, sample: u16) -> CoreResult<()> {
        if self.info.is_tiled {
            return Err(TiffCoreError::InvalidArgument(
                "Can not read scanlines from a tiled image".to_string(),
            ));
        }
        if row >= self.info.height {
            return Err(TiffCoreError::CoordinatesOutOfRange(format!(
                "{row}: Row out of range, max {}",
                self.info.height.saturating_sub(1)
            )));
        }
        if self.info.planar_config == 2 && sample >= self.info.samples_per_pixel {
            return Err(TiffCoreError::CoordinatesOutOfRange(format!(
                "{sample}: Sample out of range, max {}",
                self.info.samples_per_pixel.saturating_sub(1)
            )));
        }
        let eff_rps = self.info.effective_rows_per_strip();
        if eff_rps == 0 {
            return Err(TiffCoreError::InvalidArgument(
                "Cannot compute strip: RowsPerStrip is zero".to_string(),
            ));
        }
        if self.info.compression == 7
            && self.info.photometric == Some(6)
            && self.info.planar_config == 1
            && self.info.ycbcr_subsampling != [1, 1]
        {
            // C installs DecodeRowError for downsampled JPEG (RAW mode).
            let msg = "scanline oriented access is not supported for downsampled JPEG \
                       compressed images, consider enabling TIFFTAG_JPEGCOLORMODE as \
                       JPEGCOLORMODE_RGB.";
            self.options.emit_error("TIFFReadScanline", msg);
            return Err(TiffCoreError::InvalidArgument(msg.to_string()));
        }
        let scanline = usize::try_from(self.geometry.scanline_size_64())
            .map_err(|_| TiffCoreError::InvalidGeometry("scanline size overflow"))?;
        if scanline == 0 {
            return Err(TiffCoreError::InvalidArgument(
                "Computed scanline size is zero".to_string(),
            ));
        }
        if out.len() < scanline {
            return Err(TiffCoreError::InsufficientBuffer {
                needed: scanline,
                provided: out.len(),
            });
        }
        let strips_per_plane = self.strips_per_plane();
        if strips_per_plane == 0 {
            return Err(TiffCoreError::StripOutOfRange(0));
        }
        let in_plane = row / eff_rps;
        let strip = if self.info.planar_config == 2 {
            in_plane + u32::from(sample) * strips_per_plane
        } else {
            in_plane
        };
        let need_decode = match &self.scanline_cache {
            Some(cache) => cache.strip != strip,
            None => true,
        };
        if need_decode {
            let data = self.decode_encoded_chunk(strip, false, ChunkMode::Encoded)?;
            self.scanline_cache = Some(CachedStrip { strip, data });
        }
        let cache = self.scanline_cache.as_ref().unwrap();
        let within = (row - in_plane * eff_rps) as usize;
        let start = within * scanline;
        let avail = cache.data.len().saturating_sub(start);
        let copied = avail.min(scanline);
        if copied > 0 {
            out[..copied].copy_from_slice(&cache.data[start..start + copied]);
        }
        if copied < scanline {
            out[copied..scanline].fill(0);
        }
        Ok(())
    }

    /// Read a tile by coordinates (`TIFFReadTile`): full padded tile
    /// buffer. Returns bytes written.
    pub fn read_tile(
        &mut self,
        out: &mut [u8],
        x: u32,
        y: u32,
        z: u32,
        sample: u16,
    ) -> CoreResult<usize> {
        if !self.info.is_tiled {
            return Err(TiffCoreError::InvalidArgument(
                "TIFFReadTile: Can not read tiles from a striped image".to_string(),
            ));
        }
        if !self.geometry.check_tile(x, y, z, sample) {
            return Err(TiffCoreError::CoordinatesOutOfRange(format!(
                "tile coordinates ({x}, {y}, {z}, sample {sample}) out of range"
            )));
        }
        let tile = self.geometry.compute_tile(x, y, z, sample);
        self.read_encoded_tile(tile, out)
    }

    // ---- internal helpers ----

    pub(crate) fn check_alloc(&mut self, size: u64) -> CoreResult<()> {
        if self.options.max_single_mem_alloc > 0
            && size > self.options.max_single_mem_alloc as u64
        {
            let msg = format!(
                "allocation of {size} bytes exceeds max_single_mem_alloc {}",
                self.options.max_single_mem_alloc
            );
            self.options.emit_error("_TIFFmallocExt", &msg);
            return Err(TiffCoreError::LimitsExceeded(msg));
        }
        if self.options.max_cumulated_mem_alloc > 0 {
            let new_total = self.cumulated_alloc.saturating_add(size);
            if new_total > self.options.max_cumulated_mem_alloc as u64 {
                let msg = format!(
                    "cumulated allocation of {} + {size} bytes exceeds \
                     max_cumulated_mem_alloc {}",
                    self.cumulated_alloc, self.options.max_cumulated_mem_alloc
                );
                self.options.emit_error("_TIFFmallocExt", &msg);
                return Err(TiffCoreError::LimitsExceeded(msg));
            }
            self.cumulated_alloc = new_total;
        }
        Ok(())
    }

    fn rebuild_main_snapshot(&mut self) {
        let offset = self
            .decoder
            .ifd_pointer()
            .map(|p| p.0)
            .unwrap_or(self.info.offset);
        let next_offset = {
            let ifd = self.decoder.image_ifd();
            ifd.directory().next().map(|p| p.0)
        };
        let mut values: BTreeMap<u32, IfdValue> = BTreeMap::new();
        for item in self.decoder.tag_iter() {
            if let Ok((tag, value)) = item {
                values.insert(u32::from(tag.to_u16()), value);
            }
        }
        self.values = values;
        self.info = build_info(&self.values, offset, next_offset);
        self.geometry = self.info.geometry();
        self.tag_map = build_tag_map(&self.values, &self.info);
        self.mode = DirMode::Main;
        self.jpeg_color_mode = 0;
        self.custom_tags.clear();
        self.scanline_cache = None;
        self.warn_unknown_tags();
    }

    fn warn_unknown_tags(&self) {
        if !self.options.warn_about_unknown_tags || self.options.warning_handler.is_none() {
            return;
        }
        for tag in &self.info.present_tags {
            if self.registry.field_with_tag(*tag).is_none()
                && crate::fields::field_with_tag(*tag).is_none()
            {
                self.options.emit_warning(
                    "TIFFReadDirectory",
                    &format!("unknown tag {tag}"),
                );
            }
        }
    }

    fn load_custom_snapshot(&mut self, offset: u64, fields: &[FieldInfo]) -> CoreResult<()> {
        if offset == 0 {
            return Err(TiffCoreError::InvalidArgument(
                "directory offset 0".to_string(),
            ));
        }
        let dir = self.decoder.read_directory(IfdPointer(offset))?;
        let next_offset = dir.next().map(|p| p.0);
        let mut values: BTreeMap<u32, IfdValue> = BTreeMap::new();
        {
            let ifd = self.decoder.read_directory_tags(&dir);
            for item in ifd.tag_iter() {
                if let Ok((tag, value)) = item {
                    values.insert(u32::from(tag.to_u16()), value);
                }
            }
        }
        self.values = values;
        self.info = build_info(&self.values, offset, next_offset);
        self.geometry = self.info.geometry();
        self.tag_map = build_tag_map(&self.values, &self.info);
        self.mode = DirMode::Custom { offset };
        self.decoder_matches = false;
        self.jpeg_color_mode = 0;
        self.custom_tags = fields.iter().map(|f| f.tag).collect();
        self.scanline_cache = None;
        self.warn_unknown_tags();
        Ok(())
    }

    fn ensure_main_offsets(&mut self) -> CoreResult<Vec<u64>> {
        if let Some(offsets) = &self.main_offsets {
            return Ok(offsets.clone());
        }
        let mut offsets = Vec::new();
        let mut seen: HashSet<u64> = HashSet::new();
        let mut cur = self.first_offset;
        while cur != 0 && seen.insert(cur) {
            let dir = self.decoder.read_directory(IfdPointer(cur))?;
            offsets.push(cur);
            match dir.next() {
                Some(p) => cur = p.0,
                None => break,
            }
        }
        self.main_offsets = Some(offsets.clone());
        Ok(offsets)
    }

    fn strips_per_plane(&self) -> u32 {
        let eff = self.info.effective_rows_per_strip();
        if eff == 0 || self.info.height == 0 {
            return 0;
        }
        self.info.height.div_ceil(eff)
    }

    /// Strips per plane as libtiff counts them for strip index math
    /// (using the uncapped RowsPerStrip, `u32::MAX` meaning one strip).
    fn strip_rows_actual(&self, strip: u32) -> CoreResult<u32> {
        let eff = self.info.effective_rows_per_strip();
        if eff == 0 {
            return Err(TiffCoreError::InvalidArgument(
                "rowsperstrip is zero".to_string(),
            ));
        }
        let spp = self.strips_per_plane();
        if spp == 0 {
            return Err(TiffCoreError::StripOutOfRange(strip));
        }
        let in_plane = strip % spp;
        let start = in_plane.saturating_mul(eff);
        Ok(eff.min(self.info.height.saturating_sub(start)))
    }

    /// Decoded chunk bytes by chunk index (encoded or RGBA-sample mode).
    pub(crate) fn decode_encoded_chunk(
        &mut self,
        chunk_index: u32,
        is_tile: bool,
        mode: ChunkMode,
    ) -> CoreResult<Vec<u8>> {
        let width = self.info.width;
        let bps = self.info.bits_per_sample_scalar();
        let spp = self.info.samples_per_pixel;
        let planar = self.info.planar_config;
        let compression = self.info.compression;
        let photometric = self.info.photometric.unwrap_or(0);
        let fill_order = self.info.fill_order;
        let hs_vs = self.info.ycbcr_subsampling;
        let spp_chunk: u16 = if planar == 2 { 1 } else { spp };
        let packed_ycbcr = photometric == 6
            && planar == 1
            && spp == 3
            && hs_vs != [1, 1]
            && hs_vs[0] != 0
            && hs_vs[1] != 0
            && !self.geometry.upsampled;
        let geo = self.geometry;
        let (chunk_w, chunk_h, expected): (u32, u32, u64) = if is_tile {
            let expected = if packed_ycbcr {
                geo.tile_size_64()
            } else {
                full_chunk_size(self.info.tile_width, self.info.tile_length, spp_chunk, bps)
            };
            (self.info.tile_width, self.info.tile_length, expected)
        } else {
            let rows = self.strip_rows_actual(chunk_index)?;
            let expected = if packed_ycbcr {
                geo.vstrip_size_64(rows)
            } else {
                full_chunk_size(width, rows, spp_chunk, bps)
            };
            (width, rows, expected)
        };
        self.check_alloc(expected)?;
        let expected_usize = usize::try_from(expected)
            .map_err(|_| TiffCoreError::LimitsExceeded("chunk too large".to_string()))?;

        match compression {
            1 | 32773 | 2 | 3 => {
                let mut raw = self.read_raw_chunk_vec(chunk_index, is_tile)?;
                if fill_order == 2 {
                    reverse_bits_bytes(&mut raw);
                }
                let mut decoded = vec![0u8; expected_usize];
                match compression {
                    1 => {
                        let n = raw.len().min(decoded.len());
                        decoded[..n].copy_from_slice(&raw[..n]);
                        if !packed_ycbcr {
                            swap_to_host(&mut decoded, bps, self.big_endian_file);
                        }
                    }
                    32773 => {
                        unpack_packbits(&raw, &mut decoded);
                        if !packed_ycbcr {
                            swap_to_host(&mut decoded, bps, self.big_endian_file);
                        }
                    }
                    2 | 3 => {
                        let options_bits = self
                            .values
                            .get(&T_GROUP3OPTIONS)
                            .map(|v| tag_value_from_ifd(v).as_u32().unwrap_or(0))
                            .unwrap_or(0);
                        if compression == 3 && options_bits & 0x1 != 0 {
                            // GROUP3OPT_2DENCODING: 2-D fax is not decoded
                            // by the 1-D Modified Huffman routine here.
                            return Err(TiffCoreError::UnsupportedCompression(compression));
                        }
                        if chunk_w == 0 || chunk_h == 0 {
                            return Err(TiffCoreError::InvalidArgument(
                                "fax chunk dimensions are zero".to_string(),
                            ));
                        }
                        let expect_eol = compression == 3;
                        let byte_align = options_bits & 0x4 != 0;
                        decode_modified_huffman(
                            &raw,
                            chunk_w * u32::from(spp_chunk),
                            chunk_h,
                            expect_eol,
                            byte_align,
                            &mut decoded,
                        )?;
                        return Ok(decoded);
                    }
                    _ => unreachable!(),
                }
                Ok(decoded)
            }
            4 | 5 | 7 | 8 | 32946 | 50000 | 50001 => self.decode_via_image_tiff(
                chunk_index,
                is_tile,
                chunk_w,
                chunk_h,
                spp_chunk,
                expected_usize,
                packed_ycbcr,
                mode,
                compression,
            ),
            other => Err(TiffCoreError::UnsupportedCompression(other)),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn decode_via_image_tiff(
        &mut self,
        chunk_index: u32,
        is_tile: bool,
        chunk_w: u32,
        chunk_h: u32,
        spp_chunk: u16,
        expected: usize,
        packed_ycbcr: bool,
        mode: ChunkMode,
        compression: u16,
    ) -> CoreResult<Vec<u8>> {
        let fill_order = self.info.fill_order;
        let bps = self.info.bits_per_sample_scalar();
        let hs = self.info.ycbcr_subsampling[0];
        let vs = self.info.ycbcr_subsampling[1];
        let predictor = effective_predictor(self.info.compression, self.info.predictor);

        let upsampled_jpeg_ycbcr = compression == 7
            && self.info.photometric == Some(6)
            && self.info.planar_config == 1
            && spp_chunk == 3
            && self.geometry.upsampled;
        if (packed_ycbcr && compression == 7) || upsampled_jpeg_ycbcr {
            // JPEG YCbCr: decode the full up-sampled triples, then either
            // convert in-place to RGB (JPEGCOLORMODE_RGB) or repack into
            // C's packed block format (Encoded without upsampling).
            let raw = self.read_raw_chunk_vec(chunk_index, is_tile)?;
            let full_expected = full_chunk_size(chunk_w, chunk_h, spp_chunk, bps);
            let mut full = self.synthetic_decode(
                raw,
                chunk_w,
                chunk_h,
                spp_chunk,
                bps,
                compression,
                1,
                full_expected as usize,
                self.info.sample_format_scalar(),
            )?;
            if mode == ChunkMode::RgbaSamples {
                return Ok(full);
            }
            if upsampled_jpeg_ycbcr && bps == 8 {
                let rbw = self
                    .info
                    .reference_black_white
                    .unwrap_or([0.0, 255.0, 128.0, 255.0, 128.0, 255.0]);
                let luma = match self.get_field(529) {
                    Some(TagValue::F32Slice(v)) if v.len() >= 3 => [v[0], v[1], v[2]],
                    Some(TagValue::F64Slice(v)) if v.len() >= 3 => {
                        [v[0] as f32, v[1] as f32, v[2] as f32]
                    }
                    _ => [0.299, 0.587, 0.114],
                };
                crate::rgba::ycbcr_to_rgb_in_place(&mut full, rbw, luma);
                return Ok(full);
            }
            return Ok(repack_ycbcr(&full, chunk_w, chunk_h, hs, vs));
        }
        if packed_ycbcr {
            // Non-JPEG packed YCbCr: read the packed bytes through a
            // synthetic image whose rows are the packed block-rows.
            let mut raw = self.read_raw_chunk_vec(chunk_index, is_tile)?;
            if fill_order == 2 {
                reverse_bits_bytes(&mut raw);
            }
            let blocks_hor = chunk_w.div_ceil(u32::from(hs.max(1)));
            let blocks_ver = chunk_h.div_ceil(u32::from(vs.max(1)));
            let synth_w = blocks_hor * (u32::from(hs.max(1)) * u32::from(vs.max(1)) + 2);
            if predictor != 1 {
                return Err(TiffCoreError::UnsupportedPredictor(
                    "predictor with packed YCbCr subsampling".to_string(),
                ));
            }
            if compression == 5 {
                let lsb = raw.len() >= 2 && raw[0] == 0 && raw[1] & 0x1 != 0;
                return decode_lzw(&raw, expected, lsb);
            }
            return self.synthetic_decode(
                raw,
                synth_w,
                blocks_ver,
                1,
                bps,
                compression,
                1,
                expected,
                self.info.sample_format_scalar(),
            );
        }

        let mut raw = self.read_raw_chunk_vec(chunk_index, is_tile)?;
        // libtiff bit-reverses the stored (compressed) bytes when
        // FillOrder=2, for every codec except JPEG (TIFF_NOBITREV).
        if fill_order == 2 && compression != 7 {
            reverse_bits_bytes(&mut raw);
        }
        // Standard TIFF LZW is MSB-first with TIFF size-switch; old-style LZW
        // ("compat") streams start with 0x00 and an odd second byte (LSB).
        if compression == 5 {
            let lsb = raw.len() >= 2 && raw[0] == 0 && raw[1] & 0x1 != 0;
            let mut buf = decode_lzw(&raw, expected, lsb)?;
            let sample_format = if self.info.planar_config == 2 {
                let spp_plane = self.strips_per_plane();
                let plane = if spp_plane == 0 {
                    0
                } else {
                    chunk_index / spp_plane
                };
                self.info.sample_format_at(plane as usize)
            } else {
                self.info.sample_format_scalar()
            };
            postprocess_encoded(
                &mut buf,
                chunk_w,
                spp_chunk,
                chunk_h,
                bps,
                predictor,
                sample_format,
                self.big_endian_file,
            )?;
            return Ok(buf);
        }
        if compression == 50001 {
            return self.decode_webp(raw, chunk_w, chunk_h, spp_chunk, bps, expected);
        }
        // Sample format of the (single) sample in a planar chunk.
        let sample_format = if self.info.planar_config == 2 {
            let spp_plane = self.strips_per_plane();
            let plane = if spp_plane == 0 {
                0
            } else {
                chunk_index / spp_plane
            };
            self.info.sample_format_at(plane as usize)
        } else {
            self.info.sample_format_scalar()
        };
        // Decode without predictor inside the synthetic image (its file
        // is little-endian, so it cannot represent big-endian predictor
        // streams), then apply endian swap + predictor here, where the
        // original file byte order is known.
        let mut buf = self.synthetic_decode(
            raw,
            chunk_w,
            chunk_h,
            spp_chunk,
            bps,
            compression,
            1,
            expected,
            sample_format,
        )?;
        postprocess_encoded(
            &mut buf,
            chunk_w,
            spp_chunk,
            chunk_h,
            bps,
            predictor,
            sample_format,
            self.big_endian_file,
        )?;
        Ok(buf)
    }

    /// Decode a WebP chunk.  image-tiff's WebP reader rejects a
    /// 4-sample chunk whose stream carries no alpha plane (it sizes the
    /// output buffer for RGBA but the WebP decoder wants RGB), so on
    /// that specific failure retry as 3-sample and insert opaque alpha.
    fn decode_webp(
        &mut self,
        raw: Vec<u8>,
        chunk_w: u32,
        chunk_h: u32,
        spp_chunk: u16,
        bps: u16,
        expected: usize,
    ) -> CoreResult<Vec<u8>> {
        match self.synthetic_decode(
            raw.clone(),
            chunk_w,
            chunk_h,
            spp_chunk,
            bps,
            50001,
            1,
            expected,
            self.info.sample_format_scalar(),
        ) {
            Ok(buf) => Ok(buf),
            Err(e) => {
                if spp_chunk != 4 {
                    return Err(e);
                }
                let expected3 = full_chunk_size(chunk_w, chunk_h, 3, bps) as usize;
                let rgb = self.synthetic_decode(
                    raw,
                    chunk_w,
                    chunk_h,
                    3,
                    bps,
                    50001,
                    1,
                    expected3,
                    self.info.sample_format_scalar(),
                )?;
                if bps != 8 {
                    return Err(e);
                }
                let npix = (chunk_w * chunk_h) as usize;
                let mut out = vec![255u8; expected];
                for i in 0..npix {
                    out[i * 4] = rgb[i * 3];
                    out[i * 4 + 1] = rgb[i * 3 + 1];
                    out[i * 4 + 2] = rgb[i * 3 + 2];
                    out[i * 4 + 3] = 255;
                }
                Ok(out)
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn synthetic_decode(
        &mut self,
        raw: Vec<u8>,
        width: u32,
        height: u32,
        spp: u16,
        bps: u16,
        compression: u16,
        predictor: u16,
        expected: usize,
        sample_format: u16,
    ) -> CoreResult<Vec<u8>> {
        let jpeg_tables = self.jpeg_tables_bytes();
        let is_tile = self.info.is_tiled;
        let file = build_synthetic_tiff(SyntheticParams {
            width,
            height,
            spp,
            bps,
            compression,
            predictor,
            sample_format,
            is_tile,
            jpeg_tables: jpeg_tables.as_deref(),
            raw: &raw,
        });
        let mut synth = Decoder::new(Cursor::new(file))?;
        let row = row_bytes(width, spp, bps);
        let mut buf = vec![0u8; row * height as usize];
        synth.read_chunk_bytes(0, &mut buf)?;
        buf.resize(expected, 0);
        buf.truncate(expected);
        Ok(buf)
    }

    fn jpeg_tables_bytes(&self) -> Option<Vec<u8>> {
        let value = self.values.get(&T_JPEGTABLES)?;
        value.clone().into_u8_vec().ok().filter(|v| v.len() >= 2)
    }
}

/// How a decoded chunk will be consumed by the RGBA layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ChunkMode {
    /// Exact `TIFFReadEncodedStrip/Tile` bytes.
    Encoded,
    /// Samples for RGBA conversion (JPEG YCbCr stays up-sampled).
    RgbaSamples,
}

pub(crate) fn copy_to_out(data: &[u8], out: &mut [u8]) -> CoreResult<usize> {
    if out.len() < data.len() {
        return Err(TiffCoreError::InsufficientBuffer {
            needed: data.len(),
            provided: out.len(),
        });
    }
    out[..data.len()].copy_from_slice(data);
    Ok(data.len())
}

pub(crate) fn row_bytes(width: u32, spp: u16, bps: u16) -> usize {
    let bits = width as u64 * spp as u64 * bps as u64;
    bits.div_ceil(8) as usize
}

pub(crate) fn full_chunk_size(width: u32, height: u32, spp: u16, bps: u16) -> u64 {
    row_bytes(width, spp, bps) as u64 * height as u64
}

/// Predictor actually applied by libtiff for a codec: only predictor-capable
/// codecs honour the tag (defaulting to 1); all others behave as 1.
fn effective_predictor(compression: u16, predictor: Option<u16>) -> u16 {
    if is_predictor_capable(compression) {
        predictor.unwrap_or(1)
    } else {
        1
    }
}

fn peek_bigtiff<R: Read + Seek>(reader: &mut R) -> bool {
    let Ok(pos) = reader.stream_position() else {
        return false;
    };
    let mut hdr = [0u8; 4];
    let ok = reader.read_exact(&mut hdr).is_ok();
    let _ = reader.seek(SeekFrom::Start(pos));
    ok && (hdr == [0x49, 0x49, 0x2B, 0x00] || hdr == [0x4D, 0x4D, 0x00, 0x2B])
}

fn reverse_bits_bytes(data: &mut [u8]) {
    for b in data.iter_mut() {
        *b = b.reverse_bits();
    }
}

/// Swap multi-byte samples from file order to host order in place.
fn swap_to_host(data: &mut [u8], bps: u16, big_endian_file: bool) {
    let native_be = cfg!(target_endian = "big");
    if big_endian_file == native_be {
        return;
    }
    let size = (bps / 8) as usize;
    if size < 2 {
        return;
    }
    for chunk in data.chunks_exact_mut(size) {
        chunk.reverse();
    }
}

fn repack_ycbcr(full: &[u8], width: u32, height: u32, hs: u16, vs: u16) -> Vec<u8> {
    let hs = hs.max(1) as u32;
    let vs = vs.max(1) as u32;
    let blocks_hor = width.div_ceil(hs);
    let blocks_ver = height.div_ceil(vs);
    let mut out = Vec::with_capacity((blocks_hor * blocks_ver * (hs * vs + 2)) as usize);
    let px = |x: u32, y: u32, s: usize| -> u8 {
        if x < width && y < height {
            full.get(((y * width + x) * 3) as usize + s)
                .copied()
                .unwrap_or(0)
        } else {
            0
        }
    };
    for by in 0..blocks_ver {
        for bx in 0..blocks_hor {
            for dy in 0..vs {
                for dx in 0..hs {
                    out.push(px(bx * hs + dx, by * vs + dy, 0));
                }
            }
            out.push(px(bx * hs, by * vs, 1));
            out.push(px(bx * hs, by * vs, 2));
        }
    }
    out
}

/// Expand packed subsampled YCbCr chunk bytes to per-pixel triples.
/// Used by the RGBA layer for non-JPEG packed YCbCr.
pub(crate) fn unpack_packed_ycbcr(
    packed: &[u8],
    width: u32,
    height: u32,
    hs: u16,
    vs: u16,
) -> Vec<u8> {
    let hs = hs.max(1) as u32;
    let vs = vs.max(1) as u32;
    let blocks_hor = width.div_ceil(hs);
    let block_size = (hs * vs + 2) as usize;
    let mut out = vec![0u8; (width * height * 3) as usize];
    for y in 0..height {
        for x in 0..width {
            let bx = x / hs;
            let by = y / vs;
            let block = (by * blocks_hor + bx) as usize * block_size;
            let yidx = block + ((y % vs) * hs + (x % hs)) as usize;
            let dst = ((y * width + x) * 3) as usize;
            out[dst] = packed.get(yidx).copied().unwrap_or(0);
            out[dst + 1] = packed.get(block + (hs * vs) as usize).copied().unwrap_or(0);
            out[dst + 2] = packed
                .get(block + (hs * vs) as usize + 1)
                .copied()
                .unwrap_or(0);
        }
    }
    out
}

/// Apply host-endian swap and predictor undo to a decoded chunk whose
/// bytes are still in file byte order.
#[allow(clippy::too_many_arguments)]
fn postprocess_encoded(
    data: &mut [u8],
    chunk_w: u32,
    spp_chunk: u16,
    chunk_h: u32,
    bps: u16,
    predictor: u16,
    sample_format: u16,
    big_endian_file: bool,
) -> CoreResult<()> {
    let row_len = row_bytes(chunk_w, spp_chunk, bps);
    match predictor {
        1 => {
            swap_to_host(data, bps, big_endian_file);
            Ok(())
        }
        2 => {
            if bps == 0 || bps % 8 != 0 {
                return Err(TiffCoreError::UnsupportedPredictor(format!(
                    "Horizontal differencing \"Predictor\" not supported with {bps}-bit samples"
                )));
            }
            swap_to_host(data, bps, big_endian_file);
            let bytes_per = (bps / 8) as usize;
            let spp = spp_chunk as usize;
            let samples_per_row = chunk_w as usize * spp;
            let mask: u64 = if bps >= 64 { u64::MAX } else { (1u64 << bps) - 1 };
            for row in data.chunks_mut(row_len.max(1)).take(chunk_h as usize) {
                if row.len() < samples_per_row * bytes_per {
                    continue;
                }
                for i in spp..samples_per_row {
                    let cur_off = i * bytes_per;
                    let prev_off = (i - spp) * bytes_per;
                    let mut cur: u64 = 0;
                    let mut prev: u64 = 0;
                    for (j, &byte) in row[cur_off..cur_off + bytes_per].iter().enumerate() {
                        cur |= u64::from(byte) << (8 * j);
                    }
                    for (j, &byte) in row[prev_off..prev_off + bytes_per].iter().enumerate() {
                        prev |= u64::from(byte) << (8 * j);
                    }
                    let v = cur.wrapping_add(prev) & mask;
                    for (j, byte) in row[cur_off..cur_off + bytes_per].iter_mut().enumerate() {
                        *byte = (v >> (8 * j)) as u8;
                    }
                }
            }
            Ok(())
        }
        3 => {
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
            for row in data.chunks_mut(row_len.max(1)).take(chunk_h as usize) {
                if row.len() < samples_per_row * bytes_per {
                    continue;
                }
                // Cumulative undo in the plane-major encoded stream.
                for i in spp..row.len() {
                    row[i] = row[i].wrapping_add(row[i - spp]);
                }
                let tmp = row.to_vec();
                // Predictor-3 planes are ordered most-significant byte
                // first, independent of file byte order.  Place each
                // plane byte at its host-order byte position directly.
                let native_be = cfg!(target_endian = "big");
                for s in 0..samples_per_row {
                    for plane in 0..bytes_per {
                        let host_byte = if native_be {
                            plane
                        } else {
                            bytes_per - 1 - plane
                        };
                        row[s * bytes_per + host_byte] = tmp[plane * samples_per_row + s];
                    }
                }
            }
            let _ = big_endian_file;
            Ok(())
        }
        other => Err(TiffCoreError::UnsupportedPredictor(format!(
            "\"Predictor\" value {other} not supported"
        ))),
    }
}

fn max1(v: u16) -> u16 {
    v.max(1)
}

/// Decode a TIFF LZW stream (standard MSB with TIFF size switch, or old-style LSB).
fn decode_lzw(raw: &[u8], expected: usize, lsb_compat: bool) -> CoreResult<Vec<u8>> {
    let mut dec = if lsb_compat {
        weezl::decode::Configuration::new(weezl::BitOrder::Lsb, 8)
            .with_yield_on_full_buffer(true)
            .build()
    } else {
        weezl::decode::Configuration::with_tiff_size_switch(weezl::BitOrder::Msb, 8)
            .with_yield_on_full_buffer(true)
            .build()
    };
    let mut out = vec![0u8; expected];
    let mut inpos = 0usize;
    let mut outpos = 0usize;
    loop {
        if inpos >= raw.len() && outpos < expected {
            return Err(TiffCoreError::Decode(
                "LZW stream ended early".to_string(),
            ));
        }
        let res = dec.decode_bytes(&raw[inpos..], &mut out[outpos..]);
        inpos += res.consumed_in;
        outpos += res.consumed_out;
        match res.status {
            Ok(weezl::LzwStatus::Done) => break,
            Ok(weezl::LzwStatus::NoProgress) => {
                if outpos >= expected {
                    break;
                }
                return Err(TiffCoreError::Decode(
                    "LZW stream made no progress".to_string(),
                ));
            }
            Ok(weezl::LzwStatus::Ok) => {
                if outpos >= expected {
                    break;
                }
                if res.consumed_in == 0 && res.consumed_out == 0 {
                    return Err(TiffCoreError::Decode(
                        "LZW stream made no progress".to_string(),
                    ));
                }
            }
            Err(e) => {
                return Err(TiffCoreError::Decode(format!(
                    "LZW decode failed: {e:?}"
                )))
            }
        }
    }
    Ok(out)
}

fn unpack_packbits(src: &[u8], out: &mut [u8]) {
    let mut si = 0usize;
    let mut di = 0usize;
    while si < src.len() && di < out.len() {
        let header = src[si] as i8;
        si += 1;
        if (-127..=-1).contains(&header) {
            if si >= src.len() {
                break;
            }
            let value = src[si];
            si += 1;
            let count = (1 - header as isize) as usize;
            let n = count.min(out.len() - di);
            out[di..di + n].fill(value);
            di += n;
        } else if header >= 0 {
            let count = header as usize + 1;
            let n = count.min(out.len() - di).min(src.len() - si);
            out[di..di + n].copy_from_slice(&src[si..si + n]);
            di += n;
            si += n;
        }
        // -128: no-op
    }
}

/// Modified-Huffman (CCITT RLE / Group 3 1D) decoding via the `fax` crate's
/// run-length code tables. Output bits are packed MSB-first (white=0,
/// black=1), matching libtiff's fax fill routines.
fn decode_modified_huffman(
    data: &[u8],
    width: u32,
    height: u32,
    expect_eol: bool,
    byte_align: bool,
    out: &mut [u8],
) -> CoreResult<()> {
    use fax34::BitReader;
    let row_bytes = width.div_ceil(8) as usize;
    // Pad with zero bits past the end of the stream, as libtiff's fax
    // bit reader does: the final run of a truncated stream can be
    // completed from the padding zeros.
    let mut padded: Vec<u8> = Vec::with_capacity(data.len() + 8);
    padded.extend_from_slice(data);
    padded.extend_from_slice(&[0u8; 8]);
    let iter = padded.iter().copied().map(Ok::<u8, std::convert::Infallible>);
    let mut reader = fax34::ByteReader::new(iter)
        .map_err(|_| TiffCoreError::Decode("fax reader init".to_string()))?;

    let eol_ahead = |reader: &fax34::ByteReader<_>| reader.peek(9) == Some(0);
    let skip_eol = |reader: &mut fax34::ByteReader<_>| {
        while reader.peek(1) == Some(0) {
            if reader.consume(1).is_err() {
                return false;
            }
        }
        if reader.peek(1) == Some(1) {
            let _ = reader.consume(1);
            true
        } else {
            false
        }
    };

    if expect_eol && eol_ahead(&reader) {
        skip_eol(&mut reader);
    }

    for y in 0..height {
        let row_start = y as usize * row_bytes;
        if row_start >= out.len() {
            break;
        }
        let mut x: u32 = 0;
        let mut black = false;
        let mut ended_by_eol = false;
        let mut eof = false;
        while x < width {
            if expect_eol && eol_ahead(&reader) {
                skip_eol(&mut reader);
                ended_by_eol = true;
                break;
            }
            if reader.peek(1).is_none() {
                eof = true;
                break;
            }
            let mut run: u32 = 0;
            loop {
                let code = if black {
                    fax34::maps::black::decode(&mut reader)
                } else {
                    fax34::maps::white::decode(&mut reader)
                };
                match code {
                    Some(n) => {
                        run += n as u32;
                        if n < 64 {
                            break;
                        }
                    }
                    None => {
                        eof = true;
                        break;
                    }
                }
            }
            if eof {
                break;
            }
            if black {
                let end = (x + run).min(width);
                for px in x..end {
                    let byte = row_start + (px / 8) as usize;
                    if byte < out.len() {
                        out[byte] |= 1u8 << (7 - (px % 8));
                    }
                }
            }
            x += run;
            black = !black;
        }
        if expect_eol && !ended_by_eol && eol_ahead(&reader) {
            skip_eol(&mut reader);
        }
        if byte_align {
            let n = reader.bits_to_byte_boundary();
            if n > 0 {
                let _ = reader.consume(n);
            }
        }
        if eof {
            break;
        }
    }
    Ok(())
}

// ---- synthetic one-chunk TIFF construction ----

struct SyntheticParams<'a> {
    width: u32,
    height: u32,
    spp: u16,
    bps: u16,
    compression: u16,
    predictor: u16,
    sample_format: u16,
    is_tile: bool,
    jpeg_tables: Option<&'a [u8]>,
    raw: &'a [u8],
}

fn build_synthetic_tiff(p: SyntheticParams) -> Vec<u8> {
    let mut entries: Vec<(u16, u16, u32, Vec<u8>)> = Vec::new();
    let push_long = |entries: &mut Vec<(u16, u16, u32, Vec<u8>)>, tag: u16, v: u32| {
        entries.push((tag, 4, 1, v.to_le_bytes().to_vec()));
    };
    let push_short1 = |entries: &mut Vec<(u16, u16, u32, Vec<u8>)>, tag: u16, v: u16| {
        entries.push((tag, 3, 1, v.to_le_bytes().to_vec()));
    };
    let short_vec = |values: &[u16]| -> Vec<u8> {
        let mut b = Vec::new();
        for v in values {
            b.extend_from_slice(&v.to_le_bytes());
        }
        b
    };
    push_long(&mut entries, 256, p.width);
    push_long(&mut entries, 257, p.height);
    entries.push((
        258,
        3,
        u32::from(p.spp),
        short_vec(&vec![p.bps; p.spp as usize]),
    ));
    push_short1(&mut entries, 259, p.compression);
    push_short1(&mut entries, 262, 1); // BlackIsZero: preserves all samples, no inversion
    push_short1(&mut entries, 277, p.spp);
    push_short1(&mut entries, 284, 1);
    entries.push((
        339,
        3,
        u32::from(p.spp),
        short_vec(&vec![p.sample_format; p.spp as usize]),
    ));
    if p.predictor != 1 {
        push_short1(&mut entries, 317, p.predictor);
    }
    if p.is_tile {
        push_long(&mut entries, 322, p.width);
        push_long(&mut entries, 323, p.height);
        push_long(&mut entries, 324, 0); // patched below
        push_long(&mut entries, 325, p.raw.len() as u32);
    } else {
        push_long(&mut entries, 273, 0); // patched below
        push_long(&mut entries, 278, p.height);
        push_long(&mut entries, 279, p.raw.len() as u32);
    }
    if p.compression == 7 {
        if let Some(tables) = p.jpeg_tables {
            entries.push((347, 7, tables.len() as u32, tables.to_vec()));
        }
    }
    entries.sort_by_key(|e| e.0);

    let n = entries.len();
    let ifd_end = 8 + 2 + 12 * n + 4;
    let mut externals: Vec<Vec<u8>> = Vec::new();
    let mut external_offsets: Vec<u32> = Vec::new();
    let mut cursor = ifd_end as u32;
    for (_, _, _, value) in &entries {
        if value.len() > 4 {
            if cursor % 2 == 1 {
                externals.push(vec![0]);
                cursor += 1;
            }
            external_offsets.push(cursor);
            cursor += value.len() as u32;
        } else {
            external_offsets.push(0);
        }
    }
    if cursor % 2 == 1 {
        cursor += 1;
    }
    let data_offset = cursor;
    for e in entries.iter_mut() {
        let tag = e.0;
        if tag == 273 || tag == 324 {
            e.3 = data_offset.to_le_bytes().to_vec();
        }
    }

    let mut out: Vec<u8> = Vec::with_capacity(data_offset as usize + p.raw.len());
    out.extend_from_slice(b"II");
    out.extend_from_slice(&42u16.to_le_bytes());
    out.extend_from_slice(&8u32.to_le_bytes());
    out.extend_from_slice(&(n as u16).to_le_bytes());
    for (i, (tag, ty, count, value)) in entries.iter().enumerate() {
        out.extend_from_slice(&tag.to_le_bytes());
        out.extend_from_slice(&ty.to_le_bytes());
        out.extend_from_slice(&count.to_le_bytes());
        if value.len() <= 4 {
            let mut inline = [0u8; 4];
            inline[..value.len()].copy_from_slice(value);
            out.extend_from_slice(&inline);
        } else {
            out.extend_from_slice(&external_offsets[i].to_le_bytes());
        }
    }
    out.extend_from_slice(&0u32.to_le_bytes());
    let mut ext_data: Vec<u8> = Vec::new();
    let mut ext_list: Vec<(u32, Vec<u8>)> = Vec::new();
    for (i, (_, _, _, value)) in entries.iter().enumerate() {
        if value.len() > 4 {
            ext_list.push((external_offsets[i], value.clone()));
        }
    }
    ext_list.sort_by_key(|x| x.0);
    {
        let mut pos = ifd_end as u32;
        for (off, bytes) in &ext_list {
            while pos < *off {
                ext_data.push(0);
                pos += 1;
            }
            ext_data.extend_from_slice(bytes);
            pos += bytes.len() as u32;
        }
        while (ifd_end as u32 + ext_data.len() as u32) < data_offset {
            ext_data.push(0);
        }
    }
    out.extend_from_slice(&ext_data);
    debug_assert_eq!(out.len(), data_offset as usize);
    out.extend_from_slice(p.raw);
    out
}

fn empty_info(offset: u64) -> DirectoryInfo {
    DirectoryInfo {
        offset,
        next_offset: None,
        width: 0,
        height: 0,
        subfile_type: 0,
        threshholding: 1,
        bits_per_sample: vec![1],
        samples_per_pixel: 1,
        extra_samples: Vec::new(),
        photometric: None,
        planar_config: 1,
        compression: 1,
        rows_per_strip: u32::MAX,
        tile_width: 0,
        tile_length: 0,
        tile_depth: 1,
        image_depth: 1,
        predictor: None,
        fill_order: 1,
        orientation: 1,
        sample_format: vec![1],
        min_sample_value: 0,
        resolution_unit: 2,
        ycbcr_subsampling: [2, 2],
        ycbcr_positioning: 1,
        colormap: Vec::new(),
        white_point: None,
        reference_black_white: None,
        strip_offsets: Vec::new(),
        strip_byte_counts: Vec::new(),
        tile_offsets: Vec::new(),
        tile_byte_counts: Vec::new(),
        is_tiled: false,
        present_tags: Vec::new(),
    }
}

fn build_info(
    values: &BTreeMap<u32, IfdValue>,
    offset: u64,
    next_offset: Option<u64>,
) -> DirectoryInfo {
    let u16_one = |tag: u32| -> Option<u16> {
        values.get(&tag).and_then(|v| tag_value_from_ifd(v).as_u16())
    };
    let u32_one = |tag: u32| -> Option<u32> {
        values.get(&tag).and_then(|v| tag_value_from_ifd(v).as_u32())
    };
    let u16_vec = |tag: u32| -> Option<Vec<u16>> {
        values.get(&tag).and_then(|v| v.clone().into_u16_vec().ok())
    };
    let u64_vec = |tag: u32| -> Option<Vec<u64>> {
        values.get(&tag).and_then(|v| v.clone().into_u64_vec().ok())
    };
    let f32_vec = |tag: u32| -> Option<Vec<f32>> {
        match values.get(&tag).map(tag_value_from_ifd) {
            Some(TagValue::F32Slice(xs)) => Some(xs),
            Some(TagValue::F32(x)) => Some(vec![x]),
            _ => None,
        }
    };
    let mut info = empty_info(offset);
    info.next_offset = next_offset;
    info.present_tags = values.keys().copied().collect();
    info.width = u32_one(T_IMAGEWIDTH).unwrap_or(0);
    info.height = u32_one(T_IMAGELENGTH).unwrap_or(0);
    info.subfile_type = u32_one(T_SUBFILETYPE).unwrap_or(0);
    info.threshholding = u16_one(T_THRESHHOLDING).unwrap_or(1);
    if let Some(v) = u16_vec(T_BITSPERSAMPLE) {
        if !v.is_empty() {
            info.bits_per_sample = v;
        }
    }
    info.samples_per_pixel = u16_one(T_SAMPLESPERPIXEL).unwrap_or(1);
    info.extra_samples = u16_vec(T_EXTRASAMPLES).unwrap_or_default();
    info.photometric = u16_one(T_PHOTOMETRIC);
    info.planar_config = u16_one(T_PLANARCONFIG).unwrap_or(1);
    info.compression = u16_one(T_COMPRESSION).unwrap_or(1);
    info.rows_per_strip = u32_one(T_ROWSPERSTRIP).unwrap_or(u32::MAX);
    info.tile_width = u32_one(T_TILEWIDTH).unwrap_or(0);
    info.tile_length = u32_one(T_TILELENGTH).unwrap_or(0);
    info.tile_depth = values
        .get(&32998)
        .and_then(|v| tag_value_from_ifd(v).as_u32())
        .unwrap_or(1);
    info.image_depth = values
        .get(&32997)
        .and_then(|v| tag_value_from_ifd(v).as_u32())
        .unwrap_or(1);
    info.predictor = u16_one(T_PREDICTOR);
    info.fill_order = u16_one(T_FILLORDER).unwrap_or(1);
    info.orientation = u16_one(T_ORIENTATION).unwrap_or(1);
    if let Some(v) = u16_vec(T_SAMPLEFORMAT) {
        if !v.is_empty() {
            info.sample_format = v;
        }
    }
    info.min_sample_value = u16_one(T_MINIMUMVALUE).unwrap_or(0);
    info.resolution_unit = values
        .get(&296)
        .and_then(|v| tag_value_from_ifd(v).as_u16())
        .unwrap_or(2);
    if let Some(v) = u16_vec(T_YCBCRSUBSAMPLING) {
        if v.len() >= 2 {
            info.ycbcr_subsampling = [v[0], v[1]];
        }
    }
    info.ycbcr_positioning = u16_one(T_YCBCRPOSITIONING).unwrap_or(1);
    info.colormap = u16_vec(T_COLORMAP).unwrap_or_default();
    if let Some(xs) = f32_vec(T_WHITEPOINT) {
        if xs.len() >= 2 {
            info.white_point = Some([xs[0], xs[1]]);
        }
    }
    if let Some(xs) = f32_vec(T_REFERENCEBLACKWHITE) {
        if xs.len() >= 6 {
            info.reference_black_white = Some([xs[0], xs[1], xs[2], xs[3], xs[4], xs[5]]);
        }
    }
    info.strip_offsets = u64_vec(T_STRIPOFFSETS).unwrap_or_default();
    info.strip_byte_counts = u64_vec(T_STRIPBYTECOUNTS).unwrap_or_default();
    info.tile_offsets = u64_vec(T_TILEOFFSETS).unwrap_or_default();
    info.tile_byte_counts = u64_vec(T_TILEBYTECOUNTS).unwrap_or_default();
    info.is_tiled = !info.tile_offsets.is_empty() || !info.tile_byte_counts.is_empty();
    estimate_strile_byte_counts(&mut info);
    chop_single_uncompressed_strip(&mut info);
    estimate_rows_per_strip(&mut info, values.contains_key(&T_ROWSPERSTRIP));
    info
}

/// Mirror libtiff's `EstimateStripByteCounts`/`EstimateTileByteCounts`
/// for files whose byte-count tag holds a single total while the offset
/// tag lists every strile: per-strile counts come from offset deltas and
/// the last strile takes the remainder.
fn estimate_strile_byte_counts(info: &mut DirectoryInfo) {
    fn estimate(offsets: &[u64], counts: &mut Vec<u64>) {
        if offsets.len() > 1 && counts.len() == 1 {
            let total = counts[0];
            let mut est: Vec<u64> = Vec::with_capacity(offsets.len());
            let mut sum = 0u64;
            for i in 0..offsets.len() - 1 {
                let d = offsets[i + 1].saturating_sub(offsets[i]);
                est.push(d);
                sum += d;
            }
            est.push(total.saturating_sub(sum));
            if est.iter().all(|&x| x > 0) {
                *counts = est;
            }
        }
    }
    estimate(&info.strip_offsets.clone(), &mut info.strip_byte_counts);
    estimate(&info.tile_offsets.clone(), &mut info.tile_byte_counts);
}

/// Mirror libtiff's `ChopUpSingleUncompressedStrip`: a single
/// uncompressed contiguous strip is exposed as multiple ~8 KiB strips
/// (RowsPerStrip is lowered accordingly, never raised).
fn chop_single_uncompressed_strip(info: &mut DirectoryInfo) {
    if info.is_tiled
        || info.planar_config != 1
        || info.compression != 1
        || info.strip_offsets.len() != 1
        || info.strip_byte_counts.is_empty()
    {
        return;
    }
    let packed_ycbcr = info.photometric == Some(6)
        && info.samples_per_pixel == 3
        && info.ycbcr_subsampling != [1, 1]
        && info.ycbcr_subsampling[0] != 0
        && info.ycbcr_subsampling[1] != 0;
    let rowblock: u32 = if packed_ycbcr {
        u32::from(info.ycbcr_subsampling[1].max(1))
    } else {
        1
    };
    let geo = info.geometry();
    let rowblockbytes = geo.vstrip_size_64(rowblock);
    if rowblockbytes == 0 {
        return;
    }
    const STRIP_SIZE_DEFAULT: u64 = 8192;
    let (rowsperstrip_new, stripbytes) = if rowblockbytes > STRIP_SIZE_DEFAULT {
        (rowblock, rowblockbytes)
    } else {
        let blocks = STRIP_SIZE_DEFAULT / rowblockbytes;
        ((blocks as u32).saturating_mul(rowblock), blocks * rowblockbytes)
    };
    if rowsperstrip_new == 0 || rowsperstrip_new >= info.rows_per_strip {
        return;
    }
    let nstrips = info.height.div_ceil(rowsperstrip_new);
    if nstrips == 0 {
        return;
    }
    if nstrips == 1 {
        info.rows_per_strip = rowsperstrip_new;
        return;
    }
    let offset0 = info.strip_offsets[0];
    let bytecount0 = info.strip_byte_counts[0];
    let mut offsets = Vec::with_capacity(nstrips as usize);
    let mut counts = Vec::with_capacity(nstrips as usize);
    for i in 0..nstrips {
        offsets.push(offset0 + stripbytes * u64::from(i));
        if i + 1 < nstrips {
            counts.push(stripbytes);
        } else {
            counts.push(bytecount0.saturating_sub(stripbytes * u64::from(nstrips - 1)));
        }
    }
    info.strip_offsets = offsets;
    info.strip_byte_counts = counts;
    info.rows_per_strip = rowsperstrip_new;
}

/// Mirror libtiff's RowsPerStrip estimation: when the tag is absent, or
/// when the strip count implied by RowsPerStrip disagrees with the
/// number of StripOffsets, re-estimate RowsPerStrip as
/// `ceil(ImageLength / strips_per_plane)`.
fn estimate_rows_per_strip(info: &mut DirectoryInfo, tag_present: bool) {
    if info.is_tiled || info.height == 0 || info.strip_offsets.is_empty() {
        return;
    }
    let planes = if info.planar_config == 2 {
        info.samples_per_pixel as usize
    } else {
        1
    };
    if planes == 0 {
        return;
    }
    let actual_per_plane = info.strip_offsets.len() / planes;
    if actual_per_plane <= 1 {
        return;
    }
    let tag_strips = if !tag_present || info.rows_per_strip == 0 {
        0
    } else {
        let eff = info.rows_per_strip.min(info.height);
        if eff == 0 {
            0
        } else {
            info.height.div_ceil(eff)
        }
    };
    if !tag_present || tag_strips != actual_per_plane as u32 {
        info.rows_per_strip = info.height.div_ceil(actual_per_plane as u32);
    }
}

fn build_tag_map(values: &BTreeMap<u32, IfdValue>, info: &DirectoryInfo) -> IfdTagMap {
    let mut map = IfdTagMap::new();
    for (&tag, value) in values {
        if let Ok(t16) = u16::try_from(tag) {
            map.insert(t16, shape_tag_value(tag, value, info));
        }
    }
    map
}

/// Shape a raw IFD value the way a `TIFFGetField` out-parameter would
/// present it (notably the three-plane `ColorMap`).
fn shape_tag_value(tag: u32, value: &IfdValue, info: &DirectoryInfo) -> TagValue {
    if tag == T_COLORMAP {
        if let Ok(plane) = value.clone().into_u16_vec() {
            let n = plane.len() / 3;
            if n > 0 && plane.len() == 3 * n {
                return TagValue::ThreeU16(
                    plane[..n].to_vec(),
                    plane[n..2 * n].to_vec(),
                    plane[2 * n..].to_vec(),
                );
            }
        }
    }
    if tag == 301 {
        // TransferFunction: three planes when the count is 3 * 2^bps.
        if let Ok(plane) = value.clone().into_u16_vec() {
            let bps = info.bits_per_sample_scalar();
            if bps < 16 && plane.len() == 3 * (1usize << bps) && !plane.is_empty() {
                let n = plane.len() / 3;
                return TagValue::ThreeU16(
                    plane[..n].to_vec(),
                    plane[n..2 * n].to_vec(),
                    plane[2 * n..].to_vec(),
                );
            }
        }
    }
    tag_value_from_ifd(value)
}

/// Convert an `image-tiff` raw tag value into the core [`TagValue`].
pub(crate) fn tag_value_from_ifd(value: &IfdValue) -> TagValue {
    match value {
        IfdValue::Byte(b) => TagValue::U8Slice(vec![*b]),
        IfdValue::SignedByte(b) => TagValue::U8Slice(vec![*b as u8]),
        IfdValue::Short(v) => TagValue::U16(*v),
        IfdValue::SignedShort(v) => TagValue::I16(*v),
        IfdValue::Signed(v) => TagValue::I32(*v),
        IfdValue::SignedBig(v) => TagValue::I64(*v),
        IfdValue::Unsigned(v) => TagValue::U32(*v),
        IfdValue::UnsignedBig(v) => TagValue::U64(*v),
        IfdValue::Float(v) => TagValue::F32(*v),
        IfdValue::Double(v) => TagValue::F64(*v),
        IfdValue::Rational(n, d) => {
            TagValue::F32(if *d == 0 { 0.0 } else { *n as f32 / *d as f32 })
        }
        IfdValue::SRational(n, d) => {
            TagValue::F64(if *d == 0 { 0.0 } else { *n as f64 / *d as f64 })
        }
        IfdValue::Ascii(s) => TagValue::Ascii(s.clone()),
        IfdValue::Ifd(v) => TagValue::U32(*v),
        IfdValue::IfdBig(v) => TagValue::U64(*v),
        IfdValue::List(items) => tag_value_from_list(items),
        _ => match value.clone().into_u64_vec() {
            Ok(xs) => {
                if xs.len() == 1 {
                    TagValue::U64(xs[0])
                } else {
                    TagValue::U64Slice(xs)
                }
            }
            Err(_) => TagValue::U8Slice(Vec::new()),
        },
    }
}

fn tag_value_from_list(items: &[IfdValue]) -> TagValue {
    if items.is_empty() {
        return TagValue::U8Slice(Vec::new());
    }
    let all_short = items.iter().all(|v| matches!(v, IfdValue::Short(_)));
    if all_short {
        let xs: Vec<u16> = items
            .iter()
            .filter_map(|v| match v {
                IfdValue::Short(x) => Some(*x),
                _ => None,
            })
            .collect();
        return if xs.len() == 1 {
            TagValue::U16(xs[0])
        } else {
            TagValue::U16Slice(xs)
        };
    }
    let all_byte = items
        .iter()
        .all(|v| matches!(v, IfdValue::Byte(_) | IfdValue::SignedByte(_)));
    if all_byte {
        return TagValue::U8Slice(
            items
                .iter()
                .filter_map(|v| match v {
                    IfdValue::Byte(x) => Some(*x),
                    IfdValue::SignedByte(x) => Some(*x as u8),
                    _ => None,
                })
                .collect(),
        );
    }
    let all_unsigned = items.iter().all(|v| matches!(v, IfdValue::Unsigned(_)));
    if all_unsigned {
        let xs: Vec<u32> = items
            .iter()
            .filter_map(|v| match v {
                IfdValue::Unsigned(x) => Some(*x),
                _ => None,
            })
            .collect();
        return if xs.len() == 1 {
            TagValue::U32(xs[0])
        } else {
            TagValue::U32Slice(xs)
        };
    }
    let all_unsigned_big = items
        .iter()
        .all(|v| matches!(v, IfdValue::UnsignedBig(_) | IfdValue::IfdBig(_)));
    if all_unsigned_big {
        let xs: Vec<u64> = items
            .iter()
            .filter_map(|v| match v {
                IfdValue::UnsignedBig(x) => Some(*x),
                IfdValue::IfdBig(x) => Some(*x),
                _ => None,
            })
            .collect();
        return if xs.len() == 1 {
            TagValue::U64(xs[0])
        } else {
            TagValue::U64Slice(xs)
        };
    }
    let all_signed_short = items.iter().all(|v| matches!(v, IfdValue::SignedShort(_)));
    if all_signed_short {
        let xs: Vec<i32> = items
            .iter()
            .filter_map(|v| match v {
                IfdValue::SignedShort(x) => Some(i32::from(*x)),
                _ => None,
            })
            .collect();
        return if xs.len() == 1 {
            TagValue::I16(xs[0] as i16)
        } else {
            // No I16/I32 slice variant exists; keep the sign-extended
            // bit patterns (rare for multi-value signed-short tags).
            TagValue::U64Slice(xs.into_iter().map(|x| x as u64).collect())
        };
    }
    let all_signed = items.iter().all(|v| matches!(v, IfdValue::Signed(_)));
    if all_signed {
        let xs: Vec<i32> = items
            .iter()
            .filter_map(|v| match v {
                IfdValue::Signed(x) => Some(*x),
                _ => None,
            })
            .collect();
        return if xs.len() == 1 {
            TagValue::I32(xs[0])
        } else {
            TagValue::U64Slice(xs.into_iter().map(|x| x as u64).collect())
        };
    }
    let all_float = items.iter().all(|v| matches!(v, IfdValue::Float(_)));
    if all_float {
        let xs: Vec<f32> = items
            .iter()
            .filter_map(|v| match v {
                IfdValue::Float(x) => Some(*x),
                _ => None,
            })
            .collect();
        return if xs.len() == 1 {
            TagValue::F32(xs[0])
        } else {
            TagValue::F32Slice(xs)
        };
    }
    let all_double = items.iter().all(|v| matches!(v, IfdValue::Double(_)));
    if all_double {
        let xs: Vec<f64> = items
            .iter()
            .filter_map(|v| match v {
                IfdValue::Double(x) => Some(*x),
                _ => None,
            })
            .collect();
        return if xs.len() == 1 {
            TagValue::F64(xs[0])
        } else {
            TagValue::F64Slice(xs)
        };
    }
    let all_rational = items.iter().all(|v| matches!(v, IfdValue::Rational(_, _)));
    if all_rational {
        return TagValue::F32Slice(
            items
                .iter()
                .filter_map(|v| match v {
                    IfdValue::Rational(n, d) => {
                        Some(if *d == 0 { 0.0 } else { *n as f32 / *d as f32 })
                    }
                    _ => None,
                })
                .collect(),
        );
    }
    let all_srational = items.iter().all(|v| matches!(v, IfdValue::SRational(_, _)));
    if all_srational {
        return TagValue::F64Slice(
            items
                .iter()
                .filter_map(|v| match v {
                    IfdValue::SRational(n, d) => {
                        Some(if *d == 0 { 0.0 } else { *n as f64 / *d as f64 })
                    }
                    _ => None,
                })
                .collect(),
        );
    }
    let all_ifd = items.iter().all(|v| matches!(v, IfdValue::Ifd(_)));
    if all_ifd {
        let xs: Vec<u32> = items
            .iter()
            .filter_map(|v| match v {
                IfdValue::Ifd(x) => Some(*x),
                _ => None,
            })
            .collect();
        return if xs.len() == 1 {
            TagValue::U32(xs[0])
        } else {
            TagValue::U32Slice(xs)
        };
    }
    // Mixed list: fall back to a u64 interpretation when every element
    // converts.
    let mut xs = Vec::with_capacity(items.len());
    for item in items {
        match tag_value_from_ifd(item).as_u64() {
            Some(v) => xs.push(v),
            None => return TagValue::U8Slice(Vec::new()),
        }
    }
    if xs.len() == 1 {
        TagValue::U64(xs[0])
    } else {
        TagValue::U64Slice(xs)
    }
}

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
use std::io::{Cursor, Read, Seek, SeekFrom, Write};

use tiff::decoder::ifd::Value as IfdValue;
use tiff::decoder::Decoder;
use tiff::tags::{ByteOrder, IfdPointer};

use crate::codec_query::is_predictor_capable;
use crate::encode::{
    encode_chunk, estimate_ifd_alloc_sizes, patch_strile_arrays_in_ifd, probe_ifd_slot,
    read_link_target, refresh_write_snapshot, scan_chain_links, scan_ifd_chain, write_chunk_at,
    write_custom_ifd, write_ifd, write_link, EncodeCodecOptions, TiffWriteState, WriteOpenMode,
};
use crate::error::{CoreResult, OpenOptions, TiffCoreError};
use crate::fields::{FieldInfo, FieldRegistry, TiffDataType};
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
const T_LERCPARAMS: u32 = 50674;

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
    /// `Group3Options` / `T4Options` bitmask (292).
    pub group3_options: u32,
    /// `LercParameters` `[version, additional_compression]` (50674).
    pub lerc_params: [u32; 2],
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

struct ReusableZlib(flate2::Decompress);

impl std::fmt::Debug for ReusableZlib {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ReusableZlib").finish()
    }
}

#[derive(Debug)]
struct CachedStrip {
    strip: u32,
    row_start: u32,
    data: Vec<u8>,
}

#[derive(Debug)]
enum IoBackend<R: Read + Seek> {
    Read(Decoder<R>),
    HeaderOnly(Option<R>),
    Write(R),
}

impl<R: Read + Seek> IoBackend<R> {
    fn inner_mut(&mut self) -> &mut R {
        match self {
            Self::Read(dec) => dec.inner(),
            Self::HeaderOnly(Some(r)) | Self::Write(r) => r,
            Self::HeaderOnly(None) => unreachable!("header-only reader unavailable"),
        }
    }

    fn decoder_mut(&mut self) -> CoreResult<&mut Decoder<R>> {
        match self {
            Self::Read(dec) => Ok(dec),
            Self::HeaderOnly(slot) => {
                let mut r = slot.take().ok_or_else(|| {
                    TiffCoreError::InvalidArgument("header-only reader unavailable".to_string())
                })?;
                let empty = match scan_ifd_chain(&mut r) {
                    Ok(c) => c.entries.is_empty(),
                    Err(e) => {
                        *slot = Some(r);
                        return Err(e);
                    }
                };
                if empty {
                    *slot = Some(r);
                    return Err(TiffCoreError::InvalidDirectory(0));
                }
                if let Err(e) = r.seek(SeekFrom::Start(0)) {
                    *slot = Some(r);
                    return Err(e.into());
                }
                let dec = Decoder::new(r)?;
                *self = Self::Read(dec);
                match self {
                    Self::Read(dec) => Ok(dec),
                    _ => unreachable!(),
                }
            }
            Self::Write(_) => Err(TiffCoreError::InvalidArgument(
                "read operation not supported in write mode".to_string(),
            )),
        }
    }
}

/// A TIFF document: a seekable reader/writer, its directory snapshots, a field
/// registry and open options.  Construct with [`TiffDocument::open`].
#[derive(Debug)]
pub struct TiffDocument<R: Read + Seek> {
    io: IoBackend<R>,
    write_state: Option<TiffWriteState>,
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
    codec_opts: EncodeCodecOptions,
    /// Tags that arrived via `read_custom_directory` field info.
    custom_tags: HashSet<u32>,
    /// Active custom field definitions while writing a custom/EXIF/GPS directory.
    active_custom_fields: Vec<FieldInfo>,
    /// Whether the main IFD chain has a cycle truncated during open.
    has_chain_cycle: bool,
    /// Visited offsets while walking a chained custom/SubIFD list.
    custom_chain_seen: HashSet<u64>,
    /// Custom/SubIFD offsets whose outgoing `NextIFD` link is a loop edge.
    custom_loop_sources: HashSet<u64>,
    /// Cached EOF offset for read-only documents so strip/tile reads avoid extra seeks.
    cached_file_len: Option<u64>,
    /// Reusable raw compressed-byte scratch buffer to avoid per-chunk reallocations.
    scratch_raw: Vec<u8>,
    /// Reusable zlib decompression state (avoids per-strip InflateState allocations).
    scratch_zlib: ReusableZlib,
}

fn build_tiff_limits(options: &OpenOptions) -> tiff::decoder::Limits {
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
    limits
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
        let scanned_chain = scan_ifd_chain(&mut reader).ok();
        let force_header_only = if let Some(ref c) = scanned_chain {
            if c.has_cycle && !c.entries.is_empty() {
                true
            } else if !c.entries.is_empty() {
                read_ifd_values_at(&mut reader, c.entries[0].1)
                    .map(|(vals, _)| {
                        let mixed_tile_strip = vals.contains_key(&T_ROWSPERSTRIP)
                            && (vals.contains_key(&T_TILEOFFSETS) || vals.contains_key(&T_TILEWIDTH));
                        let logluv = matches!(
                            vals.get(&T_PHOTOMETRIC).map(tag_value_from_ifd),
                            Some(TagValue::U16(32844 | 32845))
                        );
                        mixed_tile_strip || logluv
                    })
                    .unwrap_or(false)
            } else {
                false
            }
        } else {
            false
        };
        if let (Some(chain), true) = (scanned_chain, force_header_only) {
            let first_offset = chain.entries[0].1;
            let (values, _next) = read_ifd_values_at(&mut reader, first_offset)?;
            let mut info = build_info(&values, first_offset, None);
            info.next_offset = chain
                .entries
                .get(1)
                .map(|e| e.1);
            let geometry = info.geometry();
            let tag_map = build_read_tag_map(&values, &info);
            let offsets: Vec<u64> = chain.entries.iter().map(|e| e.1).collect();
            let mut doc = TiffDocument {
                io: IoBackend::HeaderOnly(Some(reader)),
                write_state: None,
                options,
                registry: FieldRegistry::standard(),
                info,
                geometry,
                tag_map,
                values,
                main_index: 0,
                first_offset,
                main_offsets: Some(offsets),
                mode: DirMode::Main,
                decoder_matches: false,
                cumulated_alloc: 0,
                scanline_cache: None,
                big_endian_file: chain.mode.big_endian,
                bigtiff_file: chain.mode.bigtiff,
                jpeg_color_mode: 0,
                codec_opts: EncodeCodecOptions::default(),
                custom_tags: HashSet::new(),
                active_custom_fields: Vec::new(),
                has_chain_cycle: chain.has_cycle,
                custom_chain_seen: HashSet::new(),
                custom_loop_sources: HashSet::new(),
                cached_file_len: None,
                scratch_raw: Vec::new(),
                scratch_zlib: ReusableZlib(flate2::Decompress::new(true)),
            };
            doc.sync_sgilog_format();
            let ifd_alloc = (doc.info.present_tags.len() as u64)
                .saturating_mul(12)
                .max(12);
            doc.check_alloc(ifd_alloc)?;
            return Ok(doc);
        }
        let _ = reader.seek(SeekFrom::Start(0));
        let bigtiff_file = peek_bigtiff(&mut reader);
        let mut decoder = Decoder::new(reader)?;
        let limits = build_tiff_limits(&options);
        decoder = decoder.with_limits(limits);
        let big_endian_file = matches!(decoder.byte_order(), ByteOrder::BigEndian);
        let first_offset = decoder.ifd_pointer().map(|p| p.0).unwrap_or(0);
        let mut doc = TiffDocument {
            io: IoBackend::Read(decoder),
            write_state: None,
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
            codec_opts: EncodeCodecOptions::default(),
            custom_tags: HashSet::new(),
            active_custom_fields: Vec::new(),
            has_chain_cycle: false,
            custom_chain_seen: HashSet::new(),
            custom_loop_sources: HashSet::new(),
            cached_file_len: None,
            scratch_raw: Vec::new(),
            scratch_zlib: ReusableZlib(flate2::Decompress::new(true)),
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

    /// Open a document reading only its TIFF header without parsing IFD 0 (`"rh"`).
    pub fn open_header_only_with_options(mut reader: R, options: OpenOptions) -> CoreResult<Self> {
        reader.seek(SeekFrom::Start(0))?;
        let mut hdr = [0u8; 8];
        reader.read_exact(&mut hdr)?;
        let big_endian_file = match &hdr[..2] {
            b"II" => false,
            b"MM" => true,
            _ => {
                return Err(TiffCoreError::InvalidArgument(
                    "not a TIFF file (invalid byte order mark)".to_string(),
                ))
            }
        };
        let magic = if big_endian_file {
            u16::from_be_bytes([hdr[2], hdr[3]])
        } else {
            u16::from_le_bytes([hdr[2], hdr[3]])
        };
        let (bigtiff_file, first_offset) = match magic {
            42 => {
                let b4: [u8; 4] = hdr[4..8].try_into().unwrap();
                let ptr = if big_endian_file {
                    u32::from_be_bytes(b4)
                } else {
                    u32::from_le_bytes(b4)
                };
                (false, u64::from(ptr))
            }
            43 => {
                let mut ptr_bytes = [0u8; 8];
                reader.read_exact(&mut ptr_bytes)?;
                let ptr = if big_endian_file {
                    u64::from_be_bytes(ptr_bytes)
                } else {
                    u64::from_le_bytes(ptr_bytes)
                };
                (true, ptr)
            }
            other => {
                return Err(TiffCoreError::InvalidArgument(format!(
                    "invalid TIFF version magic {other}"
                )))
            }
        };
        Ok(TiffDocument {
            io: IoBackend::HeaderOnly(Some(reader)),
            write_state: None,
            options,
            registry: FieldRegistry::standard(),
            info: empty_info(0),
            geometry: ImageGeometry::default(),
            tag_map: IfdTagMap::new(),
            values: BTreeMap::new(),
            main_index: u32::MAX,
            first_offset,
            main_offsets: None,
            mode: DirMode::Main,
            decoder_matches: false,
            cumulated_alloc: 0,
            scanline_cache: None,
            big_endian_file,
            bigtiff_file,
            jpeg_color_mode: 0,
            codec_opts: EncodeCodecOptions::default(),
            custom_tags: HashSet::new(),
            active_custom_fields: Vec::new(),
            has_chain_cycle: false,
            custom_chain_seen: HashSet::new(),
            custom_loop_sources: HashSet::new(),
            cached_file_len: None,
            scratch_raw: Vec::new(),
            scratch_zlib: ReusableZlib(flate2::Decompress::new(true)),
        })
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
        self.io.inner_mut()
    }

    /// Whether the document was opened in write mode (`"w..."`).
    pub fn is_write_mode(&self) -> bool {
        self.write_state.is_some()
    }

    /// Geometry view of the current directory.
    pub fn geometry(&self) -> &ImageGeometry {
        &self.geometry
    }

    /// Set `TIFFTAG_JPEGCOLORMODE` (`0` = raw YCbCr, `1` = `JPEGCOLORMODE_RGB`).
    pub fn set_jpeg_color_mode(&mut self, mode: i32) {
        self.jpeg_color_mode = mode;
        self.codec_opts.jpeg_color_mode = mode;
        self.geometry.upsampled =
            mode == 1 && self.info.compression == 7 && self.info.photometric == Some(6);
        self.scanline_cache = None;
    }

    /// Current `TIFFTAG_JPEGCOLORMODE` value.
    pub fn jpeg_color_mode(&self) -> i32 {
        self.jpeg_color_mode
    }

    fn apply_effective_sample_format(&mut self, eff_bps: u16, eff_sf: u16) {
        if let Some(st) = self.write_state.as_mut() {
            st.tags.insert(T_BITSPERSAMPLE, TagValue::U16(eff_bps));
            st.tags.insert(T_SAMPLEFORMAT, TagValue::U16(eff_sf));
            self.sync_write_snapshot();
            self.scanline_cache = None;
            return;
        }
        let spp = usize::from(self.info.samples_per_pixel.max(1));
        self.geometry.bits_per_sample = eff_bps;
        self.info.bits_per_sample = vec![eff_bps; spp];
        self.info.sample_format = vec![eff_sf; spp];
        self.tag_map.insert(T_BITSPERSAMPLE as u16, TagValue::U16(eff_bps));
        self.tag_map.insert(T_SAMPLEFORMAT as u16, TagValue::U16(eff_sf));
        self.scanline_cache = None;
    }

    fn sync_sgilog_format(&mut self) {
        if !matches!(self.info.compression, 34676 | 34677) || self.write_state.is_some() {
            return;
        }
        let (eff_bps, eff_sf) = match self.codec_opts.sgilog_datafmt {
            0 => (32u16, 3u16),
            3 => (8u16, 1u16),
            _ => (16u16, 2u16),
        };
        self.apply_effective_sample_format(eff_bps, eff_sf);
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
        if let Some(st) = &self.write_state {
            let base = st.dir_records.len();
            let (extra, _) = self.scan_write_tail_links();
            return Ok((base + extra.len()) as u32);
        }
        Ok(self.ensure_main_offsets()?.len() as u32)
    }

    /// Whether the current directory is the last main-chain directory
    /// (`TIFFLastDirectory`).
    pub fn is_last_directory(&self) -> bool {
        if let Some(st) = &self.write_state {
            if let Some(idx) = st.active_existing_dir {
                return idx + 1 >= st.dir_records.len();
            }
            return true;
        }
        self.info.next_offset.is_none()
    }

    /// Position on the last main-chain directory (`TIFFLastDirectory` seek helper).
    /// Returns the new current directory index.
    pub fn last_directory(&mut self) -> CoreResult<u32> {
        if let Some(st) = &self.write_state {
            if st.dir_records.is_empty() {
                return Err(TiffCoreError::InvalidDirectory(0));
            }
            let last = (st.dir_records.len() - 1) as u32;
            self.set_directory(last)?;
            return Ok(last);
        }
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
        if self.is_write_mode() {
            return self.switch_write_dir(n);
        }
        self.custom_chain_seen.clear();
        let offsets = self.ensure_main_offsets()?;
        let Some(&offset) = offsets.get(n as usize) else {
            return Err(TiffCoreError::InvalidDirectory(n));
        };
        if self.has_chain_cycle || matches!(self.io, IoBackend::HeaderOnly(_)) {
            self.load_custom_snapshot(offset, &[])?;
            self.mode = DirMode::Main;
            self.info.next_offset = offsets.get(n as usize + 1).copied();
            self.main_index = n;
            return Ok(());
        }
        let res = {
            let dec = self.io.decoder_mut()?;
            dec.seek_to_image(n as usize)
        };
        match res {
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
                self.mode = DirMode::Main;
                self.main_index = n;
                Ok(())
            }
        }
    }

    fn sync_write_snapshot(&mut self) {
        let Some(state) = &self.write_state else {
            return;
        };
        let (mut info, _geom, tag_map) = refresh_write_snapshot(&state.tags);
        if let Some(idx) = state.active_existing_dir {
            if let Some(rec) = state.dir_records.get(idx) {
                info.offset = rec.ifd_offset;
                info.next_offset = (rec.next_ifd_offset != 0).then_some(rec.next_ifd_offset);
            }
        } else if let Some((off, _, _)) = state.active_sub_dir {
            info.offset = off;
        }
        if state.striles_ready {
            if info.is_tiled {
                info.tile_offsets = state.strile_offsets.clone();
                info.tile_byte_counts = state.strile_counts.clone();
            } else {
                info.strip_offsets = state.strile_offsets.clone();
                info.strip_byte_counts = state.strile_counts.clone();
            }
        }
        self.geometry = info.geometry();
        self.geometry.upsampled =
            self.jpeg_color_mode == 1 && info.compression == 7 && info.photometric == Some(6);
        self.info = info;
        self.tag_map = tag_map;
        self.main_index = state.dir_index;
        self.sync_sgilog_format();
    }

    fn scan_write_tail_links(&mut self) -> (Vec<(u64, u64, u64, u64)>, Option<u64>) {
        let Some(st) = &self.write_state else {
            return (Vec::new(), None);
        };
        let be = st.mode.big_endian;
        let bigtiff = st.mode.bigtiff;
        let (link_pos, expected_next) = match st.dir_records.last() {
            Some(last) => (last.next_link_pos, last.next_ifd_offset),
            None => (if bigtiff { 8 } else { 4 }, 0),
        };
        let seen_set: HashSet<u64> = st.dir_records.iter().map(|r| r.ifd_offset).collect();
        let IoBackend::Write(ref mut writer) = self.io else {
            return (Vec::new(), None);
        };
        let Some(disk_next) = read_link_target(writer, link_pos, be, bigtiff) else {
            return (Vec::new(), None);
        };
        if disk_next == 0 || disk_next == expected_next {
            return (Vec::new(), None);
        }
        let mut seen = seen_set;
        let (entries, broken, _) = scan_chain_links(writer, be, bigtiff, link_pos, disk_next, &mut seen);
        (entries, broken)
    }

    fn switch_write_dir(&mut self, n: u32) -> CoreResult<()> {
        let rec_count = self
            .write_state
            .as_ref()
            .map(|st| st.dir_records.len())
            .ok_or(TiffCoreError::InvalidDirectory(n))?;
        if (n as usize) >= rec_count {
            let (extra, broken) = self.scan_write_tail_links();
            let tail_idx = n as usize - rec_count;
            let target_off = extra
                .get(tail_idx)
                .map(|e| e.1)
                .or_else(|| (tail_idx == extra.len()).then_some(broken).flatten());
            if let Some(off) = target_off {
                let _ = read_ifd_values_at(self.io.inner_mut(), off);
                self.main_index = u32::MAX;
                self.info.offset = 0;
                if let Some(st) = &mut self.write_state {
                    st.dir_index = u32::MAX;
                    st.active_existing_dir = None;
                }
            }
            return Err(TiffCoreError::InvalidDirectory(n));
        }
        let rec = self.write_state.as_ref().unwrap().dir_records[n as usize].clone();
        let (values, parsed_ok) = match read_ifd_values_at(self.io.inner_mut(), rec.ifd_offset) {
            Ok((vals, _next)) => (vals, true),
            Err(e) => {
                if rec.tags.is_empty() {
                    return Err(e);
                }
                (BTreeMap::new(), false)
            }
        };
        if parsed_ok || !rec.tags.is_empty() {
            self.values = values;
        }
        let info_read = build_info(
            &self.values,
            rec.ifd_offset,
            (rec.next_ifd_offset != 0).then_some(rec.next_ifd_offset),
        );
        if rec.tags.is_empty() {
            let mut st_tags = BTreeMap::new();
            let map = build_tag_map(&self.values, &info_read);
            for (t16, v) in map.iter() {
                st_tags.insert(u32::from(*t16), v.clone());
            }
            if let Some(s) = read_raw_ifd_ascii(
                self.io.inner_mut(),
                rec.ifd_offset,
                self.big_endian_file,
                self.bigtiff_file,
                333,
            ) {
                st_tags.insert(333, TagValue::Ascii(s));
            }
            let raw_u64 = |tag: u32| -> Vec<u64> {
                self.values
                    .get(&tag)
                    .and_then(|v| v.clone().into_u64_vec().ok())
                    .unwrap_or_default()
            };
            let is_tiled = !raw_u64(T_TILEOFFSETS).is_empty()
                || !raw_u64(T_TILEBYTECOUNTS).is_empty()
                || st_tags.contains_key(&T_TILEWIDTH);
            let offs = if is_tiled {
                raw_u64(T_TILEOFFSETS)
            } else {
                raw_u64(T_STRIPOFFSETS)
            };
            let cnts = if is_tiled {
                raw_u64(T_TILEBYTECOUNTS)
            } else {
                raw_u64(T_STRIPBYTECOUNTS)
            };
            let st = self.write_state.as_mut().unwrap();
            st.tags = st_tags;
            st.strile_offsets = offs;
            st.strile_counts = cnts;
            st.striles_ready = !st.strile_offsets.is_empty();
            st.deferred_striles = false;
            st.dir_records[n as usize].tags = st.tags.clone();
            st.dir_records[n as usize].strile_offsets = st.strile_offsets.clone();
            st.dir_records[n as usize].strile_counts = st.strile_counts.clone();
            st.dir_records[n as usize].striles_ready = st.striles_ready;
        } else {
            let st = self.write_state.as_mut().unwrap();
            st.tags = rec.tags;
            st.strile_offsets = rec.strile_offsets;
            st.strile_counts = rec.strile_counts;
            st.striles_ready = rec.striles_ready;
            st.deferred_striles = rec.deferred_striles;
        }
        let probed_main = if parsed_ok && rec.slot_bytes == 0 {
            let be = self.big_endian_file;
            let bt = self.bigtiff_file;
            probe_ifd_slot(self.io.inner_mut(), rec.ifd_offset, be, bt).ok()
        } else {
            None
        };
        let st = self.write_state.as_mut().unwrap();
        if let Some((slot_end, slot_bytes)) = probed_main {
            st.dir_records[n as usize].slot_end = slot_end;
            st.dir_records[n as usize].slot_bytes = slot_bytes;
        }
        let rec_ref = &mut st.dir_records[n as usize];
        if rec_ref.ifd_offset + rec_ref.slot_bytes == st.append_pos {
            rec_ref.allow_eof_expand = true;
        }
        st.active_existing_dir = Some(n as usize);
        st.active_custom_offset = None;
        st.active_sub_dir = None;
        st.dir_index = n;
        st.dirty = false;
        st.flushed_link_pos = None;
        st.custom_mode = false;
        st.cur_strip_idx = None;
        st.cur_strip_data.clear();
        st.cur_strip_rows_written = 0;

        let (mut info, _g, tag_map) = refresh_write_snapshot(&st.tags);
        if st.striles_ready {
            if info.is_tiled {
                info.tile_offsets = st.strile_offsets.clone();
                info.tile_byte_counts = st.strile_counts.clone();
            } else {
                info.strip_offsets = st.strile_offsets.clone();
                info.strip_byte_counts = st.strile_counts.clone();
            }
        } else if !info_read.strip_offsets.is_empty() || !info_read.tile_offsets.is_empty() {
            info = info_read;
        }
        info.offset = rec.ifd_offset;
        info.next_offset = (rec.next_ifd_offset != 0).then_some(rec.next_ifd_offset);
        self.geometry = info.geometry();
        self.geometry.upsampled =
            self.jpeg_color_mode == 1 && info.compression == 7 && info.photometric == Some(6);
        self.info = info;
        self.tag_map = tag_map;
        self.main_index = n;
        self.mode = DirMode::Main;
        self.scanline_cache = None;
        self.custom_tags.clear();
        if parsed_ok {
            let tags = &self.write_state.as_ref().unwrap().tags;
            if !tags.contains_key(&T_IMAGEWIDTH) {
                return Err(TiffCoreError::MissingField(T_IMAGEWIDTH as u16));
            }
            if !tags.contains_key(&T_IMAGELENGTH) {
                return Err(TiffCoreError::MissingField(T_IMAGELENGTH as u16));
            }
        }
        Ok(())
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
        if matches!(self.mode, DirMode::Custom { .. }) {
            let cur_off = self.current_dir_offset();
            if self.custom_loop_sources.contains(&cur_off) {
                return Ok(false);
            }
            self.custom_chain_seen.insert(cur_off);
            if let Some(next_off) = self.info.next_offset {
                if !self.custom_chain_seen.insert(next_off) {
                    self.custom_loop_sources.insert(cur_off);
                    return Ok(false);
                }
                self.load_custom_snapshot(next_off, &[])?;
                self.main_index = self.main_index.saturating_add(1);
                if let Some(st) = &mut self.write_state {
                    st.dir_index = self.main_index;
                }
                return Ok(true);
            }
            return Ok(false);
        }
        if self.has_chain_cycle || matches!(self.io, IoBackend::HeaderOnly(_)) {
            let offsets = self.ensure_main_offsets()?;
            let next_idx = (self.main_index as usize) + 1;
            if next_idx >= offsets.len() {
                return Ok(false);
            }
            let offset = offsets[next_idx];
            self.load_custom_snapshot(offset, &[])?;
            self.mode = DirMode::Main;
            self.info.next_offset = offsets.get(next_idx + 1).copied();
            self.main_index = next_idx as u32;
            return Ok(true);
        }
        if let Some(st) = &self.write_state {
            let next = st.dir_index.saturating_add(1);
            if (next as usize) < st.dir_records.len() {
                self.switch_write_dir(next)?;
                return Ok(true);
            }
            return Ok(false);
        }
        if !self.decoder_matches {
            if let Ok(dec) = self.io.decoder_mut() {
                if dec.seek_to_image(self.main_index as usize).is_ok() {
                    self.decoder_matches = true;
                }
            }
        }
        let next_res = {
            let dec = self.io.decoder_mut()?;
            dec.next_image()
        };
        match next_res {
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

    /// Reset the active subdirectory offset to `0` (`TIFFSetSubDirectory(tif, 0)`).
    pub fn reset_sub_directory_zero(&mut self) {
        self.main_index = u32::MAX;
        self.info.offset = 0;
        if let Some(st) = &mut self.write_state {
            st.active_existing_dir = None;
            st.flushed_link_pos = None;
            st.active_custom_offset = None;
            st.active_sub_dir = None;
            st.dir_index = u32::MAX;
        }
    }

    /// Emit deferred initial unknown-tag warnings once a global tag extender has run.
    pub fn finish_initial_extender(&mut self) {
        if self.options.defer_initial_unknown_tag_warnings {
            self.options.defer_initial_unknown_tag_warnings = false;
            self.warn_unknown_tags();
        }
    }

    /// Read the directory at `offset` as the current (sub) directory
    /// (`TIFFSetSubDirectory`). Main-chain offsets position on that
    /// directory; other offsets load a lenient custom snapshot.
    pub fn set_sub_directory(&mut self, offset: u64) -> CoreResult<()> {
        if offset == 0 {
            self.reset_sub_directory_zero();
            return Err(TiffCoreError::InvalidArgument(
                "TIFFSetSubDirectory: offset 0".to_string(),
            ));
        }
        if let Some(st) = &self.write_state {
            if let Some(pos) = st.dir_records.iter().position(|r| r.ifd_offset == offset) {
                return self.switch_write_dir(pos as u32);
            }
            if let Err(e) = self.load_custom_snapshot(offset, &[]) {
                self.main_index = u32::MAX;
                self.info.offset = 0;
                if let Some(st_mut) = &mut self.write_state {
                    st_mut.dir_index = u32::MAX;
                    st_mut.active_existing_dir = None;
                }
                return Err(e);
            }
            self.main_index = 0;
            if let Some(st_mut) = &mut self.write_state {
                st_mut.dir_index = 0;
                st_mut.active_existing_dir = None;
                let slot = st_mut
                    .custom_slots
                    .get(&offset)
                    .copied()
                    .unwrap_or((0, 0));
                st_mut.active_custom_offset = None;
                st_mut.active_sub_dir = Some((offset, slot.0, slot.1));
            }
            return Ok(());
        }
        let offsets = self.ensure_main_offsets()?;
        if let Some(pos) = offsets.iter().position(|o| *o == offset) {
            return self.set_directory(pos as u32);
        }
        if let Err(e) = self.load_custom_snapshot(offset, &[]) {
            self.main_index = u32::MAX;
            self.info.offset = 0;
            return Err(e);
        }
        self.custom_chain_seen.clear();
        self.main_index = 0;
        Ok(())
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
        if let Some(st) = &self.write_state {
            st.tags.contains_key(&tag)
        } else {
            self.values.contains_key(&tag)
        }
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
        let reader = self.io.inner_mut();
        reader.seek(SeekFrom::Start(offset))?;
        reader.read_exact(&mut out[..n])?;
        Ok(n)
    }

    fn current_file_len(&mut self) -> CoreResult<u64> {
        if !self.is_write_mode() {
            if let Some(len) = self.cached_file_len {
                return Ok(len);
            }
            let len = self.io.inner_mut().seek(SeekFrom::End(0))?;
            self.cached_file_len = Some(len);
            return Ok(len);
        }
        Ok(self.io.inner_mut().seek(SeekFrom::End(0))?)
    }

    fn read_raw_chunk_into_scratch(&mut self, index: u32, is_tile: bool) -> CoreResult<usize> {
        let (offset, bytecount) = self.strile_range(index, is_tile)?;
        self.check_alloc(bytecount)?;
        let n = usize::try_from(bytecount)
            .map_err(|_| TiffCoreError::LimitsExceeded("raw chunk too large".to_string()))?;
        let file_len = self.current_file_len()?;
        if offset > file_len || bytecount > file_len - offset {
            return Err(TiffCoreError::Io(std::io::Error::from(
                std::io::ErrorKind::UnexpectedEof,
            )));
        }
        let mut buf = std::mem::take(&mut self.scratch_raw);
        buf.resize(n, 0);
        let reader = self.io.inner_mut();
        let res = (|| -> CoreResult<()> {
            reader.seek(SeekFrom::Start(offset))?;
            reader.read_exact(&mut buf[..n])?;
            Ok(())
        })();
        self.scratch_raw = buf;
        res?;
        Ok(n)
    }

    /// Read a contiguous slice of uncompressed rows from `strip` into `buf` (reusing its capacity).
    pub(crate) fn read_uncompressed_strip_rows(
        &mut self,
        strip: u32,
        start_row: u32,
        num_rows: u32,
        buf: &mut Vec<u8>,
    ) -> CoreResult<()> {
        let row_bytes = usize::try_from(self.geometry.scanline_size_64())
            .map_err(|_| TiffCoreError::InvalidGeometry("scanline size overflow"))?;
        let want = (num_rows as usize)
            .checked_mul(row_bytes)
            .ok_or(TiffCoreError::LimitsExceeded("row window overflow".to_string()))?;
        let (offset, bytecount) = self.strile_range(strip, false)?;
        let file_len = self.current_file_len()?;
        if offset > file_len || bytecount > file_len - offset {
            return Err(TiffCoreError::Io(std::io::Error::from(
                std::io::ErrorKind::UnexpectedEof,
            )));
        }
        let byte_off_in_strip = (start_row as u64).saturating_mul(row_bytes as u64);
        let avail_in_strip = bytecount.saturating_sub(byte_off_in_strip);
        let copy_n = (avail_in_strip as usize).min(want);
        buf.resize(want, 0);
        if copy_n > 0 {
            let reader = self.io.inner_mut();
            reader.seek(SeekFrom::Start(offset + byte_off_in_strip))?;
            reader.read_exact(&mut buf[..copy_n])?;
        }
        if copy_n < want {
            buf[copy_n..want].fill(0);
        }
        let bps = self.info.bits_per_sample_scalar();
        swap_to_host(&mut buf[..want], bps, self.big_endian_file);
        Ok(())
    }

    pub(crate) fn read_raw_chunk_vec(&mut self, index: u32, is_tile: bool) -> CoreResult<Vec<u8>> {
        let (offset, bytecount) = self.strile_range(index, is_tile)?;
        self.check_alloc(bytecount)?;
        let n = usize::try_from(bytecount)
            .map_err(|_| TiffCoreError::LimitsExceeded("raw chunk too large".to_string()))?;
        let file_len = self.current_file_len()?;
        if offset > file_len || bytecount > file_len - offset {
            return Err(TiffCoreError::Io(std::io::Error::from(
                std::io::ErrorKind::UnexpectedEof,
            )));
        }
        let mut buf = vec![0u8; n];
        let reader = self.io.inner_mut();
        reader.seek(SeekFrom::Start(offset))?;
        reader.read_exact(&mut buf)?;
        Ok(buf)
    }

    /// Direct zero-allocation read for uncompressed chunks into caller's output slice.
    fn read_uncompressed_chunk_into(
        &mut self,
        index: u32,
        is_tile: bool,
        out: &mut [u8],
    ) -> CoreResult<usize> {
        let (_chunk_w, _chunk_h, _spp_chunk, expected, _packed_ycbcr) =
            self.prepare_chunk_params(index, is_tile)?;
        let expected_usize = usize::try_from(expected)
            .map_err(|_| TiffCoreError::LimitsExceeded("chunk too large".to_string()))?;
        if out.len() < expected_usize {
            return Err(TiffCoreError::InsufficientBuffer {
                needed: expected_usize,
                provided: out.len(),
            });
        }
        let (offset, bytecount) = self.strile_range(index, is_tile)?;
        self.check_alloc(expected)?;
        let file_len = self.current_file_len()?;
        if offset > file_len || bytecount > file_len - offset {
            return Err(TiffCoreError::Io(std::io::Error::from(
                std::io::ErrorKind::UnexpectedEof,
            )));
        }
        let raw_len = usize::try_from(bytecount)
            .map_err(|_| TiffCoreError::LimitsExceeded("raw chunk too large".to_string()))?;
        let copy_n = raw_len.min(expected_usize);
        let reader = self.io.inner_mut();
        if copy_n > 0 {
            reader.seek(SeekFrom::Start(offset))?;
            reader.read_exact(&mut out[..copy_n])?;
        }
        if copy_n < expected_usize {
            out[copy_n..expected_usize].fill(0);
        }
        let bps = self.info.bits_per_sample_scalar();
        swap_to_host(&mut out[..expected_usize], bps, self.big_endian_file);
        Ok(expected_usize)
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
        if let Some(n) = self.try_read_chunk_into(strip, false, out)? {
            return Ok(n);
        }
        let data = self.decode_encoded_chunk(strip, false, ChunkMode::Encoded)?;
        copy_to_out(&data, out)
    }

    /// Direct zero-intermediate-buffer decode into caller `out` for common
    /// uncompressed, LZW, Deflate, and Zstd chunks.
    fn try_read_chunk_into(
        &mut self,
        index: u32,
        is_tile: bool,
        out: &mut [u8],
    ) -> CoreResult<Option<usize>> {
        let compression = self.info.compression;
        if self.info.fill_order != 1 || !matches!(compression, 1 | 5 | 8 | 32946 | 50000) {
            return Ok(None);
        }
        let bps = self.info.bits_per_sample_scalar();
        if compression != 1 && !(bps == 1 || bps == 2 || bps == 4 || bps % 8 == 0) {
            return Ok(None);
        }
        let (chunk_w, chunk_h, spp_chunk, expected, packed_ycbcr) =
            self.prepare_chunk_params(index, is_tile)?;
        if packed_ycbcr {
            return Ok(None);
        }
        if compression == 1 {
            return self.read_uncompressed_chunk_into(index, is_tile, out).map(Some);
        }
        let expected_usize = usize::try_from(expected)
            .map_err(|_| TiffCoreError::LimitsExceeded("chunk too large".to_string()))?;
        if out.len() < expected_usize {
            return Err(TiffCoreError::InsufficientBuffer {
                needed: expected_usize,
                provided: out.len(),
            });
        }
        self.check_alloc(expected)?;
        let raw_n = self.read_raw_chunk_into_scratch(index, is_tile)?;
        let raw_buf = std::mem::take(&mut self.scratch_raw);
        let res = match compression {
            5 => {
                let is_lsb = raw_n >= 2 && raw_buf[0] == 0 && raw_buf[1] & 0x1 != 0;
                if is_lsb {
                    self.scratch_raw = raw_buf;
                    return Ok(None);
                }
                decode_lzw_msb_into(&raw_buf[..raw_n], &mut out[..expected_usize]).map(|_| ())
            }
            8 | 32946 => decode_deflate_into(
                &mut self.scratch_zlib.0,
                &raw_buf[..raw_n],
                &mut out[..expected_usize],
            ),
            50000 => decode_zstd_into(&raw_buf[..raw_n], &mut out[..expected_usize]),
            _ => unreachable!(),
        };
        self.scratch_raw = raw_buf;
        res?;
        let sample_format = if self.info.planar_config == 2 {
            let spp_plane = self.strips_per_plane();
            let plane = if spp_plane == 0 {
                0
            } else {
                index / spp_plane
            };
            self.info.sample_format_at(plane as usize)
        } else {
            self.info.sample_format_scalar()
        };
        let predictor = effective_predictor(compression, self.info.predictor);
        postprocess_encoded(
            &mut out[..expected_usize],
            chunk_w,
            spp_chunk,
            chunk_h,
            bps,
            predictor,
            sample_format,
            self.big_endian_file,
        )?;
        Ok(Some(expected_usize))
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
        if let Some(n) = self.try_read_chunk_into(tile, true, out)? {
            return Ok(n);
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
        let within = (row - in_plane * eff_rps) as u32;
        let strip_rows = self.strip_rows_actual(strip)?;
        let packed_ycbcr = self.info.photometric == Some(6)
            && self.info.planar_config == 1
            && self.info.samples_per_pixel == 3
            && self.info.ycbcr_subsampling != [1, 1]
            && !self.geometry.upsampled;
        let est_strip_bytes = (scanline as u64).saturating_mul(u64::from(strip_rows));
        if self.info.compression == 1
            && self.info.fill_order == 1
            && !packed_ycbcr
            && est_strip_bytes > 96 * 1024
        {
            let rows_per_win = ((64 * 1024) / scanline).max(1) as u32;
            let win_start = (within / rows_per_win) * rows_per_win;
            let win_rows = rows_per_win.min(strip_rows.saturating_sub(win_start));
            let need = match &self.scanline_cache {
                Some(c) => c.strip != strip || c.row_start != win_start,
                None => true,
            };
            if need {
                let mut buf = self
                    .scanline_cache
                    .take()
                    .map(|c| c.data)
                    .unwrap_or_default();
                let res = self.read_uncompressed_strip_rows(strip, win_start, win_rows, &mut buf);
                if res.is_ok() {
                    self.scanline_cache = Some(CachedStrip {
                        strip,
                        row_start: win_start,
                        data: buf,
                    });
                }
                res?;
            }
            let cache = self.scanline_cache.as_ref().unwrap();
            let start = (within - win_start) as usize * scanline;
            let avail = cache.data.len().saturating_sub(start);
            let copied = avail.min(scanline);
            if copied > 0 {
                out[..copied].copy_from_slice(&cache.data[start..start + copied]);
            }
            if copied < scanline {
                out[copied..scanline].fill(0);
            }
            return Ok(());
        }
        let need_decode = match &self.scanline_cache {
            Some(cache) => cache.strip != strip || cache.row_start != 0,
            None => true,
        };
        if need_decode {
            let data = self.decode_encoded_chunk(strip, false, ChunkMode::Encoded)?;
            self.scanline_cache = Some(CachedStrip {
                strip,
                row_start: 0,
                data,
            });
        }
        let cache = self.scanline_cache.as_ref().unwrap();
        let start = within as usize * scanline;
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
                "TIFFReadEncodedTile: Can not read tiles from a striped image".to_string(),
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
        let IoBackend::Read(ref mut decoder) = self.io else {
            return;
        };
        let offset = decoder
            .ifd_pointer()
            .map(|p| p.0)
            .unwrap_or(self.info.offset);
        let next_offset = {
            let ifd = decoder.image_ifd();
            ifd.directory().next().map(|p| p.0)
        };
        let mut values: BTreeMap<u32, IfdValue> = BTreeMap::new();
        for item in decoder.tag_iter() {
            if let Ok((tag, value)) = item {
                values.insert(u32::from(tag.to_u16()), value);
            }
        }
        self.values = values;
        self.info = build_info(&self.values, offset, next_offset);
        self.geometry = self.info.geometry();
        self.tag_map = build_read_tag_map(&self.values, &self.info);
        if self.values.contains_key(&333) {
            let be = self.big_endian_file;
            let bt = self.bigtiff_file;
            if let Some(s) = read_raw_ifd_ascii(self.io.inner_mut(), offset, be, bt, 333) {
                self.tag_map.insert(333, TagValue::Ascii(s));
            }
        }
        self.mode = DirMode::Main;
        self.jpeg_color_mode = 0;
        self.codec_opts.sgilog_datafmt = 1;
        self.custom_tags.clear();
        self.scanline_cache = None;
        self.sync_sgilog_format();
        if !self.options.defer_initial_unknown_tag_warnings {
            self.warn_unknown_tags();
        }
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
        let (next_offset, values) = match &mut self.io {
            IoBackend::Read(decoder) => {
                let dir = decoder.read_directory(IfdPointer(offset))?;
                let next_offset = dir.next().map(|p| p.0);
                let mut values: BTreeMap<u32, IfdValue> = BTreeMap::new();
                let ifd = decoder.read_directory_tags(&dir);
                for item in ifd.tag_iter() {
                    if let Ok((tag, value)) = item {
                        values.insert(u32::from(tag.to_u16()), value);
                    }
                }
                (next_offset, values)
            }
            IoBackend::Write(rw) | IoBackend::HeaderOnly(Some(rw)) => {
                let (values, next_offset) = read_ifd_values_at(rw, offset)?;
                (next_offset, values)
            }
            IoBackend::HeaderOnly(None) => {
                return Err(TiffCoreError::InvalidArgument(
                    "header-only reader unavailable".to_string(),
                ));
            }
        };
        self.values = values;
        self.info = build_info(&self.values, offset, next_offset);
        self.geometry = self.info.geometry();
        self.tag_map = build_read_tag_map(&self.values, &self.info);
        if self.values.contains_key(&333) {
            let be = self.big_endian_file;
            let bt = self.bigtiff_file;
            if let Some(s) = read_raw_ifd_ascii(self.io.inner_mut(), offset, be, bt, 333) {
                self.tag_map.insert(333, TagValue::Ascii(s));
            }
        }
        self.mode = DirMode::Custom { offset };
        self.main_index = 0;
        let probed_slot = if self.write_state.is_some() {
            let be = self.big_endian_file;
            let bt = self.bigtiff_file;
            let rw = self.io.inner_mut();
            probe_ifd_slot(rw, offset, be, bt).ok()
        } else {
            None
        };
        if let Some(st) = self.write_state.as_mut() {
            st.reset_for_next_dir();
            st.dir_index = 0;
            st.active_existing_dir = None;
            for (t16, v) in self.tag_map.iter() {
                st.tags.insert(u32::from(*t16), v.clone());
            }
            let striles = if self.info.is_tiled {
                (&self.info.tile_offsets, &self.info.tile_byte_counts)
            } else {
                (&self.info.strip_offsets, &self.info.strip_byte_counts)
            };
            if !striles.0.is_empty() {
                st.strile_offsets = striles.0.clone();
                st.strile_counts = striles.1.clone();
                st.striles_ready = true;
            }
            if let Some(slot) = probed_slot {
                st.custom_slots.entry(offset).or_insert(slot);
            }
            let cur_slot = st.custom_slots.get(&offset).copied();
            st.custom_allow_eof_expand =
                cur_slot.is_some_and(|(_, sb)| sb > 0 && offset + sb == st.append_pos);
            st.active_custom_offset = Some(offset);
        }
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
        let decoder = self.io.decoder_mut()?;
        while cur != 0 && seen.insert(cur) {
            let dir = decoder.read_directory(IfdPointer(cur))?;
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

    pub(crate) fn prepare_chunk_params(
        &self,
        chunk_index: u32,
        is_tile: bool,
    ) -> CoreResult<(u32, u32, u16, u64, bool)> {
        let width = self.info.width;
        let bps = self.info.bits_per_sample_scalar();
        let spp = self.info.samples_per_pixel;
        let planar = self.info.planar_config;
        let photometric = self.info.photometric.unwrap_or(0);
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
        Ok((chunk_w, chunk_h, spp_chunk, expected, packed_ycbcr))
    }

    /// Decode caller-supplied compressed bytes for `strile` (`TIFFReadFromUserBuffer`).
    pub fn decode_from_user_buffer(
        &mut self,
        strile: u32,
        raw_in: &[u8],
        out: &mut [u8],
    ) -> CoreResult<usize> {
        let is_tile = self.info.is_tiled;
        let (chunk_w, chunk_h, spp_chunk, expected, packed_ycbcr) =
            self.prepare_chunk_params(strile, is_tile)?;
        self.check_alloc(expected)?;
        let expected_usize = usize::try_from(expected)
            .map_err(|_| TiffCoreError::LimitsExceeded("chunk too large".to_string()))?;
        if expected_usize == 0 || expected_usize > out.len() {
            return Err(TiffCoreError::InvalidArgument(
                "output buffer too small".to_string(),
            ));
        }
        let decoded = self.decode_raw_chunk_bytes(
            raw_in.to_vec(),
            strile,
            chunk_w,
            chunk_h,
            spp_chunk,
            expected_usize,
            packed_ycbcr,
            ChunkMode::Encoded,
        )?;
        let copy_len = decoded.len().min(expected_usize);
        out[..copy_len].copy_from_slice(&decoded[..copy_len]);
        Ok(copy_len)
    }

    /// Decoded chunk bytes reusing `out_buf`'s capacity across multiple chunks.
    pub(crate) fn decode_encoded_chunk_into(
        &mut self,
        chunk_index: u32,
        is_tile: bool,
        mode: ChunkMode,
        out_buf: &mut Vec<u8>,
    ) -> CoreResult<()> {
        let (_cw, _ch, _spp_c, expected, packed_ycbcr) =
            self.prepare_chunk_params(chunk_index, is_tile)?;
        let expected_usize = usize::try_from(expected)
            .map_err(|_| TiffCoreError::LimitsExceeded("chunk too large".to_string()))?;
        if !packed_ycbcr && self.info.fill_order == 1 && matches!(self.info.compression, 5 | 8 | 32946 | 50000) {
            out_buf.resize(expected_usize, 0);
            if self.try_read_chunk_into(chunk_index, is_tile, &mut out_buf[..expected_usize])?.is_some() {
                return Ok(());
            }
        }
        *out_buf = self.decode_encoded_chunk(chunk_index, is_tile, mode)?;
        Ok(())
    }

    /// Decoded chunk bytes by chunk index (encoded or RGBA-sample mode).
    pub(crate) fn decode_encoded_chunk(
        &mut self,
        chunk_index: u32,
        is_tile: bool,
        mode: ChunkMode,
    ) -> CoreResult<Vec<u8>> {
        let (chunk_w, chunk_h, spp_chunk, expected, packed_ycbcr) =
            self.prepare_chunk_params(chunk_index, is_tile)?;
        self.check_alloc(expected)?;
        let expected_usize = usize::try_from(expected)
            .map_err(|_| TiffCoreError::LimitsExceeded("chunk too large".to_string()))?;
        let raw = self.read_raw_chunk_vec(chunk_index, is_tile)?;
        self.decode_raw_chunk_bytes(
            raw,
            chunk_index,
            chunk_w,
            chunk_h,
            spp_chunk,
            expected_usize,
            packed_ycbcr,
            mode,
        )
    }

    /// Resolve worker thread count from `OpenOptions` + `LIBTIFF_RS_THREADS`.
    pub(crate) fn effective_threads(&self) -> usize {
        self.options.effective_threads()
    }

    /// Snapshot immutable per-directory decode metadata for worker threads.
    pub(crate) fn chunk_decode_spec(&self) -> ChunkDecodeSpec<'_> {
        let group3_options = self
            .values
            .get(&T_GROUP3OPTIONS)
            .map(|v| tag_value_from_ifd(v).as_u32().unwrap_or(0))
            .unwrap_or(0);
        let jpeg_tables = if self.info.compression == 7 {
            self.jpeg_tables_bytes()
        } else {
            None
        };
        let luma = match self.get_field(529) {
            Some(TagValue::F32Slice(v)) if v.len() >= 3 => [v[0], v[1], v[2]],
            Some(TagValue::F64Slice(v)) if v.len() >= 3 => {
                [v[0] as f32, v[1] as f32, v[2] as f32]
            }
            _ => [0.299, 0.587, 0.114],
        };
        ChunkDecodeSpec {
            info: &self.info,
            big_endian_file: self.big_endian_file,
            codec_opts: self.codec_opts,
            upsampled: self.geometry.upsampled,
            group3_options,
            jpeg_tables,
            luma,
            strips_per_plane: self.strips_per_plane(),
            tiff_limits: build_tiff_limits(&self.options),
            max_single_mem_alloc: self.options.max_single_mem_alloc,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn decode_raw_chunk_bytes(
        &mut self,
        raw: Vec<u8>,
        chunk_index: u32,
        chunk_w: u32,
        chunk_h: u32,
        spp_chunk: u16,
        expected_usize: usize,
        packed_ycbcr: bool,
        mode: ChunkMode,
    ) -> CoreResult<Vec<u8>> {
        let group3_options = self
            .values
            .get(&T_GROUP3OPTIONS)
            .map(|v| tag_value_from_ifd(v).as_u32().unwrap_or(0))
            .unwrap_or(0);
        let jpeg_tables = if self.info.compression == 7 {
            self.jpeg_tables_bytes()
        } else {
            None
        };
        let luma = match self.get_field(529) {
            Some(TagValue::F32Slice(v)) if v.len() >= 3 => [v[0], v[1], v[2]],
            Some(TagValue::F64Slice(v)) if v.len() >= 3 => {
                [v[0] as f32, v[1] as f32, v[2] as f32]
            }
            _ => [0.299, 0.587, 0.114],
        };
        let strips_per_plane = self.strips_per_plane();
        let spec = ChunkDecodeSpec {
            info: &self.info,
            big_endian_file: self.big_endian_file,
            codec_opts: self.codec_opts,
            upsampled: self.geometry.upsampled,
            group3_options,
            jpeg_tables,
            luma,
            strips_per_plane,
            tiff_limits: build_tiff_limits(&self.options),
            max_single_mem_alloc: self.options.max_single_mem_alloc,
        };
        decode_chunk_with_spec(
            &spec,
            &mut self.scratch_zlib.0,
            raw,
            chunk_index,
            chunk_w,
            chunk_h,
            spp_chunk,
            expected_usize,
            packed_ycbcr,
            mode,
        )
    }

    fn jpeg_tables_bytes(&self) -> Option<Vec<u8>> {
        let value = self.values.get(&T_JPEGTABLES)?;
        value.clone().into_u8_vec().ok().filter(|v| v.len() >= 2)
    }
}

/// Immutable per-directory decoder configuration safe to share across scoped
/// worker threads while decoding chunks in parallel.
pub(crate) struct ChunkDecodeSpec<'a> {
    pub info: &'a DirectoryInfo,
    pub big_endian_file: bool,
    pub codec_opts: EncodeCodecOptions,
    pub upsampled: bool,
    pub group3_options: u32,
    pub jpeg_tables: Option<Vec<u8>>,
    pub luma: [f32; 3],
    pub strips_per_plane: u32,
    pub tiff_limits: tiff::decoder::Limits,
    pub max_single_mem_alloc: usize,
}

fn spec_sample_format(spec: &ChunkDecodeSpec<'_>, chunk_index: u32) -> u16 {
    if spec.info.planar_config == 2 {
        let spp_plane = spec.strips_per_plane;
        let plane = if spp_plane == 0 { 0 } else { chunk_index / spp_plane };
        spec.info.sample_format_at(plane as usize)
    } else {
        spec.info.sample_format_scalar()
    }
}

fn spec_synthetic_decode(
    spec: &ChunkDecodeSpec<'_>,
    raw: &[u8],
    width: u32,
    height: u32,
    spp: u16,
    bps: u16,
    compression: u16,
    predictor: u16,
    expected: usize,
    sample_format: u16,
) -> CoreResult<Vec<u8>> {
    let file = build_synthetic_tiff(SyntheticParams {
        width,
        height,
        spp,
        bps,
        compression,
        predictor,
        sample_format,
        is_tile: spec.info.is_tiled,
        jpeg_tables: spec.jpeg_tables.as_deref(),
        raw,
    });
    let mut synth = Decoder::new(Cursor::new(file))?.with_limits(spec.tiff_limits.clone());
    let row = row_bytes(width, spp, bps);
    let buf_len = row
        .checked_mul(height as usize)
        .ok_or(TiffCoreError::LimitsExceeded("synthetic decode size overflow".to_string()))?;
    if spec.max_single_mem_alloc > 0 && buf_len > spec.max_single_mem_alloc {
        return Err(TiffCoreError::LimitsExceeded(format!(
            "allocation of {buf_len} bytes exceeds max_single_mem_alloc {}",
            spec.max_single_mem_alloc
        )));
    }
    let mut buf = vec![0u8; buf_len];
    synth.read_chunk_bytes(0, &mut buf)?;
    buf.resize(expected, 0);
    buf.truncate(expected);
    Ok(buf)
}

fn spec_decode_webp(
    spec: &ChunkDecodeSpec<'_>,
    raw: &[u8],
    chunk_w: u32,
    chunk_h: u32,
    spp_chunk: u16,
    bps: u16,
    expected: usize,
) -> CoreResult<Vec<u8>> {
    let sf = spec.info.sample_format_scalar();
    match spec_synthetic_decode(spec, raw, chunk_w, chunk_h, spp_chunk, bps, 50001, 1, expected, sf) {
        Ok(buf) => Ok(buf),
        Err(e) => {
            if spp_chunk != 4 {
                return Err(e);
            }
            let expected3 = full_chunk_size(chunk_w, chunk_h, 3, bps) as usize;
            let rgb = spec_synthetic_decode(spec, raw, chunk_w, chunk_h, 3, bps, 50001, 1, expected3, sf)?;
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

fn spec_decode_raw_jpeg_ycbcr(
    spec: &ChunkDecodeSpec<'_>,
    raw: &[u8],
    width: u32,
    height: u32,
    hs: u16,
    vs: u16,
) -> Option<Vec<u8>> {
    let merged;
    let slice: &[u8] = if let Some(ref tables) = spec.jpeg_tables {
        if tables.len() >= 4 && tables.ends_with(&[0xff, 0xd9]) && raw.starts_with(&[0xff, 0xd8]) {
            let mut buf = Vec::with_capacity(tables.len() + raw.len());
            buf.extend_from_slice(&tables[..tables.len() - 2]);
            buf.extend_from_slice(&raw[2..]);
            merged = buf;
            &merged
        } else {
            raw
        }
    } else {
        raw
    };
    let cursor = zune_jpeg::zune_core::bytestream::ZCursor::new(slice);
    let mut decoder = zune_jpeg::JpegDecoder::new(cursor);
    let opts = decoder
        .options()
        .set_max_width(width as usize)
        .set_max_height(height as usize);
    decoder.set_options(opts);
    decoder
        .decode_raw_ycbcr_tiff_packed(width as usize, height as usize, hs as usize, vs as usize)
        .ok()
}

#[allow(clippy::too_many_arguments)]
fn spec_decode_via_image_tiff(
    spec: &ChunkDecodeSpec<'_>,
    zlib: &mut flate2::Decompress,
    mut raw: Vec<u8>,
    chunk_index: u32,
    chunk_w: u32,
    chunk_h: u32,
    spp_chunk: u16,
    expected: usize,
    packed_ycbcr: bool,
    mode: ChunkMode,
    compression: u16,
) -> CoreResult<Vec<u8>> {
    let fill_order = spec.info.fill_order;
    let bps = spec.info.bits_per_sample_scalar();
    let hs = spec.info.ycbcr_subsampling[0];
    let vs = spec.info.ycbcr_subsampling[1];
    let predictor = effective_predictor(spec.info.compression, spec.info.predictor);

    let upsampled_jpeg_ycbcr = compression == 7
        && spec.info.photometric == Some(6)
        && spec.info.planar_config == 1
        && spp_chunk == 3
        && spec.upsampled;
    if (packed_ycbcr && compression == 7) || upsampled_jpeg_ycbcr {
        if packed_ycbcr && compression == 7 && mode == ChunkMode::Encoded && bps == 8 {
            if let Some(packed) = spec_decode_raw_jpeg_ycbcr(spec, &raw, chunk_w, chunk_h, hs, vs) {
                return Ok(packed);
            }
        }
        let full_expected = full_chunk_size(chunk_w, chunk_h, spp_chunk, bps);
        let mut full = spec_synthetic_decode(
            spec,
            &raw,
            chunk_w,
            chunk_h,
            spp_chunk,
            bps,
            compression,
            1,
            full_expected as usize,
            spec.info.sample_format_scalar(),
        )?;
        if mode == ChunkMode::RgbaSamples {
            return Ok(full);
        }
        if upsampled_jpeg_ycbcr && bps == 8 {
            let rbw = spec
                .info
                .reference_black_white
                .unwrap_or([0.0, 255.0, 128.0, 255.0, 128.0, 255.0]);
            crate::rgba::ycbcr_to_rgb_in_place(&mut full, rbw, spec.luma);
            return Ok(full);
        }
        return Ok(repack_ycbcr(&full, chunk_w, chunk_h, hs, vs));
    }
    if packed_ycbcr {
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
        return spec_synthetic_decode(
            spec,
            &raw,
            synth_w,
            blocks_ver,
            1,
            bps,
            compression,
            1,
            expected,
            spec.info.sample_format_scalar(),
        );
    }

    if fill_order == 2 && !matches!(compression, 7 | 34661) {
        reverse_bits_bytes(&mut raw);
    }
    let sample_format = spec_sample_format(spec, chunk_index);
    if compression == 5 {
        let lsb = raw.len() >= 2 && raw[0] == 0 && raw[1] & 0x1 != 0;
        let mut buf = decode_lzw(&raw, expected, lsb)?;
        postprocess_encoded(&mut buf, chunk_w, spp_chunk, chunk_h, bps, predictor, sample_format, spec.big_endian_file)?;
        return Ok(buf);
    }
    if compression == 50001 {
        return spec_decode_webp(spec, &raw, chunk_w, chunk_h, spp_chunk, bps, expected);
    }
    if matches!(compression, 8 | 32946 | 50000)
        && (bps == 1 || bps == 2 || bps == 4 || bps % 8 == 0)
    {
        let mut buf = vec![0u8; expected];
        if compression == 50000 {
            decode_zstd_into(&raw, &mut buf)?;
        } else {
            decode_deflate_into(zlib, &raw, &mut buf)?;
        }
        postprocess_encoded(&mut buf, chunk_w, spp_chunk, chunk_h, bps, predictor, sample_format, spec.big_endian_file)?;
        return Ok(buf);
    }
    let mut buf = spec_synthetic_decode(
        spec,
        &raw,
        chunk_w,
        chunk_h,
        spp_chunk,
        bps,
        compression,
        1,
        expected,
        sample_format,
    )?;
    postprocess_encoded(&mut buf, chunk_w, spp_chunk, chunk_h, bps, predictor, sample_format, spec.big_endian_file)?;
    Ok(buf)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn decode_chunk_with_spec(
    spec: &ChunkDecodeSpec<'_>,
    zlib: &mut flate2::Decompress,
    mut raw: Vec<u8>,
    chunk_index: u32,
    chunk_w: u32,
    chunk_h: u32,
    spp_chunk: u16,
    expected_usize: usize,
    packed_ycbcr: bool,
    mode: ChunkMode,
) -> CoreResult<Vec<u8>> {
    let bps = spec.info.bits_per_sample_scalar();
    let compression = spec.info.compression;
    let fill_order = spec.info.fill_order;

    match compression {
        1 => {
            if fill_order == 2 {
                reverse_bits_bytes(&mut raw);
            }
            raw.resize(expected_usize, 0);
            if !packed_ycbcr {
                swap_to_host(&mut raw, bps, spec.big_endian_file);
            }
            Ok(raw)
        }
        32773 | 2 | 3 | 32771 => {
            if fill_order == 2 {
                reverse_bits_bytes(&mut raw);
            }
            let mut decoded = vec![0u8; expected_usize];
            match compression {
                32773 => {
                    unpack_packbits(&raw, &mut decoded);
                    if !packed_ycbcr {
                        swap_to_host(&mut decoded, bps, spec.big_endian_file);
                    }
                }
                2 | 3 | 32771 => {
                    let options_bits = spec.group3_options;
                    if compression == 3 && options_bits & 0x1 != 0 {
                        if chunk_w == 0 || chunk_h == 0 {
                            return Err(TiffCoreError::InvalidArgument(
                                "fax chunk dimensions are zero".to_string(),
                            ));
                        }
                        let byte_align = options_bits & 0x4 != 0;
                        return crate::codecs_ext::decode_fax3_2d(
                            &raw,
                            chunk_w * u32::from(spp_chunk),
                            chunk_h,
                            byte_align,
                        );
                    }
                    if chunk_w == 0 || chunk_h == 0 {
                        return Err(TiffCoreError::InvalidArgument(
                            "fax chunk dimensions are zero".to_string(),
                        ));
                    }
                    let expect_eol = compression == 3;
                    let word_align = compression == 32771;
                    let byte_align = compression == 2 || word_align;
                    decode_modified_huffman(
                        &raw,
                        chunk_w * u32::from(spp_chunk),
                        chunk_h,
                        expect_eol,
                        byte_align,
                        word_align,
                        &mut decoded,
                    )?;
                    return Ok(decoded);
                }
                _ => unreachable!(),
            }
            Ok(decoded)
        }
        32766 => {
            if fill_order == 2 {
                reverse_bits_bytes(&mut raw);
            }
            crate::codecs_more::decode_next(&raw, chunk_w, chunk_h, bps)
        }
        32809 => {
            if fill_order == 2 {
                reverse_bits_bytes(&mut raw);
            }
            crate::codecs_ext::decode_thunderscan(
                &raw,
                chunk_w.saturating_mul(u32::from(spp_chunk.max(1))),
                chunk_h,
            )
        }
        32909 => {
            if fill_order == 2 {
                reverse_bits_bytes(&mut raw);
            }
            let (eff_bps, eff_sf) = match spec.codec_opts.pixarlog_datafmt {
                0 => (8, 1),
                4 => (16, 1),
                5 => (32, 3),
                _ => (bps, spec.info.sample_format_scalar()),
            };
            let mut buf = crate::codecs_more::decode_pixarlog(
                &raw,
                chunk_w,
                chunk_h,
                spp_chunk,
                eff_bps,
                eff_sf,
                spec.big_endian_file,
            )?;
            let predictor = effective_predictor(compression, spec.info.predictor);
            if predictor != 1 {
                postprocess_encoded(&mut buf, chunk_w, spp_chunk, chunk_h, eff_bps, predictor, eff_sf, false)?;
            }
            Ok(buf)
        }
        34661 => crate::codecs_jbig::decode_jbig(
            &raw,
            chunk_w.saturating_mul(u32::from(spp_chunk.max(1))),
            chunk_h,
            fill_order,
        ),
        34676 | 34677 => {
            if fill_order == 2 {
                reverse_bits_bytes(&mut raw);
            }
            let decoded16 = if compression == 34677 {
                crate::codecs_ext::decode_logluv24(&raw, chunk_w, chunk_h)?
            } else {
                crate::codecs_ext::decode_logluv32(&raw, chunk_w, chunk_h, spp_chunk)?
            };
            crate::codecs_ext::convert_logluv_decoded(decoded16, spp_chunk, spec.codec_opts.sgilog_datafmt)
        }
        34887 => {
            if fill_order == 2 {
                reverse_bits_bytes(&mut raw);
            }
            crate::codecs_more::decode_lerc(
                &raw,
                chunk_w,
                chunk_h,
                spp_chunk,
                spec.info.lerc_params[1],
                expected_usize,
            )
        }
        34925 => {
            if fill_order == 2 {
                reverse_bits_bytes(&mut raw);
            }
            let mut buf = crate::codecs_more::decode_lzma(&raw, expected_usize)?;
            let sample_format = spec_sample_format(spec, chunk_index);
            let predictor = effective_predictor(compression, spec.info.predictor);
            postprocess_encoded(&mut buf, chunk_w, spp_chunk, chunk_h, bps, predictor, sample_format, spec.big_endian_file)?;
            Ok(buf)
        }
        4 | 5 | 7 | 8 | 32946 | 50000 | 50001 => spec_decode_via_image_tiff(
            spec,
            zlib,
            raw,
            chunk_index,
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

impl<R: Read + Write + Seek> TiffDocument<R> {
    /// Open a document in sequential write mode (`"w"`, `"wb"`, `"wl"`, `"w8"`).
    pub fn open_write(writer: R, mode: &str) -> CoreResult<Self> {
        Self::open_write_with_options(writer, mode, OpenOptions::default())
    }

    /// Open a document in sequential write mode with custom options.
    pub fn open_write_with_options(
        mut writer: R,
        mode: &str,
        options: OpenOptions,
    ) -> CoreResult<Self> {
        let parsed = WriteOpenMode::parse(mode);
        let write_state = TiffWriteState::new(&mut writer, parsed)?;
        let mut doc = TiffDocument {
            io: IoBackend::Write(writer),
            write_state: Some(write_state),
            options,
            registry: FieldRegistry::standard(),
            info: empty_info(0),
            geometry: ImageGeometry::default(),
            tag_map: IfdTagMap::new(),
            values: BTreeMap::new(),
            main_index: 0,
            first_offset: 0,
            main_offsets: None,
            mode: DirMode::Main,
            decoder_matches: false,
            cumulated_alloc: 0,
            scanline_cache: None,
            big_endian_file: parsed.big_endian,
            bigtiff_file: parsed.bigtiff,
            jpeg_color_mode: 0,
            codec_opts: EncodeCodecOptions::default(),
            custom_tags: HashSet::new(),
            active_custom_fields: Vec::new(),
            has_chain_cycle: false,
            custom_chain_seen: HashSet::new(),
            custom_loop_sources: HashSet::new(),
            cached_file_len: None,
            scratch_raw: Vec::new(),
            scratch_zlib: ReusableZlib(flate2::Decompress::new(true)),
        };
        doc.check_alloc(256)?;
        doc.sync_write_snapshot();
        Ok(doc)
    }

    /// Open a document in append mode (`"a"`, `"ab"`, `"al"`, `"a8"`).
    /// Existing files keep prior directories; empty files receive a fresh header.
    pub fn open_append_with_options(
        mut writer: R,
        mode: &str,
        options: OpenOptions,
    ) -> CoreResult<Self> {
        let len = writer.seek(SeekFrom::End(0))?;
        if len == 0 {
            return Self::open_write_with_options(writer, mode, options);
        }
        let chain = scan_ifd_chain(&mut writer)?;
        let write_state = TiffWriteState::from_scanned(&chain, true);
        let dir_idx = write_state.dir_index;
        let mut doc = TiffDocument {
            io: IoBackend::Write(writer),
            write_state: Some(write_state),
            options,
            registry: FieldRegistry::standard(),
            info: empty_info(0),
            geometry: ImageGeometry::default(),
            tag_map: IfdTagMap::new(),
            values: BTreeMap::new(),
            main_index: dir_idx,
            first_offset: chain.entries.first().map(|e| e.1).unwrap_or(0),
            main_offsets: None,
            mode: DirMode::Main,
            decoder_matches: false,
            cumulated_alloc: 0,
            scanline_cache: None,
            big_endian_file: chain.mode.big_endian,
            bigtiff_file: chain.mode.bigtiff,
            jpeg_color_mode: 0,
            codec_opts: EncodeCodecOptions::default(),
            custom_tags: HashSet::new(),
            active_custom_fields: Vec::new(),
            has_chain_cycle: false,
            custom_chain_seen: HashSet::new(),
            custom_loop_sources: HashSet::new(),
            cached_file_len: None,
            scratch_raw: Vec::new(),
            scratch_zlib: ReusableZlib(flate2::Decompress::new(true)),
        };
        doc.check_alloc(256)?;
        doc.sync_write_snapshot();
        Ok(doc)
    }

    /// Open an existing TIFF for read + update (`"r+"`).
    pub fn open_update_with_options(
        mut rw: R,
        mode: &str,
        options: OpenOptions,
    ) -> CoreResult<Self> {
        let len = rw.seek(SeekFrom::End(0))?;
        if len == 0 {
            return Self::open_write_with_options(rw, mode, options);
        }
        let chain = scan_ifd_chain(&mut rw)?;
        let write_state = TiffWriteState::from_scanned(&chain, false);
        let mut doc = TiffDocument {
            io: IoBackend::Write(rw),
            write_state: Some(write_state),
            options,
            registry: FieldRegistry::standard(),
            info: empty_info(0),
            geometry: ImageGeometry::default(),
            tag_map: IfdTagMap::new(),
            values: BTreeMap::new(),
            main_index: 0,
            first_offset: chain.entries.first().map(|e| e.1).unwrap_or(0),
            main_offsets: None,
            mode: DirMode::Main,
            decoder_matches: false,
            cumulated_alloc: 0,
            scanline_cache: None,
            big_endian_file: chain.mode.big_endian,
            bigtiff_file: chain.mode.bigtiff,
            jpeg_color_mode: 0,
            codec_opts: EncodeCodecOptions::default(),
            custom_tags: HashSet::new(),
            active_custom_fields: Vec::new(),
            has_chain_cycle: false,
            custom_chain_seen: HashSet::new(),
            custom_loop_sources: HashSet::new(),
            cached_file_len: None,
            scratch_raw: Vec::new(),
            scratch_zlib: ReusableZlib(flate2::Decompress::new(true)),
        };
        doc.check_alloc(256)?;
        if !chain.entries.is_empty() && !mode.contains('h') {
            doc.switch_write_dir(0)?;
        }
        Ok(doc)
    }

    fn require_write_state_mut(&mut self, module: &str) -> CoreResult<&mut TiffWriteState> {
        self.write_state.as_mut().ok_or_else(|| {
            TiffCoreError::InvalidArgument(format!("{module}: file not opened for writing"))
        })
    }

    /// Set a field value in the current directory (`TIFFSetField`).
    pub fn set_field(&mut self, tag: u32, value: TagValue) -> CoreResult<()> {
        if (65537..=65599).contains(&tag) {
            self.apply_pseudo_tag(tag, &value);
            return Ok(());
        }
        let _ = self.require_write_state_mut("TIFFSetField")?;
        if tag == T_LERCPARAMS {
            if let Some(vals) = value.as_u64_slice() {
                if !vals.is_empty() {
                    self.codec_opts.lerc_version = vals[0] as u32;
                }
                if vals.len() >= 2 {
                    self.codec_opts.lerc_add_comp = vals[1] as u32;
                }
            }
        }
        if !self.bigtiff_file {
            let field_opt = self
                .registry
                .field_with_tag(tag)
                .copied()
                .or_else(|| crate::fields::field_with_tag(tag).copied());
            if let Some(field) = field_opt {
                if matches!(field.field_type, TiffDataType::Long8 | TiffDataType::Ifd8) {
                    if let Some(vals) = value.as_u64_slice() {
                        if vals.iter().any(|&v| v > u64::from(u32::MAX)) {
                            return Err(TiffCoreError::InvalidArgument(format!(
                                "tag {tag}: 64-bit value out of range for ClassicTIFF"
                            )));
                        }
                    }
                } else if field.field_type == TiffDataType::Slong8 {
                    let bad = match &value {
                        TagValue::I64(v) => *v < i64::from(i32::MIN) || *v > i64::from(i32::MAX),
                        TagValue::U64Slice(xs) => xs
                            .iter()
                            .map(|&v| v as i64)
                            .any(|v| v < i64::from(i32::MIN) || v > i64::from(i32::MAX)),
                        _ => false,
                    };
                    if bad {
                        return Err(TiffCoreError::InvalidArgument(format!(
                            "tag {tag}: signed 64-bit value out of range for ClassicTIFF"
                        )));
                    }
                }
            }
        }
        let state = self.require_write_state_mut("TIFFSetField")?;
        state.tags.insert(tag, value);
        state.dirty = true;
        self.sync_write_snapshot();
        Ok(())
    }

    /// Remove a field from the current directory (`TIFFUnsetField`).
    pub fn unset_field(&mut self, tag: u32) -> CoreResult<()> {
        let state = self.require_write_state_mut("TIFFUnsetField")?;
        state.tags.remove(&tag);
        state.dirty = true;
        self.sync_write_snapshot();
        Ok(())
    }

    /// Apply codec pseudo-tag options (65537..=65599) in either read or write mode.
    fn apply_pseudo_tag(&mut self, tag: u32, value: &TagValue) {
        match tag {
            65537 => {
                let q = value.as_i64().unwrap_or(75) as i32;
                self.codec_opts.jpeg_quality = q;
                if let Some(s) = self.write_state.as_mut() {
                    s.jpeg_quality = q;
                }
            }
            65538 => self.set_jpeg_color_mode(value.as_i64().unwrap_or(0) as i32),
            65548 => {
                let q = value.as_i64().unwrap_or(6) as i32;
                self.codec_opts.zip_quality = q;
                if let Some(s) = self.write_state.as_mut() {
                    s.zip_quality = q;
                }
            }
            65549 => {
                let datafmt = value.as_i64().unwrap_or(-1) as i32;
                self.codec_opts.pixarlog_datafmt = datafmt;
                if self.info.compression == 32909 {
                    let eff = match datafmt {
                        0 | 1 => Some((8u16, 1u16)),
                        2 | 4 => Some((16u16, 1u16)),
                        3 => Some((16u16, 2u16)),
                        5 => Some((32u16, 3u16)),
                        _ => None,
                    };
                    if let Some((eff_bps, eff_sf)) = eff {
                        self.apply_effective_sample_format(eff_bps, eff_sf);
                    }
                }
            }
            65550 => self.codec_opts.pixarlog_quality = value.as_i64().unwrap_or(6) as i32,
            65560 => {
                let datafmt = value.as_i64().unwrap_or(1) as i32;
                self.codec_opts.sgilog_datafmt = datafmt;
                if matches!(self.info.compression, 34676 | 34677) {
                    let (eff_bps, eff_sf) = match datafmt {
                        0 => (32u16, 3u16),
                        3 => (8u16, 1u16),
                        _ => (16u16, 2u16),
                    };
                    self.apply_effective_sample_format(eff_bps, eff_sf);
                }
            }
            65562 => self.codec_opts.lzma_preset = value.as_i64().unwrap_or(6) as i32,
            65564 => self.codec_opts.zstd_level = value.as_i64().unwrap_or(3) as i32,
            65565 => {
                self.codec_opts.lerc_version = value.as_u32().unwrap_or(4);
                self.sync_lerc_params_tag();
            }
            65566 => {
                self.codec_opts.lerc_add_comp = value.as_u32().unwrap_or(0);
                self.sync_lerc_params_tag();
            }
            65567 => {
                if let Some(v) = value.as_f64() {
                    self.codec_opts.lerc_max_z_error = v;
                }
            }
            _ => {}
        }
    }

    fn sync_lerc_params_tag(&mut self) {
        if let Some(state) = self.write_state.as_mut() {
            state.tags.insert(
                T_LERCPARAMS,
                TagValue::U32Slice(vec![
                    self.codec_opts.lerc_version,
                    self.codec_opts.lerc_add_comp,
                ]),
            );
            state.dirty = true;
            self.sync_write_snapshot();
        }
    }

    /// Set the active compression scheme (`TIFFSetCompressionScheme`).
    pub fn set_compression_scheme(&mut self, scheme: u16) -> CoreResult<()> {
        match scheme {
            1 | 2 | 3 | 4 | 5 | 7 | 8 | 32766 | 32771 | 32773 | 32809 | 32909 | 32946 | 34661
            | 34676 | 34677 | 34887 | 34925 | 50000 | 50001 => {
                self.set_field(259, TagValue::U16(scheme))
            }
            other => Err(TiffCoreError::UnsupportedCompression(other)),
        }
    }

    /// Prepare strip/tile offset & byte-count arrays (`TIFFSetupStrips`).
    pub fn setup_strips(&mut self) -> CoreResult<()> {
        if !self.is_write_mode() {
            return Err(TiffCoreError::InvalidArgument(
                "TIFFSetupStrips: file not opened for writing".to_string(),
            ));
        }
        let n = if self.info.is_tiled {
            self.geometry.number_of_tiles() as usize
        } else {
            self.geometry.number_of_strips() as usize
        }
        .max(1);
        let state = self.require_write_state_mut("TIFFSetupStrips")?;
        if !state.striles_ready || state.strile_offsets.len() != n {
            state.strile_offsets.resize(n, 0);
            state.strile_counts.resize(n, 0);
            state.striles_ready = true;
        }
        self.sync_write_snapshot();
        Ok(())
    }

    /// Validate required geometry tags before writing pixels (`TIFFWriteCheck`).
    pub fn write_check(&mut self, tiles: i32, module: &str) -> CoreResult<()> {
        if !self.is_write_mode() {
            return Err(TiffCoreError::InvalidArgument(format!(
                "{module}: file not opened for writing"
            )));
        }
        if self.info.width == 0 {
            return Err(TiffCoreError::InvalidGeometry(
                "Must set \"ImageWidth\" before writing data",
            ));
        }
        if self.info.height == 0 {
            return Err(TiffCoreError::InvalidGeometry(
                "Must set \"ImageLength\" before writing data",
            ));
        }
        if tiles != 0 && !self.info.is_tiled {
            return Err(TiffCoreError::InvalidArgument(
                "Must set \"TileWidth\" and \"TileLength\" before writing tiles".to_string(),
            ));
        }
        if self.info.is_tiled && (self.info.tile_width == 0 || self.info.tile_length == 0) {
            return Err(TiffCoreError::InvalidGeometry(
                "TileWidth and TileLength must be non-zero",
            ));
        }
        if tiles == 0 && self.info.is_tiled {
            return Err(TiffCoreError::InvalidArgument(
                "Can not write scanlines to a tiled image".to_string(),
            ));
        }
        if self.info.samples_per_pixel == 0 {
            return Err(TiffCoreError::InvalidGeometry("SamplesPerPixel is zero"));
        }
        self.setup_strips()
    }

    fn flush_pending_scanline_strip(&mut self) -> CoreResult<()> {
        let Some(state) = self.write_state.as_ref() else {
            return Ok(());
        };
        let Some(strip) = state.cur_strip_idx else {
            return Ok(());
        };
        let rows_written = state.cur_strip_rows_written;
        if rows_written == 0 {
            let state_mut = self.write_state.as_mut().unwrap();
            state_mut.cur_strip_idx = None;
            state_mut.cur_strip_data.clear();
            return Ok(());
        }
        let scanline = usize::try_from(self.geometry.scanline_size_64())
            .map_err(|_| TiffCoreError::InvalidGeometry("scanline size overflow"))?;
        let spp_chunk = if self.info.planar_config == 2 {
            1
        } else {
            self.info.samples_per_pixel
        };
        let data_len = rows_written as usize * scanline;
        let state_mut = self.write_state.as_mut().unwrap();
        let mut plain =
            state_mut.cur_strip_data[..data_len.min(state_mut.cur_strip_data.len())].to_vec();
        if plain.len() < data_len {
            plain.resize(data_len, 0);
        }
        let big_endian = state_mut.mode.big_endian;
        let mut opts = self.codec_opts;
        opts.zip_quality = state_mut.zip_quality;
        opts.jpeg_quality = state_mut.jpeg_quality;
        opts.jpeg_color_mode = self.jpeg_color_mode;
        state_mut.cur_strip_idx = None;
        state_mut.cur_strip_data.clear();
        state_mut.cur_strip_rows_written = 0;

        let encoded = encode_chunk(
            &plain,
            self.info.width,
            rows_written,
            spp_chunk,
            &self.info,
            big_endian,
            &opts,
        )?;
        self.commit_written_chunk(strip, &encoded, false)?;
        Ok(())
    }

    fn commit_written_chunk(
        &mut self,
        index: u32,
        encoded: &[u8],
        allow_eof_append: bool,
    ) -> CoreResult<()> {
        let IoBackend::Write(ref mut writer) = self.io else {
            return Err(TiffCoreError::InvalidArgument(
                "file not opened for writing".to_string(),
            ));
        };
        let state = self.write_state.as_mut().unwrap();
        let idx = index as usize;
        let can_append = allow_eof_append
            && idx < state.strile_counts.len()
            && state.strile_counts[idx] > 0
            && state.strile_offsets[idx] + state.strile_counts[idx] == state.append_pos;
        if can_append {
            let (_off, add_cnt) = write_chunk_at(writer, state, encoded)?;
            state.strile_counts[idx] = state.strile_counts[idx].saturating_add(add_cnt);
        } else {
            let (off, cnt) = write_chunk_at(writer, state, encoded)?;
            if state.strile_offsets.len() <= idx {
                state.strile_offsets.resize(idx + 1, 0);
                state.strile_counts.resize(idx + 1, 0);
            }
            state.strile_offsets[idx] = off;
            state.strile_counts[idx] = cnt;
        }
        state.striles_ready = true;
        state.dirty = true;
        self.sync_write_snapshot();
        Ok(())
    }

    /// Write one scanline (`TIFFWriteScanline`).
    pub fn write_scanline(&mut self, data: &[u8], row: u32, sample: u16) -> CoreResult<()> {
        self.write_check(0, "TIFFWriteScanline")?;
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
        let scanline = usize::try_from(self.geometry.scanline_size_64())
            .map_err(|_| TiffCoreError::InvalidGeometry("scanline size overflow"))?;
        if scanline == 0 {
            return Err(TiffCoreError::InvalidArgument(
                "Computed scanline size is zero".to_string(),
            ));
        }
        if data.len() < scanline {
            return Err(TiffCoreError::InsufficientBuffer {
                needed: scanline,
                provided: data.len(),
            });
        }
        let strips_per_plane = self.strips_per_plane().max(1);
        let in_plane = row / eff_rps;
        let strip = if self.info.planar_config == 2 {
            in_plane + u32::from(sample) * strips_per_plane
        } else {
            in_plane
        };
        let strip_rows = eff_rps.min(self.info.height.saturating_sub(in_plane * eff_rps));
        let need_switch = self
            .write_state
            .as_ref()
            .and_then(|s| s.cur_strip_idx)
            .is_some_and(|cur| cur != strip);
        if need_switch {
            self.flush_pending_scanline_strip()?;
        }
        let need_len = (strip_rows as usize)
            .checked_mul(scanline)
            .ok_or(TiffCoreError::InvalidGeometry("strip buffer overflow"))?;
        let state = self.write_state.as_mut().unwrap();
        if state.cur_strip_idx != Some(strip) {
            state.cur_strip_idx = Some(strip);
            state.cur_strip_data = vec![0u8; need_len];
            state.cur_strip_rows_written = 0;
        } else if state.cur_strip_data.len() != need_len {
            // Reallocate safely if tags resized the image or strip geometry mid-strip.
            state.cur_strip_data.resize(need_len, 0);
        }
        let within = (row - in_plane * eff_rps) as usize;
        let start = within
            .checked_mul(scanline)
            .ok_or(TiffCoreError::InvalidGeometry("scanline offset overflow"))?;
        let end = start
            .checked_add(scanline)
            .ok_or(TiffCoreError::InvalidGeometry("scanline end overflow"))?;
        if end > state.cur_strip_data.len() {
            return Err(TiffCoreError::InvalidGeometry(
                "scanline write exceeds strip buffer",
            ));
        }
        state.cur_strip_data[start..end].copy_from_slice(&data[..scanline]);
        state.cur_strip_rows_written = state.cur_strip_rows_written.max(within as u32 + 1);
        state.dirty = true;
        Ok(())
    }

    /// Encode and write one full or partial strip (`TIFFWriteEncodedStrip`).
    pub fn write_encoded_strip(&mut self, strip: u32, data: &[u8]) -> CoreResult<usize> {
        self.write_check(0, "TIFFWriteEncodedStrip")?;
        self.flush_pending_scanline_strip()?;
        if strip >= self.geometry.number_of_strips() {
            return Err(TiffCoreError::StripOutOfRange(strip));
        }
        let strip_rows = self.strip_rows_actual(strip)?;
        let spp_chunk = if self.info.planar_config == 2 {
            1
        } else {
            self.info.samples_per_pixel
        };
        let row_len = row_bytes(
            self.info.width,
            spp_chunk,
            self.info.bits_per_sample_scalar(),
        );
        let chunk_h = if row_len > 0 && data.len() < strip_rows as usize * row_len {
            ((data.len() / row_len) as u32).max(1)
        } else {
            strip_rows
        };
        let plain_len = (chunk_h as usize * row_len).min(data.len());
        let state = self.write_state.as_ref().unwrap();
        let mut opts = self.codec_opts;
        opts.zip_quality = state.zip_quality;
        opts.jpeg_quality = state.jpeg_quality;
        opts.jpeg_color_mode = self.jpeg_color_mode;
        let encoded = encode_chunk(
            &data[..plain_len],
            self.info.width,
            chunk_h,
            spp_chunk,
            &self.info,
            state.mode.big_endian,
            &opts,
        )?;
        self.commit_written_chunk(strip, &encoded, false)?;
        Ok(plain_len)
    }

    /// Write pre-compressed bytes verbatim to `strip` (`TIFFWriteRawStrip`).
    pub fn write_raw_strip(&mut self, strip: u32, data: &[u8]) -> CoreResult<usize> {
        self.write_check(0, "TIFFWriteRawStrip")?;
        self.flush_pending_scanline_strip()?;
        if strip >= self.geometry.number_of_strips() {
            return Err(TiffCoreError::StripOutOfRange(strip));
        }
        self.commit_written_chunk(strip, data, true)?;
        Ok(data.len())
    }

    /// Encode and write one tile (`TIFFWriteEncodedTile`).
    pub fn write_encoded_tile(&mut self, tile: u32, data: &[u8]) -> CoreResult<usize> {
        self.write_check(1, "TIFFWriteEncodedTile")?;
        if tile >= self.geometry.number_of_tiles() {
            return Err(TiffCoreError::TileOutOfRange(tile));
        }
        let tile_bytes = usize::try_from(self.geometry.tile_size_64())
            .map_err(|_| TiffCoreError::InvalidGeometry("tile size overflow"))?;
        let spp_chunk = if self.info.planar_config == 2 {
            1
        } else {
            self.info.samples_per_pixel
        };
        let plain = if data.len() >= tile_bytes {
            data[..tile_bytes].to_vec()
        } else {
            let mut padded = vec![0u8; tile_bytes];
            padded[..data.len()].copy_from_slice(data);
            padded
        };
        let state = self.write_state.as_ref().unwrap();
        let mut opts = self.codec_opts;
        opts.zip_quality = state.zip_quality;
        opts.jpeg_quality = state.jpeg_quality;
        opts.jpeg_color_mode = self.jpeg_color_mode;
        let encoded = encode_chunk(
            &plain,
            self.info.tile_width,
            self.info.tile_length,
            spp_chunk,
            &self.info,
            state.mode.big_endian,
            &opts,
        )?;
        self.commit_written_chunk(tile, &encoded, false)?;
        Ok(tile_bytes)
    }

    /// Write pre-compressed bytes verbatim to `tile` (`TIFFWriteRawTile`).
    pub fn write_raw_tile(&mut self, tile: u32, data: &[u8]) -> CoreResult<usize> {
        self.write_check(1, "TIFFWriteRawTile")?;
        if tile >= self.geometry.number_of_tiles() {
            return Err(TiffCoreError::TileOutOfRange(tile));
        }
        self.commit_written_chunk(tile, data, true)?;
        Ok(data.len())
    }

    /// Encode and write the tile covering `(x, y, z, sample)` (`TIFFWriteTile`).
    pub fn write_tile(
        &mut self,
        data: &[u8],
        x: u32,
        y: u32,
        z: u32,
        sample: u16,
    ) -> CoreResult<usize> {
        self.write_check(1, "TIFFWriteTile")?;
        if !self.geometry.check_tile(x, y, z, sample) {
            return Err(TiffCoreError::CoordinatesOutOfRange(format!(
                "tile coordinates ({x}, {y}, {z}, sample {sample}) out of range"
            )));
        }
        let tile = self.geometry.compute_tile(x, y, z, sample);
        self.write_encoded_tile(tile, data)
    }

    /// Flush buffered scanline data to disk (`TIFFFlushData`).
    pub fn flush_data(&mut self) -> CoreResult<()> {
        if !self.is_write_mode() {
            return Ok(());
        }
        self.flush_pending_scanline_strip()
    }

    /// Flush buffered data and underlying stream (`TIFFFlush`).
    pub fn flush(&mut self) -> CoreResult<()> {
        if !self.is_write_mode() {
            return Ok(());
        }
        if self.write_state.as_ref().is_some_and(|s| s.dirty) {
            self.write_dir_inner(false, true, true)?;
        } else {
            self.flush_data()?;
        }
        self.io.inner_mut().flush()?;
        Ok(())
    }

    fn check_write_ifd_alloc(
        &mut self,
        info: &DirectoryInfo,
        geometry: &ImageGeometry,
    ) -> CoreResult<()> {
        let Some(state) = &self.write_state else {
            return Ok(());
        };
        if state.loop_detected {
            return Err(TiffCoreError::InvalidValue("IFD chain contains a cycle"));
        }
        let (table_bytes, tag_payloads) = estimate_ifd_alloc_sizes(state, info, geometry);
        self.check_alloc(table_bytes)?;
        for sz in tag_payloads {
            if sz > 0 {
                self.check_alloc(sz)?;
            }
        }
        Ok(())
    }

    fn write_dir_inner(
        &mut self,
        advance_dir: bool,
        allow_in_place: bool,
        flush_pending: bool,
    ) -> CoreResult<()> {
        if flush_pending {
            self.flush_data()?;
        }
        if self.info.width > 0 && self.info.height > 0 {
            let _ = self.setup_strips();
        }
        let info = self.info.clone();
        let geometry = self.geometry.clone();
        self.check_write_ifd_alloc(&info, &geometry)?;
        let registry = self.registry.clone();
        let custom_fields = self.active_custom_fields.clone();
        let IoBackend::Write(ref mut writer) = self.io else {
            return Err(TiffCoreError::InvalidArgument(
                "TIFFRewriteDirectory: file not opened for writing".to_string(),
            ));
        };
        let state = self.write_state.as_mut().unwrap();
        write_ifd(
            writer,
            state,
            &registry,
            &custom_fields,
            &info,
            &geometry,
            advance_dir,
            allow_in_place,
        )?;
        if advance_dir {
            self.active_custom_fields.clear();
        }
        self.sync_write_snapshot();
        Ok(())
    }

    /// Write or rewrite the current directory without advancing (`TIFFRewriteDirectory`).
    pub fn rewrite_directory(&mut self) -> CoreResult<()> {
        self.write_dir_inner(false, false, true)
    }

    /// Update a field (including strile arrays) and persist via `rewrite_directory` (`_TIFFRewriteField`).
    pub fn rewrite_field(&mut self, tag: u32, value: TagValue) -> CoreResult<()> {
        let state = self.require_write_state_mut("_TIFFRewriteField")?;
        if matches!(tag, T_STRIPOFFSETS | T_TILEOFFSETS) {
            let vals = value.as_u64_slice().ok_or_else(|| {
                TiffCoreError::InvalidArgument("_TIFFRewriteField: invalid offset array".to_string())
            })?;
            state.strile_offsets = vals;
            state.striles_ready = true;
        } else if matches!(tag, T_STRIPBYTECOUNTS | T_TILEBYTECOUNTS) {
            let vals = value.as_u64_slice().ok_or_else(|| {
                TiffCoreError::InvalidArgument("_TIFFRewriteField: invalid bytecount array".to_string())
            })?;
            state.strile_counts = vals;
            state.striles_ready = true;
        }
        state.tags.insert(tag, value);
        state.dirty = true;
        self.sync_write_snapshot();
        self.write_dir_inner(false, true, true)
    }

    /// Serialize the current directory IFD and advance to a new empty directory
    /// (`TIFFWriteDirectory`).
    pub fn write_directory(&mut self) -> CoreResult<()> {
        if self.write_state.as_ref().is_some_and(|s| s.loop_detected) {
            return Err(TiffCoreError::InvalidValue("IFD chain contains a cycle"));
        }
        if self
            .write_state
            .as_ref()
            .is_some_and(|s| s.flushed_link_pos.is_some() && !s.dirty && s.pending_subifds.is_none())
        {
            let state = self.write_state.as_mut().unwrap();
            let written_idx = state
                .active_existing_dir
                .unwrap_or_else(|| state.dir_records.len().saturating_sub(1))
                as u32;
            state.reset_for_next_dir();
            state.dir_index = written_idx;
            self.active_custom_fields.clear();
            self.sync_write_snapshot();
            return Ok(());
        }
        self.write_dir_inner(true, true, true)
    }

    /// Write current directory without discarding tags (`TIFFCheckpointDirectory`).
    pub fn checkpoint_directory(&mut self) -> CoreResult<()> {
        self.write_dir_inner(false, true, false)
    }

    /// Clear active directory fields and prepare a new empty directory (`TIFFCreateDirectory`).
    pub fn create_directory(&mut self) -> CoreResult<()> {
        self.active_custom_fields.clear();
        self.values.clear();
        let state = self.require_write_state_mut("TIFFCreateDirectory")?;
        state.reset_for_next_dir();
        state.dir_index = u32::MAX;
        self.mode = DirMode::Main;
        self.sync_write_snapshot();
        Ok(())
    }

    /// Prepare an isolated custom/EXIF/GPS directory (`TIFFCreateCustomDirectory` / EXIF / GPS).
    pub fn create_custom_directory(&mut self, fields: &[FieldInfo]) -> CoreResult<()> {
        self.values.clear();
        self.active_custom_fields = fields.to_vec();
        let state = self.require_write_state_mut("TIFFCreateCustomDirectory")?;
        state.reset_for_next_dir();
        state.custom_mode = true;
        state.dir_index = u32::MAX;
        self.sync_write_snapshot();
        Ok(())
    }

    /// Serialize an isolated custom/EXIF/GPS directory and return its IFD offset
    /// (`TIFFWriteCustomDirectory`).
    pub fn write_custom_directory(&mut self) -> CoreResult<u64> {
        let registry = self.registry.clone();
        let custom_fields = self.active_custom_fields.clone();
        let IoBackend::Write(ref mut writer) = self.io else {
            return Err(TiffCoreError::InvalidArgument(
                "TIFFWriteCustomDirectory: file not opened for writing".to_string(),
            ));
        };
        let state = self.write_state.as_mut().unwrap();
        let offset = write_custom_ifd(writer, state, &registry, &custom_fields)?;
        self.active_custom_fields.clear();
        self.sync_write_snapshot();
        Ok(offset)
    }

    /// Enable deferred strip/tile offset array writing (`TIFFDeferStrileArrayWriting`).
    pub fn defer_strile_array_writing(&mut self) -> CoreResult<()> {
        let state = self.require_write_state_mut("TIFFDeferStrileArrayWriting")?;
        state.deferred_striles = true;
        Ok(())
    }

    /// Force strip/tile arrays to be materialized and persisted (`TIFFForceStrileArrayWriting`).
    pub fn force_strile_array_writing(&mut self) -> CoreResult<()> {
        self.flush_data()?;
        if self.info.width > 0 && self.info.height > 0 {
            self.setup_strips()?;
        }
        let existing_idx = self
            .write_state
            .as_ref()
            .and_then(|s| s.active_existing_dir);
        if let Some(idx) = existing_idx {
            let is_tiled = self.info.is_tiled;
            let IoBackend::Write(ref mut writer) = self.io else {
                return Err(TiffCoreError::InvalidArgument(
                    "TIFFForceStrileArrayWriting: file not opened for writing".to_string(),
                ));
            };
            let state = self.write_state.as_mut().unwrap();
            state.deferred_striles = false;
            patch_strile_arrays_in_ifd(writer, state, idx, is_tiled)?;
            state.dirty = false;
            self.sync_write_snapshot();
            return Ok(());
        }
        {
            let state = self.require_write_state_mut("TIFFForceStrileArrayWriting")?;
            state.deferred_striles = false;
            state.dirty = true;
        }
        self.write_dir_inner(false, true, true)
    }

    fn flush_dirty_write_dir_for_switch(&mut self) -> CoreResult<()> {
        let should_flush = self.write_state.as_ref().is_some_and(|s| {
            s.dirty
                && !s.custom_mode
                && (s.active_existing_dir.is_some()
                    || s.flushed_link_pos.is_some()
                    || s.strile_offsets.iter().any(|&o| o != 0))
        });
        if should_flush {
            self.rewrite_directory()?;
        }
        Ok(())
    }

    /// Switch to directory `n` in write/update mode, flushing pending edits first.
    pub fn set_directory_rw(&mut self, n: u32) -> CoreResult<()> {
        self.flush_dirty_write_dir_for_switch()?;
        self.set_directory(n)
    }

    /// Advance to the next directory in write/update mode, flushing pending edits first.
    pub fn next_image_rw(&mut self) -> CoreResult<bool> {
        self.flush_dirty_write_dir_for_switch()?;
        self.next_image()
    }

    /// Seek to the last directory in write/update mode, flushing pending edits first.
    pub fn last_directory_rw(&mut self) -> CoreResult<u32> {
        self.flush_dirty_write_dir_for_switch()?;
        self.last_directory()
    }

    /// Unlink 1-based directory `dirn` from the main IFD chain (`TIFFUnlinkDirectory`).
    pub fn unlink_directory(&mut self, dirn: u32) -> CoreResult<()> {
        if dirn == 0 {
            return Err(TiffCoreError::InvalidDirectory(0));
        }
        if self
            .write_state
            .as_ref()
            .is_some_and(|s| s.dirty && !s.custom_mode)
        {
            self.rewrite_directory()?;
        }
        let idx = (dirn - 1) as usize;
        let IoBackend::Write(ref mut writer) = self.io else {
            return Err(TiffCoreError::InvalidArgument(
                "TIFFUnlinkDirectory: file not opened for writing".to_string(),
            ));
        };
        let state = self.write_state.as_mut().unwrap();
        if idx >= state.dir_records.len() {
            return Err(TiffCoreError::InvalidDirectory(dirn));
        }
        let removed = state.dir_records.remove(idx);
        write_link(
            writer,
            removed.link_pos,
            removed.next_ifd_offset,
            state.mode.big_endian,
            state.mode.bigtiff,
        )?;
        if idx < state.dir_records.len() {
            state.dir_records[idx].link_pos = removed.link_pos;
        } else {
            state.prev_next_ifd_pos = removed.link_pos;
        }
        if idx > 0 {
            state.dir_records[idx - 1].next_ifd_offset = removed.next_ifd_offset;
        }
        writer.flush()?;
        state.reset_for_next_dir();
        state.dir_index = u32::MAX;
        self.values.clear();
        self.sync_write_snapshot();
        Ok(())
    }

    /// Update append write cursor (`TIFFSetWriteOffset`).
    pub fn set_write_offset(&mut self, off: u64) -> CoreResult<()> {
        let state = self.require_write_state_mut("TIFFSetWriteOffset")?;
        state.append_pos = off;
        Ok(())
    }

    /// Finish writing before closing: writes pending directory IFD if dirty
    /// and flushes the underlying stream (`TIFFClose`).
    pub fn finish_write(&mut self) -> CoreResult<()> {
        if !self.is_write_mode() {
            return Ok(());
        }
        let dirty = self
            .write_state
            .as_ref()
            .is_some_and(|s| s.dirty && !s.custom_mode);
        if dirty {
            self.write_directory()?;
        } else {
            self.io.inner_mut().flush()?;
        }
        Ok(())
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

pub(crate) fn reverse_bits_bytes(data: &mut [u8]) {
    for b in data.iter_mut() {
        *b = b.reverse_bits();
    }
}

/// Swap multi-byte samples from file order to host order in place.
pub(crate) fn swap_to_host(data: &mut [u8], bps: u16, big_endian_file: bool) {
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
            let mut cb_sum = 0u32;
            let mut cr_sum = 0u32;
            let mut n = 0u32;
            for dy in 0..vs {
                for dx in 0..hs {
                    let x = bx * hs + dx;
                    let y = by * vs + dy;
                    out.push(px(x, y, 0));
                    if x < width && y < height {
                        cb_sum += u32::from(px(x, y, 1));
                        cr_sum += u32::from(px(x, y, 2));
                        n += 1;
                    }
                }
            }
            let n = n.max(1);
            out.push(((cb_sum + n / 2) / n) as u8);
            out.push(((cr_sum + n / 2) / n) as u8);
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
fn undo_predictor_2_u8(row: &mut [u8], spp: usize) {
    match spp {
        1 => {
            let mut acc = 0u8;
            for b in row.iter_mut() {
                acc = acc.wrapping_add(*b);
                *b = acc;
            }
        }
        3 => {
            let mut acc = [0u8; 3];
            for px in row.chunks_exact_mut(3) {
                acc[0] = acc[0].wrapping_add(px[0]);
                acc[1] = acc[1].wrapping_add(px[1]);
                acc[2] = acc[2].wrapping_add(px[2]);
                px[0] = acc[0];
                px[1] = acc[1];
                px[2] = acc[2];
            }
        }
        4 => {
            let mut acc = [0u8; 4];
            for px in row.chunks_exact_mut(4) {
                acc[0] = acc[0].wrapping_add(px[0]);
                acc[1] = acc[1].wrapping_add(px[1]);
                acc[2] = acc[2].wrapping_add(px[2]);
                acc[3] = acc[3].wrapping_add(px[3]);
                px[0] = acc[0];
                px[1] = acc[1];
                px[2] = acc[2];
                px[3] = acc[3];
            }
        }
        _ => {
            for i in spp..row.len() {
                row[i] = row[i].wrapping_add(row[i - spp]);
            }
        }
    }
}

fn undo_predictor_2_u16(row: &mut [u8], spp: usize, samples_per_row: usize) {
    let byte_len = samples_per_row.saturating_mul(2);
    let slice = &mut row[..byte_len];
    if spp == 1 {
        let mut acc = 0u16;
        for c in slice.chunks_exact_mut(2) {
            acc = acc.wrapping_add(u16::from_ne_bytes([c[0], c[1]]));
            c.copy_from_slice(&acc.to_ne_bytes());
        }
        return;
    }
    for i in spp..samples_per_row {
        let cur = i * 2;
        let prev = (i - spp) * 2;
        let v = u16::from_ne_bytes([slice[cur], slice[cur + 1]])
            .wrapping_add(u16::from_ne_bytes([slice[prev], slice[prev + 1]]));
        slice[cur..cur + 2].copy_from_slice(&v.to_ne_bytes());
    }
}

fn undo_predictor_2(
    data: &mut [u8],
    row_len: usize,
    chunk_w: u32,
    spp_chunk: u16,
    chunk_h: u32,
    bps: u16,
    big_endian_file: bool,
) -> CoreResult<()> {
    if bps == 0 || bps % 8 != 0 {
        return Err(TiffCoreError::UnsupportedPredictor(format!(
            "Horizontal differencing \"Predictor\" not supported with {bps}-bit samples"
        )));
    }
    swap_to_host(data, bps, big_endian_file);
    let bytes_per = (bps / 8) as usize;
    let spp = spp_chunk as usize;
    let samples_per_row = chunk_w as usize * spp;
    let min_row_bytes = samples_per_row * bytes_per;
    if bps == 8 {
        for row in data.chunks_mut(row_len.max(1)).take(chunk_h as usize) {
            if row.len() >= min_row_bytes && spp > 0 {
                undo_predictor_2_u8(&mut row[..min_row_bytes], spp);
            }
        }
        return Ok(());
    }
    if bps == 16 {
        for row in data.chunks_mut(row_len.max(1)).take(chunk_h as usize) {
            if row.len() >= min_row_bytes && spp > 0 {
                undo_predictor_2_u16(row, spp, samples_per_row);
            }
        }
        return Ok(());
    }
    let mask: u64 = if bps >= 64 { u64::MAX } else { (1u64 << bps) - 1 };
    for row in data.chunks_mut(row_len.max(1)).take(chunk_h as usize) {
        if row.len() < min_row_bytes {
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

fn undo_predictor_3(
    data: &mut [u8],
    row_len: usize,
    chunk_w: u32,
    spp_chunk: u16,
    chunk_h: u32,
    bps: u16,
    sample_format: u16,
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
    let mut tmp = vec![0u8; row_len.max(1)];
    let native_be = cfg!(target_endian = "big");
    for row in data.chunks_mut(row_len.max(1)).take(chunk_h as usize) {
        if row.len() < samples_per_row * bytes_per {
            continue;
        }
        for i in spp..row.len() {
            row[i] = row[i].wrapping_add(row[i - spp]);
        }
        tmp[..row.len()].copy_from_slice(row);
        if bytes_per == 4 {
            let p0 = &tmp[..samples_per_row];
            let p1 = &tmp[samples_per_row..2 * samples_per_row];
            let p2 = &tmp[2 * samples_per_row..3 * samples_per_row];
            let p3 = &tmp[3 * samples_per_row..4 * samples_per_row];
            for (s, dst) in row.chunks_exact_mut(4).take(samples_per_row).enumerate() {
                let bytes = if native_be {
                    [p0[s], p1[s], p2[s], p3[s]]
                } else {
                    [p3[s], p2[s], p1[s], p0[s]]
                };
                dst.copy_from_slice(&bytes);
            }
            continue;
        }
        for s in 0..samples_per_row {
            for plane in 0..bytes_per {
                let host_byte = if native_be { plane } else { bytes_per - 1 - plane };
                row[s * bytes_per + host_byte] = tmp[plane * samples_per_row + s];
            }
        }
    }
    Ok(())
}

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
        2 => undo_predictor_2(data, row_len, chunk_w, spp_chunk, chunk_h, bps, big_endian_file),
        3 => undo_predictor_3(data, row_len, chunk_w, spp_chunk, chunk_h, bps, sample_format),
        other => Err(TiffCoreError::UnsupportedPredictor(format!(
            "\"Predictor\" value {other} not supported"
        ))),
    }
}

pub(crate) fn max1(v: u16) -> u16 {
    v.max(1)
}

fn decode_deflate_into(dec: &mut flate2::Decompress, raw: &[u8], out: &mut [u8]) -> CoreResult<()> {
    dec.reset(true);
    let expected = out.len();
    let mut in_pos = 0usize;
    let mut out_pos = 0usize;
    while out_pos < expected {
        let before_in = dec.total_in();
        let before_out = dec.total_out();
        let status = dec
            .decompress(&raw[in_pos..], &mut out[out_pos..], flate2::FlushDecompress::None)
            .map_err(|e| TiffCoreError::Decode(format!("deflate decode failed: {e}")))?;
        in_pos += (dec.total_in() - before_in) as usize;
        out_pos += (dec.total_out() - before_out) as usize;
        match status {
            flate2::Status::StreamEnd => break,
            flate2::Status::Ok => {}
            flate2::Status::BufError => {
                if dec.total_in() == before_in && dec.total_out() == before_out {
                    return Err(TiffCoreError::Decode(
                        "deflate stream truncated or corrupted".to_string(),
                    ));
                }
            }
        }
    }
    if out_pos < expected {
        out[out_pos..expected].fill(0);
    }
    Ok(())
}

fn decode_zstd_into(raw: &[u8], out: &mut [u8]) -> CoreResult<()> {
    use std::io::Read;
    let expected = out.len();
    let mut dec = zstd::stream::Decoder::new(raw)
        .map_err(|e| TiffCoreError::Decode(format!("zstd init failed: {e}")))?;
    let mut pos = 0usize;
    while pos < expected {
        match dec.read(&mut out[pos..]) {
            Ok(0) => break,
            Ok(n) => pos += n,
            Err(e) => {
                return Err(TiffCoreError::Decode(format!(
                    "zstd decode failed: {e}"
                )));
            }
        }
    }
    if pos < expected {
        out[pos..expected].fill(0);
    }
    Ok(())
}

#[repr(C)]
#[derive(Clone, Copy)]
struct LzwEntry {
    prefix: u16,
    length: u16,
    suffix: u8,
    first: u8,
    _pad: u16,
}

/// Fast L1-cached MSB-first TIFF LZW decoder writing directly into `out`.
fn decode_lzw_msb_into(raw: &[u8], out: &mut [u8]) -> CoreResult<usize> {
    const CLEAR: usize = 256;
    const EOI: usize = 257;
    const FIRST_CODE: usize = 258;
    const NO_CODE: u16 = u16::MAX;
    const DEF_ENTRY: LzwEntry = LzwEntry {
        prefix: NO_CODE,
        length: 1,
        suffix: 0,
        first: 0,
        _pad: 0,
    };

    let expected = out.len();
    if expected == 0 {
        return Ok(0);
    }

    let mut table = [DEF_ENTRY; 4096];
    for (i, slot) in table[..256].iter_mut().enumerate() {
        slot.suffix = i as u8;
        slot.first = i as u8;
    }

    let mut in_pos = 0usize;
    let mut out_pos = 0usize;
    let mut bit_buf: u64 = 0;
    let mut bits_in_buf: u32 = 0;

    let mut nbits: u32 = 9;
    let mut next_code: usize = FIRST_CODE;
    let mut max_code: usize = 510;
    let mut old_code: usize = usize::MAX;

    loop {
        if bits_in_buf < nbits {
            if in_pos + 8 <= raw.len() {
                let bytes = ((63 - bits_in_buf) >> 3) as usize;
                let bits = (bytes as u32) * 8;
                let w = u64::from_be_bytes([
                    raw[in_pos],
                    raw[in_pos + 1],
                    raw[in_pos + 2],
                    raw[in_pos + 3],
                    raw[in_pos + 4],
                    raw[in_pos + 5],
                    raw[in_pos + 6],
                    raw[in_pos + 7],
                ]);
                let masked = w >> (64 - bits);
                bit_buf |= masked << (64 - bits_in_buf - bits);
                bits_in_buf += bits;
                in_pos += bytes;
            } else {
                while bits_in_buf < nbits && in_pos < raw.len() {
                    bit_buf |= u64::from(raw[in_pos]) << (56 - bits_in_buf);
                    bits_in_buf += 8;
                    in_pos += 1;
                }
                if bits_in_buf < nbits {
                    return Err(TiffCoreError::Decode(
                        "LZW stream ended early".to_string(),
                    ));
                }
            }
        }

        let code = (bit_buf >> (64 - nbits)) as usize;
        bit_buf <<= nbits;
        bits_in_buf -= nbits;

        if code < 256 {
            if old_code != usize::MAX {
                if next_code < 4096 {
                    let old_ent = table[old_code & 4095];
                    table[next_code] = LzwEntry {
                        prefix: old_code as u16,
                        length: old_ent.length.saturating_add(1),
                        suffix: code as u8,
                        first: old_ent.first,
                        _pad: 0,
                    };
                    next_code += 1;
                    if next_code > max_code && nbits < 12 {
                        nbits += 1;
                        max_code = (1usize << nbits) - 2;
                    }
                } else {
                    return Err(TiffCoreError::Decode(
                        "LZW code table overflow without clear".to_string(),
                    ));
                }
            }
            out[out_pos] = code as u8;
            out_pos += 1;
            old_code = code;
            if out_pos >= expected {
                break;
            }
            continue;
        }
        if code == EOI {
            break;
        }
        if code == CLEAR {
            nbits = 9;
            next_code = FIRST_CODE;
            max_code = 510;
            old_code = usize::MAX;
            continue;
        }
        if old_code == usize::MAX {
            return Err(TiffCoreError::Decode(format!(
                "LZW invalid initial code {code} after clear"
            )));
        }

        let new_suffix = if code < next_code {
            table[code & 4095].first
        } else if code == next_code && next_code < 4096 {
            table[old_code & 4095].first
        } else {
            return Err(TiffCoreError::Decode(format!(
                "LZW invalid code {code} (next_code={next_code})"
            )));
        };

        if next_code < 4096 {
            let old_ent = table[old_code & 4095];
            table[next_code] = LzwEntry {
                prefix: old_code as u16,
                length: old_ent.length.saturating_add(1),
                suffix: new_suffix,
                first: old_ent.first,
                _pad: 0,
            };
            next_code += 1;
            if next_code > max_code && nbits < 12 {
                nbits += 1;
                max_code = (1usize << nbits) - 2;
            }
        } else {
            return Err(TiffCoreError::Decode(
                "LZW code table overflow without clear".to_string(),
            ));
        }

        let ent = table[code & 4095];
        let clen = ent.length as usize;
        if clen == 2 && out_pos + 2 <= expected {
            out[out_pos] = ent.first;
            out[out_pos + 1] = ent.suffix;
            out_pos += 2;
        } else if out_pos + clen <= expected {
            let mut cur = code;
            for dst in out[out_pos..out_pos + clen].iter_mut().rev() {
                let e = table[cur & 4095];
                *dst = e.suffix;
                cur = e.prefix as usize;
            }
            out_pos += clen;
        } else {
            let keep = expected - out_pos;
            let skip = clen - keep;
            let mut cur = code;
            for _ in 0..skip {
                cur = table[cur & 4095].prefix as usize;
            }
            for dst in out[out_pos..expected].iter_mut().rev() {
                let e = table[cur & 4095];
                *dst = e.suffix;
                cur = e.prefix as usize;
            }
            out_pos = expected;
        }

        old_code = code;
        if out_pos >= expected {
            break;
        }
    }
    if out_pos < expected {
        out[out_pos..expected].fill(0);
    }
    Ok(out_pos)
}

fn decode_lzw_msb(raw: &[u8], expected: usize) -> CoreResult<Vec<u8>> {
    let mut out = vec![0u8; expected];
    decode_lzw_msb_into(raw, &mut out)?;
    Ok(out)
}

/// Decode a TIFF LZW stream (standard MSB with TIFF size switch, or old-style LSB).
fn decode_lzw(raw: &[u8], expected: usize, lsb_compat: bool) -> CoreResult<Vec<u8>> {
    if !lsb_compat {
        return decode_lzw_msb(raw, expected);
    }
    let mut dec = weezl::decode::Configuration::new(weezl::BitOrder::Lsb, 8)
        .with_yield_on_full_buffer(true)
        .build();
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
struct CountingBitReader<R> {
    inner: R,
    bits: usize,
}

impl<R: fax34::BitReader> fax34::BitReader for CountingBitReader<R> {
    type Error = R::Error;
    fn peek(&self, bits: u8) -> Option<u16> {
        self.inner.peek(bits)
    }
    fn consume(&mut self, bits: u8) -> Result<(), Self::Error> {
        self.bits += usize::from(bits);
        self.inner.consume(bits)
    }
    fn bits_to_byte_boundary(&self) -> u8 {
        self.inner.bits_to_byte_boundary()
    }
}

fn decode_modified_huffman(
    data: &[u8],
    width: u32,
    height: u32,
    expect_eol: bool,
    byte_align: bool,
    word_align: bool,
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
    let base_reader = fax34::ByteReader::new(iter)
        .map_err(|_| TiffCoreError::Decode("fax reader init".to_string()))?;
    let mut reader = CountingBitReader {
        inner: base_reader,
        bits: 0,
    };

    let eol_ahead = |reader: &CountingBitReader<_>| reader.peek(9) == Some(0);
    let skip_eol = |reader: &mut CountingBitReader<_>| {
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
        if byte_align || word_align {
            let n = reader.bits_to_byte_boundary();
            if n > 0 {
                let _ = reader.consume(n);
            }
            if word_align && ((reader.bits / 8) % 2 != 0) {
                let _ = reader.consume(8);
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
        group3_options: 0,
        lerc_params: [4, 0],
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
    } else if let Some(sgi_dt) = u16_one(32996) {
        info.sample_format = vec![crate::tags::IfdTagMap::map_sgi_datatype_to_sample_format(sgi_dt)];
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
    info.group3_options = u32_one(T_GROUP3OPTIONS).unwrap_or(0);
    if let Some(lp) = u64_vec(T_LERCPARAMS) {
        if !lp.is_empty() {
            info.lerc_params[0] = lp[0] as u32;
        }
        if lp.len() >= 2 {
            info.lerc_params[1] = lp[1] as u32;
        }
    }
    info.is_tiled = !info.tile_offsets.is_empty()
        || !info.tile_byte_counts.is_empty()
        || (info.tile_width > 0 && info.tile_length > 0 && !info.strip_offsets.is_empty());
    if info.is_tiled && info.tile_offsets.is_empty() && !info.strip_offsets.is_empty() {
        info.tile_offsets = std::mem::take(&mut info.strip_offsets);
        info.tile_byte_counts = std::mem::take(&mut info.strip_byte_counts);
    }
    estimate_strile_byte_counts(&mut info);
    chop_single_uncompressed_strip(&mut info);
    estimate_rows_per_strip(&mut info, values.contains_key(&T_ROWSPERSTRIP));
    info
}

fn tiff_type_size(ty: u16) -> Option<u64> {
    match ty {
        1 | 2 | 6 | 7 => Some(1),
        3 | 8 => Some(2),
        4 | 9 | 11 | 13 => Some(4),
        5 | 10 | 12 | 16 | 17 | 18 => Some(8),
        _ => None,
    }
}

fn decode_ifd_entry_value(ty: u16, count: usize, raw: &[u8], be: bool) -> Option<IfdValue> {
    let r16 = |i: usize| -> u16 {
        let b = [raw[i], raw[i + 1]];
        if be { u16::from_be_bytes(b) } else { u16::from_le_bytes(b) }
    };
    let r32 = |i: usize| -> u32 {
        let b = [raw[i], raw[i + 1], raw[i + 2], raw[i + 3]];
        if be { u32::from_be_bytes(b) } else { u32::from_le_bytes(b) }
    };
    let r64 = |i: usize| -> u64 {
        let b = [
            raw[i], raw[i + 1], raw[i + 2], raw[i + 3],
            raw[i + 4], raw[i + 5], raw[i + 6], raw[i + 7],
        ];
        if be { u64::from_be_bytes(b) } else { u64::from_le_bytes(b) }
    };
    if ty == 2 {
        let trimmed = raw.strip_suffix(&[0]).unwrap_or(raw);
        let s = trimmed.split(|&b| b == 0).next().unwrap_or(trimmed);
        return Some(IfdValue::Ascii(String::from_utf8_lossy(s).into_owned()));
    }
    let elem = |idx: usize| -> IfdValue {
        match ty {
            1 | 7 => IfdValue::Byte(raw[idx]),
            6 => IfdValue::SignedByte(raw[idx] as i8),
            3 => IfdValue::Short(r16(idx * 2)),
            8 => IfdValue::SignedShort(r16(idx * 2) as i16),
            4 => IfdValue::Unsigned(r32(idx * 4)),
            9 => IfdValue::Signed(r32(idx * 4) as i32),
            11 => IfdValue::Float(f32::from_bits(r32(idx * 4))),
            13 => IfdValue::Ifd(r32(idx * 4)),
            5 => IfdValue::Rational(r32(idx * 8), r32(idx * 8 + 4)),
            10 => IfdValue::SRational(r32(idx * 8) as i32, r32(idx * 8 + 4) as i32),
            12 => IfdValue::Double(f64::from_bits(r64(idx * 8))),
            16 => IfdValue::UnsignedBig(r64(idx * 8)),
            17 => IfdValue::SignedBig(r64(idx * 8) as i64),
            18 => IfdValue::IfdBig(r64(idx * 8)),
            _ => unreachable!(),
        }
    };
    if count == 1 {
        Some(elem(0))
    } else {
        Some(IfdValue::List((0..count).map(elem).collect()))
    }
}

fn read_ifd_values_at<R: Read + Seek>(
    reader: &mut R,
    ifd_offset: u64,
) -> CoreResult<(BTreeMap<u32, IfdValue>, Option<u64>)> {
    if ifd_offset == 0 {
        return Err(TiffCoreError::InvalidArgument("directory offset 0".to_string()));
    }
    let file_len = reader.seek(SeekFrom::End(0))?;
    reader.seek(SeekFrom::Start(0))?;
    let mut hdr = [0u8; 4];
    reader.read_exact(&mut hdr)?;
    let be = match &hdr[..2] {
        b"II" => false,
        b"MM" => true,
        _ => return Err(TiffCoreError::InvalidArgument("invalid byte order mark".to_string())),
    };
    let version = if be {
        u16::from_be_bytes([hdr[2], hdr[3]])
    } else {
        u16::from_le_bytes([hdr[2], hdr[3]])
    };
    let bigtiff = match version {
        42 => false,
        43 => true,
        other => return Err(TiffCoreError::InvalidArgument(format!("invalid TIFF version {other}"))),
    };
    reader.seek(SeekFrom::Start(ifd_offset))?;
    let entry_count = if bigtiff {
        let mut b = [0u8; 8];
        reader.read_exact(&mut b)?;
        if be { u64::from_be_bytes(b) } else { u64::from_le_bytes(b) }
    } else {
        let mut b = [0u8; 2];
        reader.read_exact(&mut b)?;
        u64::from(if be { u16::from_be_bytes(b) } else { u16::from_le_bytes(b) })
    };
    if entry_count == 0 {
        return Err(TiffCoreError::InvalidValue("empty TIFF directory (0 entries)"));
    }
    let entry_size = if bigtiff { 20usize } else { 12usize };
    let count_usize = usize::try_from(entry_count)
        .map_err(|_| TiffCoreError::InvalidValue("IFD entry count overflows usize"))?;
    let table_bytes = count_usize
        .checked_mul(entry_size)
        .ok_or(TiffCoreError::InvalidValue("IFD table size overflow"))?;
    let count_hdr_len = if bigtiff { 8u64 } else { 2u64 };
    if ifd_offset
        .checked_add(count_hdr_len)
        .and_then(|v| v.checked_add(table_bytes as u64))
        .is_none_or(|end| end > file_len)
    {
        return Err(std::io::Error::from(std::io::ErrorKind::UnexpectedEof).into());
    }
    let mut table = vec![0u8; table_bytes];
    reader.read_exact(&mut table)?;
    let next_offset = if bigtiff {
        let mut b = [0u8; 8];
        reader.read_exact(&mut b)?;
        let v = if be { u64::from_be_bytes(b) } else { u64::from_le_bytes(b) };
        (v != 0).then_some(v)
    } else {
        let mut b = [0u8; 4];
        reader.read_exact(&mut b)?;
        let v = if be { u32::from_be_bytes(b) } else { u32::from_le_bytes(b) };
        (v != 0).then(|| u64::from(v))
    };

    let inline_cap = if bigtiff { 8usize } else { 4usize };
    let mut values = BTreeMap::new();
    for chunk in table.chunks_exact(entry_size) {
        let tag = u32::from(if be {
            u16::from_be_bytes([chunk[0], chunk[1]])
        } else {
            u16::from_le_bytes([chunk[0], chunk[1]])
        });
        let ty = if be {
            u16::from_be_bytes([chunk[2], chunk[3]])
        } else {
            u16::from_le_bytes([chunk[2], chunk[3]])
        };
        let (cnt, val_slice) = if bigtiff {
            let b: [u8; 8] = chunk[4..12].try_into().unwrap();
            (if be { u64::from_be_bytes(b) } else { u64::from_le_bytes(b) }, &chunk[12..20])
        } else {
            let b: [u8; 4] = chunk[4..8].try_into().unwrap();
            (u64::from(if be { u32::from_be_bytes(b) } else { u32::from_le_bytes(b) }), &chunk[8..12])
        };
        let Some(unit_sz) = tiff_type_size(ty) else {
            continue;
        };
        let Some(total_u64) = cnt.checked_mul(unit_sz) else {
            continue;
        };
        let Ok(total) = usize::try_from(total_u64) else {
            continue;
        };
        let Ok(cnt_usize) = usize::try_from(cnt) else {
            continue;
        };
        let raw_buf;
        let raw: &[u8] = if total <= inline_cap {
            &val_slice[..total]
        } else {
            let off = if bigtiff {
                let b: [u8; 8] = val_slice.try_into().unwrap();
                if be { u64::from_be_bytes(b) } else { u64::from_le_bytes(b) }
            } else {
                let b: [u8; 4] = val_slice.try_into().unwrap();
                u64::from(if be { u32::from_be_bytes(b) } else { u32::from_le_bytes(b) })
            };
            if off.checked_add(total_u64).is_none_or(|end| end > file_len) {
                return Err(std::io::Error::from(std::io::ErrorKind::UnexpectedEof).into());
            }
            reader.seek(SeekFrom::Start(off))?;
            raw_buf = {
                let mut v = vec![0u8; total];
                reader.read_exact(&mut v)?;
                v
            };
            &raw_buf
        };
        if let Some(val) = decode_ifd_entry_value(ty, cnt_usize, raw, be) {
            values.insert(tag, val);
        }
    }
    Ok((values, next_offset))
}

fn read_raw_ifd_ascii<R: Read + Seek>(
    reader: &mut R,
    ifd_offset: u64,
    be: bool,
    bigtiff: bool,
    target_tag: u32,
) -> Option<String> {
    if ifd_offset == 0 {
        return None;
    }
    reader.seek(SeekFrom::Start(ifd_offset)).ok()?;
    let read_u16 = |r: &mut R| -> Option<u16> {
        let mut b = [0u8; 2];
        r.read_exact(&mut b).ok()?;
        Some(if be { u16::from_be_bytes(b) } else { u16::from_le_bytes(b) })
    };
    let read_u32 = |r: &mut R| -> Option<u32> {
        let mut b = [0u8; 4];
        r.read_exact(&mut b).ok()?;
        Some(if be { u32::from_be_bytes(b) } else { u32::from_le_bytes(b) })
    };
    let read_u64 = |r: &mut R| -> Option<u64> {
        let mut b = [0u8; 8];
        r.read_exact(&mut b).ok()?;
        Some(if be { u64::from_be_bytes(b) } else { u64::from_le_bytes(b) })
    };
    let n = if bigtiff {
        read_u64(reader)?
    } else {
        u64::from(read_u16(reader)?)
    };
    for _ in 0..n {
        let tag = u32::from(read_u16(reader)?);
        let ty = read_u16(reader)?;
        let cnt = if bigtiff {
            read_u64(reader)?
        } else {
            u64::from(read_u32(reader)?)
        };
        let mut val_bytes = [0u8; 8];
        let cap = if bigtiff { 8usize } else { 4usize };
        reader.read_exact(&mut val_bytes[..cap]).ok()?;
        if tag == target_tag && ty == 2 {
            let count = usize::try_from(cnt).ok()?;
            let mut raw = if count <= cap {
                val_bytes[..count].to_vec()
            } else {
                let off = if bigtiff {
                    if be {
                        u64::from_be_bytes(val_bytes)
                    } else {
                        u64::from_le_bytes(val_bytes)
                    }
                } else {
                    let b4: [u8; 4] = val_bytes[..4].try_into().ok()?;
                    u64::from(if be {
                        u32::from_be_bytes(b4)
                    } else {
                        u32::from_le_bytes(b4)
                    })
                };
                reader.seek(SeekFrom::Start(off)).ok()?;
                let mut buf = vec![0u8; count];
                reader.read_exact(&mut buf).ok()?;
                buf
            };
            if raw.last() == Some(&0) {
                raw.pop();
            }
            return Some(String::from_utf8_lossy(&raw).into_owned());
        }
    }
    None
}

pub(crate) fn build_info_from_tags(tags: &BTreeMap<u32, TagValue>) -> DirectoryInfo {
    let u16_one = |tag: u32| -> Option<u16> { tags.get(&tag).and_then(TagValue::as_u16) };
    let u32_one = |tag: u32| -> Option<u32> { tags.get(&tag).and_then(TagValue::as_u32) };
    let u16_vec = |tag: u32| -> Option<Vec<u16>> {
        tags.get(&tag).and_then(|v| match v {
            TagValue::U16(x) => Some(vec![*x]),
            TagValue::U16Pair(a, b) => Some(vec![*a, *b]),
            TagValue::U16Slice(xs) => Some(xs.clone()),
            TagValue::ThreeU16(a, b, c) => {
                let mut out = Vec::with_capacity(a.len() + b.len() + c.len());
                out.extend_from_slice(a);
                out.extend_from_slice(b);
                out.extend_from_slice(c);
                Some(out)
            }
            _ => None,
        })
    };
    let u64_vec = |tag: u32| -> Option<Vec<u64>> { tags.get(&tag).and_then(TagValue::as_u64_slice) };
    let f32_vec = |tag: u32| -> Option<Vec<f32>> {
        tags.get(&tag).and_then(|v| match v {
            TagValue::F32(x) => Some(vec![*x]),
            TagValue::F32Pair(a, b) => Some(vec![*a, *b]),
            TagValue::F32Six(xs) => Some(xs.to_vec()),
            TagValue::F32Slice(xs) => Some(xs.clone()),
            _ => None,
        })
    };
    let mut info = empty_info(0);
    info.present_tags = tags.keys().copied().collect();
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
    info.tile_depth = u32_one(32998).unwrap_or(1);
    info.image_depth = u32_one(32997).unwrap_or(1);
    info.predictor = u16_one(T_PREDICTOR);
    info.fill_order = u16_one(T_FILLORDER).unwrap_or(1);
    info.orientation = u16_one(T_ORIENTATION).unwrap_or(1);
    if let Some(v) = u16_vec(T_SAMPLEFORMAT) {
        if !v.is_empty() {
            info.sample_format = v;
        }
    } else if let Some(sgi_dt) = u16_one(32996) {
        info.sample_format = vec![crate::tags::IfdTagMap::map_sgi_datatype_to_sample_format(sgi_dt)];
    }
    info.min_sample_value = u16_one(T_MINIMUMVALUE).unwrap_or(0);
    info.resolution_unit = u16_one(296).unwrap_or(2);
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
    info.group3_options = u32_one(T_GROUP3OPTIONS).unwrap_or(0);
    if let Some(lp) = u64_vec(T_LERCPARAMS) {
        if !lp.is_empty() {
            info.lerc_params[0] = lp[0] as u32;
        }
        if lp.len() >= 2 {
            info.lerc_params[1] = lp[1] as u32;
        }
    }
    info.is_tiled = info.tile_width > 0
        || info.tile_length > 0
        || !info.tile_offsets.is_empty()
        || !info.tile_byte_counts.is_empty();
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
    // Never allocate giant chopped strile arrays for truncated/crafted headers:
    // mirror upstream's >1M guard against available strip bytes and bound total array size.
    if stripbytes == 0
        || (nstrips > 1_000_000 && stripbytes > bytecount0 / u64::from(nstrips - 1))
        || u64::from(nstrips).saturating_mul(16) > 64 * 1024 * 1024
    {
        return;
    }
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

fn build_read_tag_map(values: &BTreeMap<u32, IfdValue>, info: &DirectoryInfo) -> IfdTagMap {
    let mut map = build_tag_map(values, info);
    if !info.is_tiled && !info.strip_offsets.is_empty() {
        if info.rows_per_strip != u32::MAX {
            map.insert(T_ROWSPERSTRIP as u16, TagValue::U32(info.rows_per_strip));
        }
        let raw_offs = values.get(&T_STRIPOFFSETS).map_or(0, |v| match v {
            IfdValue::List(l) => l.len(),
            _ => 1,
        });
        if raw_offs != info.strip_offsets.len() {
            map.insert(T_STRIPOFFSETS as u16, TagValue::U64Slice(info.strip_offsets.clone()));
        }
        let raw_cnts = values.get(&T_STRIPBYTECOUNTS).map_or(0, |v| match v {
            IfdValue::List(l) => l.len(),
            _ => 1,
        });
        if raw_cnts != info.strip_byte_counts.len() {
            map.insert(
                T_STRIPBYTECOUNTS as u16,
                TagValue::U64Slice(info.strip_byte_counts.clone()),
            );
        }
    }
    map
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
    let all_signed_big = items.iter().all(|v| matches!(v, IfdValue::SignedBig(_)));
    if all_signed_big {
        let xs: Vec<i64> = items
            .iter()
            .filter_map(|v| match v {
                IfdValue::SignedBig(x) => Some(*x),
                _ => None,
            })
            .collect();
        return if xs.len() == 1 {
            TagValue::I64(xs[0])
        } else {
            TagValue::U64Slice(xs.into_iter().map(|x| x as u64).collect())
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

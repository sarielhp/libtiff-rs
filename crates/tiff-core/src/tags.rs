//! Decoded directory tag values and `TIFFGetFieldDefaulted` semantics.

use crate::codec_query::is_predictor_capable;
use std::collections::BTreeMap;

/// `TIFFTAG_IMAGEWIDTH`
pub const TIFFTAG_IMAGEWIDTH: u16 = 256;
/// `TIFFTAG_IMAGELENGTH`
pub const TIFFTAG_IMAGELENGTH: u16 = 257;
/// `TIFFTAG_BITSPERSAMPLE`
pub const TIFFTAG_BITSPERSAMPLE: u16 = 258;
/// `TIFFTAG_COMPRESSION`
pub const TIFFTAG_COMPRESSION: u16 = 259;
/// `TIFFTAG_PHOTOMETRIC`
pub const TIFFTAG_PHOTOMETRIC: u16 = 262;
/// `TIFFTAG_THRESHHOLDING`
pub const TIFFTAG_THRESHHOLDING: u16 = 263;
/// `TIFFTAG_FILLORDER`
pub const TIFFTAG_FILLORDER: u16 = 266;
/// `TIFFTAG_STRIPOFFSETS`
pub const TIFFTAG_STRIPOFFSETS: u16 = 273;
/// `TIFFTAG_ORIENTATION`
pub const TIFFTAG_ORIENTATION: u16 = 274;
/// `TIFFTAG_SAMPLESPERPIXEL`
pub const TIFFTAG_SAMPLESPERPIXEL: u16 = 277;
/// `TIFFTAG_ROWSPERSTRIP`
pub const TIFFTAG_ROWSPERSTRIP: u16 = 278;
/// `TIFFTAG_MINSAMPLEVALUE`
pub const TIFFTAG_MINSAMPLEVALUE: u16 = 280;
/// `TIFFTAG_MAXSAMPLEVALUE`
pub const TIFFTAG_MAXSAMPLEVALUE: u16 = 281;
/// `TIFFTAG_PLANARCONFIG`
pub const TIFFTAG_PLANARCONFIG: u16 = 284;
/// `TIFFTAG_RESOLUTIONUNIT`
pub const TIFFTAG_RESOLUTIONUNIT: u16 = 296;
/// `TIFFTAG_PAGENUMBER`
pub const TIFFTAG_PAGENUMBER: u16 = 297;
/// `TIFFTAG_TRANSFERFUNCTION`
pub const TIFFTAG_TRANSFERFUNCTION: u16 = 301;
/// `TIFFTAG_PREDICTOR`
pub const TIFFTAG_PREDICTOR: u16 = 317;
/// `TIFFTAG_COLORMAP`
pub const TIFFTAG_COLORMAP: u16 = 320;
/// `TIFFTAG_TILEWIDTH`
pub const TIFFTAG_TILEWIDTH: u16 = 322;
/// `TIFFTAG_TILELENGTH`
pub const TIFFTAG_TILELENGTH: u16 = 323;
/// `TIFFTAG_EXTRASAMPLES`
pub const TIFFTAG_EXTRASAMPLES: u16 = 338;
/// `TIFFTAG_SAMPLEFORMAT`
pub const TIFFTAG_SAMPLEFORMAT: u16 = 339;
/// `TIFFTAG_YCBCRSUBSAMPLING`
pub const TIFFTAG_YCBCRSUBSAMPLING: u16 = 530;
/// `TIFFTAG_YCBCRPOSITIONING`
pub const TIFFTAG_YCBCRPOSITIONING: u16 = 531;
/// `TIFFTAG_REFERENCEBLACKWHITE`
pub const TIFFTAG_REFERENCEBLACKWHITE: u16 = 532;
/// `TIFFTAG_SUBFILETYPE`
pub const TIFFTAG_SUBFILETYPE: u16 = 254;
/// `TIFFTAG_WHITEPOINT`
pub const TIFFTAG_WHITEPOINT: u16 = 318;
/// `TIFFTAG_INKSET`
pub const TIFFTAG_INKSET: u16 = 332;
/// `TIFFTAG_NUMBEROFINKS`
pub const TIFFTAG_NUMBEROFINKS: u16 = 334;
/// `TIFFTAG_DOTRANGE`
pub const TIFFTAG_DOTRANGE: u16 = 336;
/// `TIFFTAG_YCBCRCOEFFICIENTS`
pub const TIFFTAG_YCBCRCOEFFICIENTS: u16 = 529;
/// `TIFFTAG_MATTEING` (pseudo-tag)
pub const TIFFTAG_MATTEING: u16 = 32995;
/// `TIFFTAG_DATATYPE` (pseudo-tag)
pub const TIFFTAG_DATATYPE: u16 = 32996;
/// `TIFFTAG_IMAGEDEPTH`
pub const TIFFTAG_IMAGEDEPTH: u16 = 32997;
/// `TIFFTAG_TILEDEPTH`
pub const TIFFTAG_TILEDEPTH: u16 = 32998;

/// Short alias: `TIFFTAG_BITSPERSAMPLE`.
pub const TAG_BITS_PER_SAMPLE: u16 = TIFFTAG_BITSPERSAMPLE;
/// Short alias: `TIFFTAG_SAMPLESPERPIXEL`.
pub const TAG_SAMPLES_PER_PIXEL: u16 = TIFFTAG_SAMPLESPERPIXEL;
/// Short alias: `TIFFTAG_COMPRESSION`.
pub const TAG_COMPRESSION: u16 = TIFFTAG_COMPRESSION;
/// Short alias: `TIFFTAG_PHOTOMETRIC`.
pub const TAG_PHOTOMETRIC: u16 = TIFFTAG_PHOTOMETRIC;
/// Short alias: `TIFFTAG_PLANARCONFIG`.
pub const TAG_PLANAR_CONFIG: u16 = TIFFTAG_PLANARCONFIG;
/// Short alias: `TIFFTAG_PREDICTOR`.
pub const TAG_PREDICTOR: u16 = TIFFTAG_PREDICTOR;

/// A decoded TIFF directory tag value.
#[derive(Debug, Clone, PartialEq)]
pub enum TagValue {
    /// Single unsigned 16-bit value (`TIFF_SHORT`).
    U16(u16),
    /// Single unsigned 32-bit value (`TIFF_LONG` / `TIFF_IFD`).
    U32(u32),
    /// Single unsigned 64-bit value (`TIFF_LONG8` / `TIFF_IFD8`).
    U64(u64),
    /// Single signed 16-bit value.
    I16(i16),
    /// Single signed 32-bit value.
    I32(i32),
    /// Single signed 64-bit value.
    I64(i64),
    /// Single 32-bit float (also used for `TIFF_RATIONAL` reads).
    F32(f32),
    /// Single 64-bit float (also used for `TIFF_SRATIONAL` reads).
    F64(f64),
    /// NUL-terminated ASCII string, without the terminator.
    Ascii(String),
    /// Two `u16`s (e.g. `PageNumber`, `YCbCrSubsampling`).
    U16Pair(u16, u16),
    /// Two `f32`s (e.g. `WhitePoint` when read as floats).
    F32Pair(f32, f32),
    /// Six `f32`s (e.g. `ReferenceBlackWhite`).
    F32Six([f32; 6]),
    /// Byte array.
    U8Slice(Vec<u8>),
    /// `u16` array.
    U16Slice(Vec<u16>),
    /// `u32` array.
    U32Slice(Vec<u32>),
    /// `u64` array.
    U64Slice(Vec<u64>),
    /// `f32` array.
    F32Slice(Vec<f32>),
    /// `f64` array.
    F64Slice(Vec<f64>),
    /// Three parallel `u16` arrays (`TransferFunction` planes).
    ThreeU16(Vec<u16>, Vec<u16>, Vec<u16>),
}

impl TagValue {
    /// Interpret as a `u16`, accepting integer scalars and the first
    /// element of integer slices.
    pub fn as_u16(&self) -> Option<u16> {
        match self {
            Self::U16(v) => Some(*v),
            Self::U32(v) => u16::try_from(*v).ok(),
            Self::U64(v) => u16::try_from(*v).ok(),
            Self::I16(v) => u16::try_from(*v).ok(),
            Self::I32(v) => u16::try_from(*v).ok(),
            Self::I64(v) => u64::try_from(*v).ok().and_then(|x| u16::try_from(x).ok()),
            Self::U16Slice(s) => s.first().copied(),
            Self::U32Slice(s) => s.first().and_then(|v| u16::try_from(*v).ok()),
            Self::U64Slice(s) => s.first().and_then(|v| u16::try_from(*v).ok()),
            Self::U8Slice(s) => s.first().copied().map(u16::from),
            _ => None,
        }
    }

    /// The `idx`-th element for per-sample arrays, or the scalar value
    /// when the tag is stored scalar-wise.
    pub fn as_u16_at(&self, idx: usize) -> Option<u16> {
        match self {
            Self::U16Slice(s) => s.get(idx).copied(),
            Self::U32Slice(s) => s.get(idx).and_then(|v| u16::try_from(*v).ok()),
            Self::U8Slice(s) => s.get(idx).copied().map(u16::from),
            _ => self.as_u16(),
        }
    }

    /// Interpret as a `u32` where possible.
    pub fn as_u32(&self) -> Option<u32> {
        match self {
            Self::U16(v) => Some(u32::from(*v)),
            Self::U32(v) => Some(*v),
            Self::U64(v) => u32::try_from(*v).ok(),
            Self::I16(v) => u32::try_from(*v).ok(),
            Self::I32(v) => u32::try_from(*v).ok(),
            Self::I64(v) => u32::try_from(*v).ok(),
            Self::U16Slice(s) => s.first().copied().map(u32::from),
            Self::U32Slice(s) => s.first().copied(),
            Self::U64Slice(s) => s.first().and_then(|v| u32::try_from(*v).ok()),
            _ => None,
        }
    }

    /// Interpret as a `u64` where possible.
    pub fn as_u64(&self) -> Option<u64> {
        match self {
            Self::U16(v) => Some(u64::from(*v)),
            Self::U32(v) => Some(u64::from(*v)),
            Self::U64(v) => Some(*v),
            Self::I16(v) => u64::try_from(*v).ok(),
            Self::I32(v) => u64::try_from(*v).ok(),
            Self::I64(v) => u64::try_from(*v).ok(),
            Self::U64Slice(s) => s.first().copied(),
            _ => self.as_u32().map(u64::from),
        }
    }

    /// Interpret as `f64` (floats and rationals-read-as-double).
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Self::F32(v) => Some(f64::from(*v)),
            Self::F64(v) => Some(*v),
            Self::F32Slice(s) => s.first().map(|v| f64::from(*v)),
            Self::F64Slice(s) => s.first().copied(),
            _ => None,
        }
    }

    /// Interpret as an `(u16, u16)` pair.
    pub fn as_pair(&self) -> Option<(u16, u16)> {
        match self {
            Self::U16Pair(a, b) => Some((*a, *b)),
            Self::U16Slice(s) if s.len() >= 2 => Some((s[0], s[1])),
            Self::U32Slice(s) if s.len() >= 2 => {
                Some((u16::try_from(s[0]).ok()?, u16::try_from(s[1]).ok()?))
            }
            _ => None,
        }
    }

    /// The ASCII string, if this value is ASCII.
    pub fn as_ascii(&self) -> Option<&str> {
        match self {
            Self::Ascii(s) => Some(s),
            _ => None,
        }
    }

    /// Interpret as a signed `i64` where possible.
    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Self::I16(v) => Some(i64::from(*v)),
            Self::I32(v) => Some(i64::from(*v)),
            Self::I64(v) => Some(*v),
            Self::U16(v) => Some(i64::from(*v)),
            Self::U32(v) => Some(i64::from(*v)),
            Self::U64(v) => i64::try_from(*v).ok(),
            Self::U16Slice(s) => s.first().map(|&v| i64::from(v)),
            Self::U32Slice(s) => s.first().map(|&v| i64::from(v as i32)),
            Self::U64Slice(s) => s.first().copied().map(|v| v as i64),
            _ => None,
        }
    }

    /// Interpret integer scalar or slice values as `Vec<u64>`.
    pub fn as_u64_slice(&self) -> Option<Vec<u64>> {
        match self {
            Self::U8Slice(s) => Some(s.iter().map(|&x| u64::from(x)).collect()),
            Self::U16(v) => Some(vec![u64::from(*v)]),
            Self::U32(v) => Some(vec![u64::from(*v)]),
            Self::U64(v) => Some(vec![*v]),
            Self::U16Pair(a, b) => Some(vec![u64::from(*a), u64::from(*b)]),
            Self::U16Slice(s) => Some(s.iter().map(|&x| u64::from(x)).collect()),
            Self::U32Slice(s) => Some(s.iter().map(|&x| u64::from(x)).collect()),
            Self::U64Slice(s) => Some(s.clone()),
            _ => None,
        }
    }
}

/// One directory's decoded tags, with `TIFFGetFieldDefaulted` lookup.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct IfdTagMap {
    values: BTreeMap<u16, TagValue>,
}

impl IfdTagMap {
    /// An empty tag map.
    pub fn new() -> Self {
        Self::default()
    }

    /// Build from an existing map.
    pub fn from_map(values: BTreeMap<u16, TagValue>) -> Self {
        Self { values }
    }
}

impl IfdTagMap {
    /// Insert (or replace) a tag value; returns the previous value.
    pub fn insert(&mut self, tag: u16, value: TagValue) -> Option<TagValue> {
        self.values.insert(tag, value)
    }

    /// Stored value for `tag`, if present.
    pub fn get(&self, tag: u16) -> Option<&TagValue> {
        self.values.get(&tag)
    }

    /// Whether `tag` is present.
    pub fn contains(&self, tag: u16) -> bool {
        self.values.contains_key(&tag)
    }

    /// Remove and return the stored value for `tag`, if any.
    pub fn remove(&mut self, tag: u16) -> Option<TagValue> {
        self.values.remove(&tag)
    }

    /// Number of stored tags.
    pub fn len(&self) -> usize {
        self.values.len()
    }

    /// Whether no tags are stored.
    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    /// Iterate `(tag, value)` pairs in tag order.
    pub fn iter(&self) -> impl Iterator<Item = (&u16, &TagValue)> {
        self.values.iter()
    }

    /// Stored value interpreted as `u16`.
    pub fn get_u16(&self, tag: u16) -> Option<u16> {
        self.values.get(&tag).and_then(TagValue::as_u16)
    }

    /// Stored value interpreted as `u32`.
    pub fn get_u32(&self, tag: u16) -> Option<u32> {
        self.values.get(&tag).and_then(TagValue::as_u32)
    }

    /// Stored value interpreted as a pair.
    pub fn get_pair(&self, tag: u16) -> Option<(u16, u16)> {
        self.values.get(&tag).and_then(TagValue::as_pair)
    }

    fn u16_at_or(&self, tag: u16, idx: usize, default: u16) -> u16 {
        self.values
            .get(&tag)
            .and_then(|v| v.as_u16_at(idx))
            .unwrap_or(default)
    }

    /// `BitsPerSample` (default `1`).
    pub fn bits_per_sample(&self) -> u16 {
        self.u16_at_or(TIFFTAG_BITSPERSAMPLE, 0, 1)
    }

    /// `BitsPerSample` for `sample` (default `1`).
    pub fn bits_per_sample_at(&self, sample: usize) -> u16 {
        self.u16_at_or(TIFFTAG_BITSPERSAMPLE, sample, 1)
    }

    /// `SamplesPerPixel` (default `1`).
    pub fn samples_per_pixel(&self) -> u16 {
        self.u16_at_or(TIFFTAG_SAMPLESPERPIXEL, 0, 1)
    }

    /// `Compression` (default `1`, i.e. none).
    pub fn compression(&self) -> u16 {
        self.u16_at_or(TIFFTAG_COMPRESSION, 0, 1)
    }

    /// `PhotometricInterpretation` (default `1`).
    pub fn photometric(&self) -> u16 {
        self.u16_at_or(TIFFTAG_PHOTOMETRIC, 0, 1)
    }

    /// `PlanarConfiguration` (default `1`, contiguous).
    pub fn planar_config(&self) -> u16 {
        self.u16_at_or(TIFFTAG_PLANARCONFIG, 0, 1)
    }

    /// `FillOrder` (default `1`).
    pub fn fill_order(&self) -> u16 {
        self.u16_at_or(TIFFTAG_FILLORDER, 0, 1)
    }

    /// `Orientation` (default `1`).
    pub fn orientation(&self) -> u16 {
        self.u16_at_or(TIFFTAG_ORIENTATION, 0, 1)
    }

/// Map obsolete SGI `DataType` (tag 32996) values to `SampleFormat` (tag 339).
pub fn map_sgi_datatype_to_sample_format(sgi_dt: u16) -> u16 {
    match sgi_dt {
        0 => 4, // VOID
        1 => 2, // INT
        2 => 1, // UINT
        3 => 3, // IEEEFP
        _ => 1,
    }
}

/// `SampleFormat` for `sample` (default `1`, checking obsolete SGI `DataType` tag `32996` when absent).
    pub fn sample_format_at(&self, sample: usize) -> u16 {
        if let Some(v) = self.values.get(&TIFFTAG_SAMPLEFORMAT) {
            return v.as_u16_at(sample).unwrap_or(1);
        }
        if let Some(sgi_dt) = self.get_u16(TIFFTAG_DATATYPE) {
            return Self::map_sgi_datatype_to_sample_format(sgi_dt);
        }
        1
    }

    /// `SampleFormat` of sample 0 (default `1`).
    pub fn sample_format(&self) -> u16 {
        self.sample_format_at(0)
    }

    /// `Threshholding` (default `1`).
    pub fn threshholding(&self) -> u16 {
        self.u16_at_or(TIFFTAG_THRESHHOLDING, 0, 1)
    }

    /// `MinSampleValue` for `sample` (default `0`).
    pub fn min_sample_value_at(&self, sample: usize) -> u16 {
        self.u16_at_or(TIFFTAG_MINSAMPLEVALUE, sample, 0)
    }

    /// Default for `MaxSampleValue`: `(1 << bps) - 1`, capped at `65535`.
    pub fn max_sample_value_default(bits_per_sample: u16) -> u16 {
        if bits_per_sample >= 16 {
            u16::MAX
        } else {
            ((1u32 << bits_per_sample) - 1) as u16
        }
    }

    /// `MaxSampleValue` for `sample`: stored value, else
    /// `(1 << bps) - 1` capped at `65535`.
    pub fn max_sample_value_at(&self, sample: usize) -> u16 {
        match self.values.get(&TIFFTAG_MAXSAMPLEVALUE) {
            Some(v) => v
                .as_u16_at(sample)
                .unwrap_or_else(|| Self::max_sample_value_default(self.bits_per_sample_at(sample))),
            None => Self::max_sample_value_default(self.bits_per_sample_at(sample)),
        }
    }

    /// `ResolutionUnit` (default `2`, inch).
    pub fn resolution_unit(&self) -> u16 {
        self.u16_at_or(TIFFTAG_RESOLUTIONUNIT, 0, 2)
    }

    /// `YCbCrSubsampling` (default `(2, 2)`).
    pub fn ycbcr_subsampling(&self) -> (u16, u16) {
        self.get_pair(TIFFTAG_YCBCRSUBSAMPLING).unwrap_or((2, 2))
    }

    /// `YCbCrPositioning` (default `1`).
    pub fn ycbcr_positioning(&self) -> u16 {
        self.u16_at_or(TIFFTAG_YCBCRPOSITIONING, 0, 1)
    }

    /// `PageNumber` (default `(0, 0)`).
    pub fn page_number(&self) -> (u16, u16) {
        self.get_pair(TIFFTAG_PAGENUMBER).unwrap_or((0, 0))
    }

    /// `Predictor` with defaulting: stored value if present, else `1`
    /// only when the compression codec is predictor-capable.
    pub fn predictor(&self) -> Option<u16> {
        if let Some(v) = self.get_u16(TIFFTAG_PREDICTOR) {
            return Some(v);
        }
        if is_predictor_capable(self.compression()) {
            Some(1)
        } else {
            None
        }
    }

    /// Alias for [`IfdTagMap::predictor`].
    pub fn predictor_defaulted(&self) -> Option<u16> {
        self.predictor()
    }

    /// `TIFFGetFieldDefaulted` equivalent: stored value if present,
    /// else the tag's default, else `None`.
    pub fn get_defaulted(&self, tag: u16) -> Option<TagValue> {
        if let Some(v) = self.values.get(&tag) {
            return Some(v.clone());
        }
        let value = match tag {
            TIFFTAG_BITSPERSAMPLE => TagValue::U16(self.bits_per_sample()),
            TIFFTAG_SAMPLESPERPIXEL => TagValue::U16(self.samples_per_pixel()),
            TIFFTAG_COMPRESSION => TagValue::U16(self.compression()),
            TIFFTAG_PHOTOMETRIC => TagValue::U16(self.photometric()),
            TIFFTAG_PLANARCONFIG => TagValue::U16(self.planar_config()),
            TIFFTAG_FILLORDER => TagValue::U16(self.fill_order()),
            TIFFTAG_ORIENTATION => TagValue::U16(self.orientation()),
            TIFFTAG_SAMPLEFORMAT => TagValue::U16(self.sample_format()),
            TIFFTAG_THRESHHOLDING => TagValue::U16(self.threshholding()),
            TIFFTAG_MINSAMPLEVALUE => TagValue::U16(self.min_sample_value_at(0)),
            TIFFTAG_MAXSAMPLEVALUE => TagValue::U16(self.max_sample_value_at(0)),
            TIFFTAG_RESOLUTIONUNIT => TagValue::U16(self.resolution_unit()),
            TIFFTAG_YCBCRSUBSAMPLING => {
                let (h, v) = self.ycbcr_subsampling();
                TagValue::U16Pair(h, v)
            }
            TIFFTAG_YCBCRPOSITIONING => TagValue::U16(self.ycbcr_positioning()),
            TIFFTAG_PAGENUMBER => {
                let (a, b) = self.page_number();
                TagValue::U16Pair(a, b)
            }
            TIFFTAG_PREDICTOR => TagValue::U16(self.predictor()?),
            TIFFTAG_SUBFILETYPE => TagValue::U32(self.get_u32(TIFFTAG_SUBFILETYPE).unwrap_or(0)),
            TIFFTAG_ROWSPERSTRIP => {
                TagValue::U32(self.get_u32(TIFFTAG_ROWSPERSTRIP).unwrap_or(u32::MAX))
            }
            TIFFTAG_EXTRASAMPLES => TagValue::U16Slice(Vec::new()),
            TIFFTAG_MATTEING => {
                let first = self
                    .values
                    .get(&TIFFTAG_EXTRASAMPLES)
                    .and_then(|v| v.as_u16_at(0));
                let count = match self.values.get(&TIFFTAG_EXTRASAMPLES) {
                    Some(TagValue::U16Slice(v)) => v.len(),
                    Some(_) => 1,
                    None => 0,
                };
                TagValue::U16(if count == 1 && first == Some(1) { 1 } else { 0 })
            }
            TIFFTAG_TILEDEPTH => {
                TagValue::U32(self.get_u32(TIFFTAG_TILEDEPTH).unwrap_or(1))
            }
            TIFFTAG_IMAGEDEPTH => {
                TagValue::U32(self.get_u32(TIFFTAG_IMAGEDEPTH).unwrap_or(1))
            }
            TIFFTAG_DATATYPE => TagValue::U16(self.sample_format().saturating_sub(1)),
            TIFFTAG_DOTRANGE => {
                let bps = self.bits_per_sample();
                let hi = if bps == 0 {
                    0
                } else if bps <= 16 {
                    ((1u32 << bps) - 1) as u16
                } else {
                    u16::MAX
                };
                TagValue::U16Pair(0, hi)
            }
            TIFFTAG_INKSET => TagValue::U16(1),
            TIFFTAG_NUMBEROFINKS => TagValue::U16(self.get_u16(TIFFTAG_NUMBEROFINKS).unwrap_or(4)),
            TIFFTAG_YCBCRCOEFFICIENTS => {
                TagValue::F32Slice(vec![0.299, 0.587, 0.114])
            }
            TIFFTAG_WHITEPOINT => {
                let (x0, y0, z0) = (96.4250f32, 100.0f32, 82.4680f32);
                let sum = x0 + y0 + z0;
                TagValue::F32Pair(x0 / sum, y0 / sum)
            }
            TIFFTAG_TRANSFERFUNCTION => {
                let bps = self.bits_per_sample();
                if bps > 24 {
                    return None;
                }
                let n = 1usize << bps;
                let mut curve = Vec::with_capacity(n);
                curve.push(0u16);
                for i in 1..n {
                    let t = i as f64 / (n as f64 - 1.0);
                    curve.push((65535.0 * t.powf(2.2) + 0.5).floor() as u16);
                }
                let extras_len = match self.values.get(&TIFFTAG_EXTRASAMPLES) {
                    Some(TagValue::U16Slice(v)) => v.len() as u16,
                    Some(_) => 1,
                    None => 0,
                };
                if self.samples_per_pixel().saturating_sub(extras_len) > 1 {
                    TagValue::ThreeU16(curve.clone(), curve.clone(), curve)
                } else {
                    TagValue::ThreeU16(curve, Vec::new(), Vec::new())
                }
            }
            TIFFTAG_REFERENCEBLACKWHITE => {
                if self.photometric() == 6 {
                    TagValue::F32Six([0.0, 255.0, 128.0, 255.0, 128.0, 255.0])
                } else {
                    let bps = self.bits_per_sample();
                    let hi = if bps >= 64 {
                        u64::MAX as f32
                    } else {
                        ((1u64 << bps) - 1) as f32
                    };
                    TagValue::F32Six([0.0, hi, 0.0, hi, 0.0, hi])
                }
            }
            _ => return None,
        };
        Some(value)
    }

    /// Alias for [`IfdTagMap::get_defaulted`].
    pub fn get_with_default(&self, tag: u16) -> Option<TagValue> {
        self.get_defaulted(tag)
    }
}

impl FromIterator<(u16, TagValue)> for IfdTagMap {
    fn from_iter<T: IntoIterator<Item = (u16, TagValue)>>(iter: T) -> Self {
        Self {
            values: iter.into_iter().collect(),
        }
    }
}

impl IntoIterator for IfdTagMap {
    type Item = (u16, TagValue);
    type IntoIter = std::collections::btree_map::IntoIter<u16, TagValue>;

    fn into_iter(self) -> Self::IntoIter {
        self.values.into_iter()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map_with(pairs: &[(u16, TagValue)]) -> IfdTagMap {
        pairs.iter().cloned().collect()
    }

    #[test]
    fn scalar_defaults_on_empty_map() {
        let m = IfdTagMap::new();
        assert_eq!(m.bits_per_sample(), 1);
        assert_eq!(m.samples_per_pixel(), 1);
        assert_eq!(m.compression(), 1);
        assert_eq!(m.photometric(), 1);
        assert_eq!(m.planar_config(), 1);
        assert_eq!(m.fill_order(), 1);
        assert_eq!(m.orientation(), 1);
        assert_eq!(m.sample_format(), 1);
        assert_eq!(m.sample_format_at(2), 1);
        assert_eq!(m.threshholding(), 1);
        assert_eq!(m.min_sample_value_at(0), 0);
        assert_eq!(m.max_sample_value_at(0), 1);
        assert_eq!(m.resolution_unit(), 2);
        assert_eq!(m.ycbcr_subsampling(), (2, 2));
        assert_eq!(m.ycbcr_positioning(), 1);
        assert_eq!(m.page_number(), (0, 0));
        assert_eq!(m.predictor(), None);
        assert_eq!(m.get_defaulted(TIFFTAG_PREDICTOR), None);
        assert_eq!(m.get_defaulted(TIFFTAG_IMAGEWIDTH), None);
        assert_eq!(
            m.get_defaulted(TIFFTAG_BITSPERSAMPLE),
            Some(TagValue::U16(1))
        );
        assert_eq!(
            m.get_defaulted(TIFFTAG_YCBCRSUBSAMPLING),
            Some(TagValue::U16Pair(2, 2))
        );
        assert_eq!(
            m.get_defaulted(TIFFTAG_PAGENUMBER),
            Some(TagValue::U16Pair(0, 0))
        );
    }

    #[test]
    fn stored_values_win() {
        let m = map_with(&[
            (TIFFTAG_BITSPERSAMPLE, TagValue::U16(8)),
            (TIFFTAG_SAMPLESPERPIXEL, TagValue::U16(3)),
            (TIFFTAG_COMPRESSION, TagValue::U16(5)),
            (TIFFTAG_RESOLUTIONUNIT, TagValue::U16(3)),
            (TIFFTAG_PAGENUMBER, TagValue::U16Pair(4, 9)),
            (TIFFTAG_YCBCRSUBSAMPLING, TagValue::U16Pair(2, 1)),
        ]);
        assert_eq!(m.bits_per_sample(), 8);
        assert_eq!(m.max_sample_value_at(0), 255);
        assert_eq!(m.samples_per_pixel(), 3);
        assert_eq!(m.resolution_unit(), 3);
        assert_eq!(m.page_number(), (4, 9));
        assert_eq!(m.ycbcr_subsampling(), (2, 1));
        assert_eq!(m.predictor(), Some(1));
        assert_eq!(m.get_defaulted(TIFFTAG_PREDICTOR), Some(TagValue::U16(1)));
    }

    #[test]
    fn max_sample_value_formula() {
        assert_eq!(IfdTagMap::max_sample_value_default(0), 0);
        assert_eq!(IfdTagMap::max_sample_value_default(1), 1);
        assert_eq!(IfdTagMap::max_sample_value_default(8), 255);
        assert_eq!(IfdTagMap::max_sample_value_default(12), 4095);
        assert_eq!(IfdTagMap::max_sample_value_default(16), 65535);
        assert_eq!(IfdTagMap::max_sample_value_default(32), 65535);
        let m = map_with(&[
            (TIFFTAG_BITSPERSAMPLE, TagValue::U16Slice(vec![8, 16, 4])),
            (TIFFTAG_MAXSAMPLEVALUE, TagValue::U16Slice(vec![100, 200])),
        ]);
        assert_eq!(m.bits_per_sample_at(1), 16);
        assert_eq!(m.max_sample_value_at(0), 100);
        assert_eq!(m.max_sample_value_at(1), 200);
        assert_eq!(m.max_sample_value_at(2), 15);
    }

    #[test]
    fn predictor_only_for_capable_codecs() {
        let m = map_with(&[
            (TIFFTAG_COMPRESSION, TagValue::U16(1)),
            (TIFFTAG_PREDICTOR, TagValue::U16(2)),
        ]);
        assert_eq!(m.predictor(), Some(2));
        let m2 = map_with(&[(TIFFTAG_COMPRESSION, TagValue::U16(7))]);
        assert_eq!(m2.predictor(), None);
        for scheme in [32946u16, 8, 50000, 34925] {
            let mm = map_with(&[(TIFFTAG_COMPRESSION, TagValue::U16(scheme))]);
            assert_eq!(mm.predictor(), Some(1), "scheme {scheme}");
        }
    }

    #[test]
    fn tag_value_conversions() {
        assert_eq!(TagValue::U32(70000).as_u16(), None);
        assert_eq!(TagValue::U32(42).as_u16(), Some(42));
        assert_eq!(TagValue::U16Slice(vec![9, 8]).as_u16_at(1), Some(8));
        assert_eq!(TagValue::U16Pair(2, 1).as_pair(), Some((2, 1)));
        assert_eq!(TagValue::Ascii("hi".into()).as_ascii(), Some("hi"));
        assert_eq!(TagValue::F32Six([0.0; 6]).as_pair(), None);
        assert_eq!(TagValue::U64(1 << 40).as_u32(), None);
        assert_eq!(TagValue::F64(2.5).as_f64(), Some(2.5));
    }

    #[test]
    fn map_insert_remove_iter() {
        let mut m = IfdTagMap::new();
        assert!(m.is_empty());
        m.insert(TIFFTAG_IMAGEWIDTH, TagValue::U32(640));
        m.insert(TIFFTAG_IMAGELENGTH, TagValue::U32(480));
        assert_eq!(m.len(), 2);
        assert_eq!(m.get_u32(TIFFTAG_IMAGEWIDTH), Some(640));
        let tags: Vec<u16> = m.iter().map(|(t, _)| *t).collect();
        assert_eq!(tags, vec![256, 257]);
        assert_eq!(m.remove(TIFFTAG_IMAGEWIDTH), Some(TagValue::U32(640)));
        assert!(!m.contains(TIFFTAG_IMAGEWIDTH));
    }

    #[test]
    fn datatype_32996_maps_sample_format() {
        for (dt, expected) in [(0u16, 4u16), (1, 2), (2, 1), (3, 3), (9, 1)] {
            let m = map_with(&[(TIFFTAG_DATATYPE, TagValue::U16(dt))]);
            assert_eq!(m.sample_format(), expected);
            assert_eq!(m.get_defaulted(TIFFTAG_SAMPLEFORMAT), Some(TagValue::U16(expected)));
        }
        let explicit = map_with(&[
            (TIFFTAG_DATATYPE, TagValue::U16(0)),
            (TIFFTAG_SAMPLEFORMAT, TagValue::U16(3)),
        ]);
        assert_eq!(explicit.sample_format(), 3);
    }
}

//! TIFF field registry: data types, set/get accessor kinds, and the
//! standard field table (libtiff's `tiffFields[]`, `exifFields[]` and
//! `gpsFields[]` from `tif_dirinfo.c`, plus the Predictor and JPEG
//! codec fields).

use std::sync::Arc;

use crate::error::TiffCoreError;

/// TIFF data type codes (`TIFFDataType` in `tiff.h`, values `1..=18`,
/// plus the `0` placeholder/wildcard).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u16)]
pub enum TiffDataType {
    /// Placeholder / wildcard (`TIFF_NOTYPE` / `TIFF_ANY`, both `0`).
    Any = 0,
    /// 8-bit unsigned integer (`TIFF_BYTE`).
    Byte = 1,
    /// 8-bit bytes w/ last byte null (`TIFF_ASCII`).
    Ascii = 2,
    /// 16-bit unsigned integer (`TIFF_SHORT`).
    Short = 3,
    /// 32-bit unsigned integer (`TIFF_LONG`).
    Long = 4,
    /// 64-bit unsigned fraction (`TIFF_RATIONAL`).
    Rational = 5,
    /// 8-bit signed integer (`TIFF_SBYTE`).
    Sbyte = 6,
    /// 8-bit untyped data (`TIFF_UNDEFINED`).
    Undefined = 7,
    /// 16-bit signed integer (`TIFF_SSHORT`).
    Sshort = 8,
    /// 32-bit signed integer (`TIFF_SLONG`).
    Slong = 9,
    /// 64-bit signed fraction (`TIFF_SRATIONAL`).
    Srational = 10,
    /// 32-bit IEEE floating point (`TIFF_FLOAT`).
    Float = 11,
    /// 64-bit IEEE floating point (`TIFF_DOUBLE`).
    Double = 12,
    /// 32-bit unsigned integer, IFD offset (`TIFF_IFD`).
    Ifd = 13,
    /// BigTIFF 64-bit unsigned integer (`TIFF_LONG8`).
    Long8 = 16,
    /// BigTIFF 64-bit signed integer (`TIFF_SLONG8`).
    Slong8 = 17,
    /// BigTIFF 64-bit unsigned integer, IFD offset (`TIFF_IFD8`).
    Ifd8 = 18,
}

impl TiffDataType {
    /// Numeric TIFF code (`0` for `Any`, `1..=18` otherwise).
    pub fn to_u16(self) -> u16 {
        self as u16
    }

    /// Alias for [`TiffDataType::to_u16`].
    pub fn as_u16(self) -> u16 {
        self.to_u16()
    }

    /// Decode a numeric TIFF code.
    pub fn from_u16(value: u16) -> Option<Self> {
        match value {
            0 => Some(Self::Any),
            1 => Some(Self::Byte),
            2 => Some(Self::Ascii),
            3 => Some(Self::Short),
            4 => Some(Self::Long),
            5 => Some(Self::Rational),
            6 => Some(Self::Sbyte),
            7 => Some(Self::Undefined),
            8 => Some(Self::Sshort),
            9 => Some(Self::Slong),
            10 => Some(Self::Srational),
            11 => Some(Self::Float),
            12 => Some(Self::Double),
            13 => Some(Self::Ifd),
            16 => Some(Self::Long8),
            17 => Some(Self::Slong8),
            18 => Some(Self::Ifd8),
            _ => None,
        }
    }

    /// Width in bytes of one value of this type.
    pub fn width(self) -> u32 {
        data_width(self)
    }
}

impl TryFrom<u16> for TiffDataType {
    type Error = TiffCoreError;

    fn try_from(value: u16) -> Result<Self, Self::Error> {
        Self::from_u16(value).ok_or(TiffCoreError::InvalidDataType(value))
    }
}

/// Width in bytes of one value of `data_type` (`0` for `Any`).
pub fn data_width(data_type: TiffDataType) -> u32 {
    match data_type {
        TiffDataType::Any => 0,
        TiffDataType::Byte
        | TiffDataType::Ascii
        | TiffDataType::Sbyte
        | TiffDataType::Undefined => 1,
        TiffDataType::Short | TiffDataType::Sshort => 2,
        TiffDataType::Long
        | TiffDataType::Slong
        | TiffDataType::Float
        | TiffDataType::Ifd => 4,
        TiffDataType::Rational
        | TiffDataType::Srational
        | TiffDataType::Double
        | TiffDataType::Long8
        | TiffDataType::Slong8
        | TiffDataType::Ifd8 => 8,
    }
}

/// Set/get accessor kind (`TIFFSetGetFieldType`, values `0..=51`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u16)]
pub enum TiffSetGetFieldType {
    /// `TIFF_SETGET_UNDEFINED` (0).
    Undefined = 0,
    /// `TIFF_SETGET_ASCII` (1).
    Ascii = 1,
    /// `TIFF_SETGET_UINT8` (2).
    Uint8 = 2,
    /// `TIFF_SETGET_SINT8` (3).
    Sint8 = 3,
    /// `TIFF_SETGET_UINT16` (4).
    Uint16 = 4,
    /// `TIFF_SETGET_SINT16` (5).
    Sint16 = 5,
    /// `TIFF_SETGET_UINT32` (6).
    Uint32 = 6,
    /// `TIFF_SETGET_SINT32` (7).
    Sint32 = 7,
    /// `TIFF_SETGET_UINT64` (8).
    Uint64 = 8,
    /// `TIFF_SETGET_SINT64` (9).
    Sint64 = 9,
    /// `TIFF_SETGET_FLOAT` (10).
    Float = 10,
    /// `TIFF_SETGET_DOUBLE` (11).
    Double = 11,
    /// `TIFF_SETGET_IFD8` (12).
    Ifd8 = 12,
    /// `TIFF_SETGET_INT` (13).
    Int = 13,
    /// `TIFF_SETGET_UINT16_PAIR` (14).
    Uint16Pair = 14,
    /// `TIFF_SETGET_C0_ASCII` (15).
    C0Ascii = 15,
    /// `TIFF_SETGET_C0_UINT8` (16).
    C0Uint8 = 16,
    /// `TIFF_SETGET_C0_SINT8` (17).
    C0Sint8 = 17,
    /// `TIFF_SETGET_C0_UINT16` (18).
    C0Uint16 = 18,
    /// `TIFF_SETGET_C0_SINT16` (19).
    C0Sint16 = 19,
    /// `TIFF_SETGET_C0_UINT32` (20).
    C0Uint32 = 20,
    /// `TIFF_SETGET_C0_SINT32` (21).
    C0Sint32 = 21,
    /// `TIFF_SETGET_C0_UINT64` (22).
    C0Uint64 = 22,
    /// `TIFF_SETGET_C0_SINT64` (23).
    C0Sint64 = 23,
    /// `TIFF_SETGET_C0_FLOAT` (24).
    C0Float = 24,
    /// `TIFF_SETGET_C0_DOUBLE` (25).
    C0Double = 25,
    /// `TIFF_SETGET_C0_IFD8` (26).
    C0Ifd8 = 26,
    /// `TIFF_SETGET_C16_ASCII` (27).
    C16Ascii = 27,
    /// `TIFF_SETGET_C16_UINT8` (28).
    C16Uint8 = 28,
    /// `TIFF_SETGET_C16_SINT8` (29).
    C16Sint8 = 29,
    /// `TIFF_SETGET_C16_UINT16` (30).
    C16Uint16 = 30,
    /// `TIFF_SETGET_C16_SINT16` (31).
    C16Sint16 = 31,
    /// `TIFF_SETGET_C16_UINT32` (32).
    C16Uint32 = 32,
    /// `TIFF_SETGET_C16_SINT32` (33).
    C16Sint32 = 33,
    /// `TIFF_SETGET_C16_UINT64` (34).
    C16Uint64 = 34,
    /// `TIFF_SETGET_C16_SINT64` (35).
    C16Sint64 = 35,
    /// `TIFF_SETGET_C16_FLOAT` (36).
    C16Float = 36,
    /// `TIFF_SETGET_C16_DOUBLE` (37).
    C16Double = 37,
    /// `TIFF_SETGET_C16_IFD8` (38).
    C16Ifd8 = 38,
    /// `TIFF_SETGET_C32_ASCII` (39).
    C32Ascii = 39,
    /// `TIFF_SETGET_C32_UINT8` (40).
    C32Uint8 = 40,
    /// `TIFF_SETGET_C32_SINT8` (41).
    C32Sint8 = 41,
    /// `TIFF_SETGET_C32_UINT16` (42).
    C32Uint16 = 42,
    /// `TIFF_SETGET_C32_SINT16` (43).
    C32Sint16 = 43,
    /// `TIFF_SETGET_C32_UINT32` (44).
    C32Uint32 = 44,
    /// `TIFF_SETGET_C32_SINT32` (45).
    C32Sint32 = 45,
    /// `TIFF_SETGET_C32_UINT64` (46).
    C32Uint64 = 46,
    /// `TIFF_SETGET_C32_SINT64` (47).
    C32Sint64 = 47,
    /// `TIFF_SETGET_C32_FLOAT` (48).
    C32Float = 48,
    /// `TIFF_SETGET_C32_DOUBLE` (49).
    C32Double = 49,
    /// `TIFF_SETGET_C32_IFD8` (50).
    C32Ifd8 = 50,
    /// `TIFF_SETGET_OTHER` (51).
    Other = 51,
}

impl TiffSetGetFieldType {
    /// Numeric code (`0..=51`).
    pub fn to_u16(self) -> u16 {
        self as u16
    }

    /// Alias for [`TiffSetGetFieldType::to_u16`].
    pub fn as_u16(self) -> u16 {
        self.to_u16()
    }

    /// Decode a numeric code.
    pub fn from_u16(value: u16) -> Option<Self> {
        Some(match value {
            0 => Self::Undefined,
            1 => Self::Ascii,
            2 => Self::Uint8,
            3 => Self::Sint8,
            4 => Self::Uint16,
            5 => Self::Sint16,
            6 => Self::Uint32,
            7 => Self::Sint32,
            8 => Self::Uint64,
            9 => Self::Sint64,
            10 => Self::Float,
            11 => Self::Double,
            12 => Self::Ifd8,
            13 => Self::Int,
            14 => Self::Uint16Pair,
            15 => Self::C0Ascii,
            16 => Self::C0Uint8,
            17 => Self::C0Sint8,
            18 => Self::C0Uint16,
            19 => Self::C0Sint16,
            20 => Self::C0Uint32,
            21 => Self::C0Sint32,
            22 => Self::C0Uint64,
            23 => Self::C0Sint64,
            24 => Self::C0Float,
            25 => Self::C0Double,
            26 => Self::C0Ifd8,
            27 => Self::C16Ascii,
            28 => Self::C16Uint8,
            29 => Self::C16Sint8,
            30 => Self::C16Uint16,
            31 => Self::C16Sint16,
            32 => Self::C16Uint32,
            33 => Self::C16Sint32,
            34 => Self::C16Uint64,
            35 => Self::C16Sint64,
            36 => Self::C16Float,
            37 => Self::C16Double,
            38 => Self::C16Ifd8,
            39 => Self::C32Ascii,
            40 => Self::C32Uint8,
            41 => Self::C32Sint8,
            42 => Self::C32Uint16,
            43 => Self::C32Sint16,
            44 => Self::C32Uint32,
            45 => Self::C32Sint32,
            46 => Self::C32Uint64,
            47 => Self::C32Sint64,
            48 => Self::C32Float,
            49 => Self::C32Double,
            50 => Self::C32Ifd8,
            51 => Self::Other,
            _ => return None,
        })
    }
}

/// One registered TIFF field (libtiff's `TIFFField`, minus the
/// internal field-bit and sub-array pointers).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FieldInfo {
    /// Tag code (`ttag_t`, `uint32_t` in libtiff so pseudo-tags > 65535 fit).
    pub tag: u32,
    /// Read count: `>= 0` fixed, `-1` variable, `-2` per-sample,
    /// `-3` pass-count (count stored in the value itself).
    pub read_count: i32,
    /// Write count, same conventions as `read_count`.
    pub write_count: i32,
    /// Value data type.
    pub field_type: TiffDataType,
    /// Set/get accessor kind.
    pub setget: TiffSetGetFieldType,
    /// Whether the count is passed (count is an argument / in-band).
    pub pass_count: bool,
    /// Whether the field may be changed after being set.
    pub ok_to_change: bool,
    /// Field name as in libtiff (e.g. `"ImageWidth"`).
    pub name: &'static str,
}

impl FieldInfo {
    /// Create a field descriptor.
    #[allow(clippy::too_many_arguments)]
    pub const fn new(
        tag: u32,
        read_count: i32,
        write_count: i32,
        field_type: TiffDataType,
        setget: TiffSetGetFieldType,
        pass_count: bool,
        ok_to_change: bool,
        name: &'static str,
    ) -> Self {
        Self {
            tag,
            read_count,
            write_count,
            field_type,
            setget,
            pass_count,
            ok_to_change,
            name,
        }
    }

    /// Bytes per value for this field's type.
    pub fn data_width(&self) -> u32 {
        data_width(self.field_type)
    }
}

/// All standard fields: `tiffFields[]` + `exifFields[]` + `gpsFields[]`
/// from `tif_dirinfo.c`, followed by the Predictor and JPEG codec
/// fields (`predictFields[]`, `jpegFields[]`, `ojpegFields[]`).
pub static STANDARD_FIELDS: &[FieldInfo] = &[
        FieldInfo { tag: 254, read_count: 1, write_count: 1, field_type: TiffDataType::Long, setget: TiffSetGetFieldType::Uint32, pass_count: false, ok_to_change: true, name: "SubfileType" }, // TIFFTAG_SUBFILETYPE [tiffFields]
    FieldInfo { tag: 255, read_count: 1, write_count: 1, field_type: TiffDataType::Short, setget: TiffSetGetFieldType::Undefined, pass_count: false, ok_to_change: true, name: "OldSubfileType" }, // TIFFTAG_OSUBFILETYPE [tiffFields]
    FieldInfo { tag: 256, read_count: 1, write_count: 1, field_type: TiffDataType::Long, setget: TiffSetGetFieldType::Uint32, pass_count: false, ok_to_change: false, name: "ImageWidth" }, // TIFFTAG_IMAGEWIDTH [tiffFields]
    FieldInfo { tag: 257, read_count: 1, write_count: 1, field_type: TiffDataType::Long, setget: TiffSetGetFieldType::Uint32, pass_count: false, ok_to_change: true, name: "ImageLength" }, // TIFFTAG_IMAGELENGTH [tiffFields]
    FieldInfo { tag: 258, read_count: 1, write_count: 1, field_type: TiffDataType::Short, setget: TiffSetGetFieldType::Uint16, pass_count: false, ok_to_change: false, name: "BitsPerSample" }, // TIFFTAG_BITSPERSAMPLE [tiffFields]
    FieldInfo { tag: 259, read_count: 1, write_count: 1, field_type: TiffDataType::Short, setget: TiffSetGetFieldType::Uint16, pass_count: false, ok_to_change: false, name: "Compression" }, // TIFFTAG_COMPRESSION [tiffFields]
    FieldInfo { tag: 262, read_count: 1, write_count: 1, field_type: TiffDataType::Short, setget: TiffSetGetFieldType::Uint16, pass_count: false, ok_to_change: false, name: "PhotometricInterpretation" }, // TIFFTAG_PHOTOMETRIC [tiffFields]
    FieldInfo { tag: 263, read_count: 1, write_count: 1, field_type: TiffDataType::Short, setget: TiffSetGetFieldType::Uint16, pass_count: false, ok_to_change: true, name: "Threshholding" }, // TIFFTAG_THRESHHOLDING [tiffFields]
    FieldInfo { tag: 264, read_count: 1, write_count: 1, field_type: TiffDataType::Short, setget: TiffSetGetFieldType::Uint16, pass_count: false, ok_to_change: true, name: "CellWidth" }, // TIFFTAG_CELLWIDTH [tiffFields]
    FieldInfo { tag: 265, read_count: 1, write_count: 1, field_type: TiffDataType::Short, setget: TiffSetGetFieldType::Uint16, pass_count: false, ok_to_change: true, name: "CellLength" }, // TIFFTAG_CELLLENGTH [tiffFields]
    FieldInfo { tag: 266, read_count: 1, write_count: 1, field_type: TiffDataType::Short, setget: TiffSetGetFieldType::Uint16, pass_count: false, ok_to_change: false, name: "FillOrder" }, // TIFFTAG_FILLORDER [tiffFields]
    FieldInfo { tag: 269, read_count: -1, write_count: -1, field_type: TiffDataType::Ascii, setget: TiffSetGetFieldType::Ascii, pass_count: false, ok_to_change: true, name: "DocumentName" }, // TIFFTAG_DOCUMENTNAME [tiffFields]
    FieldInfo { tag: 270, read_count: -1, write_count: -1, field_type: TiffDataType::Ascii, setget: TiffSetGetFieldType::Ascii, pass_count: false, ok_to_change: true, name: "ImageDescription" }, // TIFFTAG_IMAGEDESCRIPTION [tiffFields]
    FieldInfo { tag: 271, read_count: -1, write_count: -1, field_type: TiffDataType::Ascii, setget: TiffSetGetFieldType::Ascii, pass_count: false, ok_to_change: true, name: "Make" }, // TIFFTAG_MAKE [tiffFields]
    FieldInfo { tag: 272, read_count: -1, write_count: -1, field_type: TiffDataType::Ascii, setget: TiffSetGetFieldType::Ascii, pass_count: false, ok_to_change: true, name: "Model" }, // TIFFTAG_MODEL [tiffFields]
    FieldInfo { tag: 273, read_count: -1, write_count: -1, field_type: TiffDataType::Long8, setget: TiffSetGetFieldType::Undefined, pass_count: false, ok_to_change: false, name: "StripOffsets" }, // TIFFTAG_STRIPOFFSETS [tiffFields]
    FieldInfo { tag: 274, read_count: 1, write_count: 1, field_type: TiffDataType::Short, setget: TiffSetGetFieldType::Uint16, pass_count: false, ok_to_change: false, name: "Orientation" }, // TIFFTAG_ORIENTATION [tiffFields]
    FieldInfo { tag: 277, read_count: 1, write_count: 1, field_type: TiffDataType::Short, setget: TiffSetGetFieldType::Uint16, pass_count: false, ok_to_change: false, name: "SamplesPerPixel" }, // TIFFTAG_SAMPLESPERPIXEL [tiffFields]
    FieldInfo { tag: 278, read_count: 1, write_count: 1, field_type: TiffDataType::Long, setget: TiffSetGetFieldType::Uint32, pass_count: false, ok_to_change: false, name: "RowsPerStrip" }, // TIFFTAG_ROWSPERSTRIP [tiffFields]
    FieldInfo { tag: 279, read_count: -1, write_count: -1, field_type: TiffDataType::Long8, setget: TiffSetGetFieldType::Undefined, pass_count: false, ok_to_change: false, name: "StripByteCounts" }, // TIFFTAG_STRIPBYTECOUNTS [tiffFields]
    FieldInfo { tag: 280, read_count: -2, write_count: -1, field_type: TiffDataType::Short, setget: TiffSetGetFieldType::Uint16, pass_count: false, ok_to_change: true, name: "MinSampleValue" }, // TIFFTAG_MINSAMPLEVALUE [tiffFields]
    FieldInfo { tag: 281, read_count: -2, write_count: -1, field_type: TiffDataType::Short, setget: TiffSetGetFieldType::Uint16, pass_count: false, ok_to_change: true, name: "MaxSampleValue" }, // TIFFTAG_MAXSAMPLEVALUE [tiffFields]
    FieldInfo { tag: 282, read_count: 1, write_count: 1, field_type: TiffDataType::Rational, setget: TiffSetGetFieldType::Float, pass_count: false, ok_to_change: true, name: "XResolution" }, // TIFFTAG_XRESOLUTION [tiffFields]
    FieldInfo { tag: 283, read_count: 1, write_count: 1, field_type: TiffDataType::Rational, setget: TiffSetGetFieldType::Float, pass_count: false, ok_to_change: true, name: "YResolution" }, // TIFFTAG_YRESOLUTION [tiffFields]
    FieldInfo { tag: 284, read_count: 1, write_count: 1, field_type: TiffDataType::Short, setget: TiffSetGetFieldType::Uint16, pass_count: false, ok_to_change: false, name: "PlanarConfiguration" }, // TIFFTAG_PLANARCONFIG [tiffFields]
    FieldInfo { tag: 285, read_count: -1, write_count: -1, field_type: TiffDataType::Ascii, setget: TiffSetGetFieldType::Ascii, pass_count: false, ok_to_change: true, name: "PageName" }, // TIFFTAG_PAGENAME [tiffFields]
    FieldInfo { tag: 286, read_count: 1, write_count: 1, field_type: TiffDataType::Rational, setget: TiffSetGetFieldType::Float, pass_count: false, ok_to_change: true, name: "XPosition" }, // TIFFTAG_XPOSITION [tiffFields]
    FieldInfo { tag: 287, read_count: 1, write_count: 1, field_type: TiffDataType::Rational, setget: TiffSetGetFieldType::Float, pass_count: false, ok_to_change: true, name: "YPosition" }, // TIFFTAG_YPOSITION [tiffFields]
    FieldInfo { tag: 288, read_count: -1, write_count: -1, field_type: TiffDataType::Long8, setget: TiffSetGetFieldType::Undefined, pass_count: false, ok_to_change: false, name: "FreeOffsets" }, // TIFFTAG_FREEOFFSETS [tiffFields]
    FieldInfo { tag: 289, read_count: -1, write_count: -1, field_type: TiffDataType::Long8, setget: TiffSetGetFieldType::Undefined, pass_count: false, ok_to_change: false, name: "FreeByteCounts" }, // TIFFTAG_FREEBYTECOUNTS [tiffFields]
    FieldInfo { tag: 290, read_count: 1, write_count: 1, field_type: TiffDataType::Short, setget: TiffSetGetFieldType::Undefined, pass_count: false, ok_to_change: true, name: "GrayResponseUnit" }, // TIFFTAG_GRAYRESPONSEUNIT [tiffFields]
    FieldInfo { tag: 291, read_count: -1, write_count: -1, field_type: TiffDataType::Short, setget: TiffSetGetFieldType::Undefined, pass_count: false, ok_to_change: true, name: "GrayResponseCurve" }, // TIFFTAG_GRAYRESPONSECURVE [tiffFields]
    FieldInfo { tag: 292, read_count: 1, write_count: 1, field_type: TiffDataType::Long, setget: TiffSetGetFieldType::Uint32, pass_count: false, ok_to_change: false, name: "Group3Options" }, // TIFFTAG_GROUP3OPTIONS [fax3Fields]
    FieldInfo { tag: 293, read_count: 1, write_count: 1, field_type: TiffDataType::Long, setget: TiffSetGetFieldType::Uint32, pass_count: false, ok_to_change: false, name: "Group4Options" }, // TIFFTAG_GROUP4OPTIONS [fax4Fields]
    FieldInfo { tag: 296, read_count: 1, write_count: 1, field_type: TiffDataType::Short, setget: TiffSetGetFieldType::Uint16, pass_count: false, ok_to_change: true, name: "ResolutionUnit" }, // TIFFTAG_RESOLUTIONUNIT [tiffFields]
    FieldInfo { tag: 297, read_count: 2, write_count: 2, field_type: TiffDataType::Short, setget: TiffSetGetFieldType::Uint16Pair, pass_count: false, ok_to_change: true, name: "PageNumber" }, // TIFFTAG_PAGENUMBER [tiffFields]
    FieldInfo { tag: 300, read_count: 1, write_count: 1, field_type: TiffDataType::Short, setget: TiffSetGetFieldType::Undefined, pass_count: false, ok_to_change: true, name: "ColorResponseUnit" }, // TIFFTAG_COLORRESPONSEUNIT [tiffFields]
    FieldInfo { tag: 301, read_count: -1, write_count: -1, field_type: TiffDataType::Short, setget: TiffSetGetFieldType::Other, pass_count: false, ok_to_change: true, name: "TransferFunction" }, // TIFFTAG_TRANSFERFUNCTION [tiffFields]
    FieldInfo { tag: 305, read_count: -1, write_count: -1, field_type: TiffDataType::Ascii, setget: TiffSetGetFieldType::Ascii, pass_count: false, ok_to_change: true, name: "Software" }, // TIFFTAG_SOFTWARE [tiffFields]
    FieldInfo { tag: 306, read_count: 20, write_count: 20, field_type: TiffDataType::Ascii, setget: TiffSetGetFieldType::Ascii, pass_count: false, ok_to_change: true, name: "DateTime" }, // TIFFTAG_DATETIME [tiffFields]
    FieldInfo { tag: 315, read_count: -1, write_count: -1, field_type: TiffDataType::Ascii, setget: TiffSetGetFieldType::Ascii, pass_count: false, ok_to_change: true, name: "Artist" }, // TIFFTAG_ARTIST [tiffFields]
    FieldInfo { tag: 316, read_count: -1, write_count: -1, field_type: TiffDataType::Ascii, setget: TiffSetGetFieldType::Ascii, pass_count: false, ok_to_change: true, name: "HostComputer" }, // TIFFTAG_HOSTCOMPUTER [tiffFields]
    FieldInfo { tag: 318, read_count: 2, write_count: 2, field_type: TiffDataType::Rational, setget: TiffSetGetFieldType::C0Float, pass_count: false, ok_to_change: true, name: "WhitePoint" }, // TIFFTAG_WHITEPOINT [tiffFields]
    FieldInfo { tag: 319, read_count: 6, write_count: 6, field_type: TiffDataType::Rational, setget: TiffSetGetFieldType::C0Float, pass_count: false, ok_to_change: true, name: "PrimaryChromaticities" }, // TIFFTAG_PRIMARYCHROMATICITIES [tiffFields]
    FieldInfo { tag: 320, read_count: -1, write_count: -1, field_type: TiffDataType::Short, setget: TiffSetGetFieldType::Other, pass_count: false, ok_to_change: true, name: "ColorMap" }, // TIFFTAG_COLORMAP [tiffFields]
    FieldInfo { tag: 321, read_count: 2, write_count: 2, field_type: TiffDataType::Short, setget: TiffSetGetFieldType::Uint16Pair, pass_count: false, ok_to_change: true, name: "HalftoneHints" }, // TIFFTAG_HALFTONEHINTS [tiffFields]
    FieldInfo { tag: 322, read_count: 1, write_count: 1, field_type: TiffDataType::Long, setget: TiffSetGetFieldType::Uint32, pass_count: false, ok_to_change: false, name: "TileWidth" }, // TIFFTAG_TILEWIDTH [tiffFields]
    FieldInfo { tag: 323, read_count: 1, write_count: 1, field_type: TiffDataType::Long, setget: TiffSetGetFieldType::Uint32, pass_count: false, ok_to_change: false, name: "TileLength" }, // TIFFTAG_TILELENGTH [tiffFields]
    FieldInfo { tag: 324, read_count: -1, write_count: 1, field_type: TiffDataType::Long8, setget: TiffSetGetFieldType::Undefined, pass_count: false, ok_to_change: false, name: "TileOffsets" }, // TIFFTAG_TILEOFFSETS [tiffFields]
    FieldInfo { tag: 325, read_count: -1, write_count: 1, field_type: TiffDataType::Long8, setget: TiffSetGetFieldType::Undefined, pass_count: false, ok_to_change: false, name: "TileByteCounts" }, // TIFFTAG_TILEBYTECOUNTS [tiffFields]
    FieldInfo { tag: 330, read_count: -1, write_count: -1, field_type: TiffDataType::Ifd8, setget: TiffSetGetFieldType::C16Ifd8, pass_count: true, ok_to_change: true, name: "SubIFD" }, // TIFFTAG_SUBIFD [tiffFields]
    FieldInfo { tag: 332, read_count: 1, write_count: 1, field_type: TiffDataType::Short, setget: TiffSetGetFieldType::Uint16, pass_count: false, ok_to_change: false, name: "InkSet" }, // TIFFTAG_INKSET [tiffFields]
    FieldInfo { tag: 333, read_count: -1, write_count: -1, field_type: TiffDataType::Ascii, setget: TiffSetGetFieldType::C16Ascii, pass_count: true, ok_to_change: true, name: "InkNames" }, // TIFFTAG_INKNAMES [tiffFields]
    FieldInfo { tag: 334, read_count: 1, write_count: 1, field_type: TiffDataType::Short, setget: TiffSetGetFieldType::Uint16, pass_count: false, ok_to_change: true, name: "NumberOfInks" }, // TIFFTAG_NUMBEROFINKS [tiffFields]
    FieldInfo { tag: 336, read_count: 2, write_count: 2, field_type: TiffDataType::Short, setget: TiffSetGetFieldType::Uint16Pair, pass_count: false, ok_to_change: false, name: "DotRange" }, // TIFFTAG_DOTRANGE [tiffFields]
    FieldInfo { tag: 337, read_count: -1, write_count: -1, field_type: TiffDataType::Ascii, setget: TiffSetGetFieldType::Ascii, pass_count: false, ok_to_change: true, name: "TargetPrinter" }, // TIFFTAG_TARGETPRINTER [tiffFields]
    FieldInfo { tag: 338, read_count: -1, write_count: -1, field_type: TiffDataType::Short, setget: TiffSetGetFieldType::C16Uint16, pass_count: true, ok_to_change: false, name: "ExtraSamples" }, // TIFFTAG_EXTRASAMPLES [tiffFields]
    FieldInfo { tag: 339, read_count: -1, write_count: -1, field_type: TiffDataType::Short, setget: TiffSetGetFieldType::Uint16, pass_count: false, ok_to_change: false, name: "SampleFormat" }, // TIFFTAG_SAMPLEFORMAT [tiffFields]
    FieldInfo { tag: 340, read_count: -2, write_count: -1, field_type: TiffDataType::Any, setget: TiffSetGetFieldType::Double, pass_count: false, ok_to_change: true, name: "SMinSampleValue" }, // TIFFTAG_SMINSAMPLEVALUE [tiffFields]
    FieldInfo { tag: 341, read_count: -2, write_count: -1, field_type: TiffDataType::Any, setget: TiffSetGetFieldType::Double, pass_count: false, ok_to_change: true, name: "SMaxSampleValue" }, // TIFFTAG_SMAXSAMPLEVALUE [tiffFields]
    FieldInfo { tag: 343, read_count: -3, write_count: -3, field_type: TiffDataType::Byte, setget: TiffSetGetFieldType::C32Uint8, pass_count: true, ok_to_change: false, name: "ClipPath" }, // TIFFTAG_CLIPPATH [tiffFields]
    FieldInfo { tag: 344, read_count: 1, write_count: 1, field_type: TiffDataType::Long, setget: TiffSetGetFieldType::Uint32, pass_count: false, ok_to_change: false, name: "XClipPathUnits" }, // TIFFTAG_XCLIPPATHUNITS [tiffFields]
    FieldInfo { tag: 345, read_count: 1, write_count: 1, field_type: TiffDataType::Long, setget: TiffSetGetFieldType::Uint32, pass_count: false, ok_to_change: false, name: "YClipPathUnits" }, // TIFFTAG_YCLIPPATHUNITS [tiffFields]
    FieldInfo { tag: 529, read_count: 3, write_count: 3, field_type: TiffDataType::Rational, setget: TiffSetGetFieldType::C0Float, pass_count: false, ok_to_change: false, name: "YCbCrCoefficients" }, // TIFFTAG_YCBCRCOEFFICIENTS [tiffFields]
    FieldInfo { tag: 530, read_count: 2, write_count: 2, field_type: TiffDataType::Short, setget: TiffSetGetFieldType::Uint16Pair, pass_count: false, ok_to_change: false, name: "YCbCrSubsampling" }, // TIFFTAG_YCBCRSUBSAMPLING [tiffFields]
    FieldInfo { tag: 531, read_count: 1, write_count: 1, field_type: TiffDataType::Short, setget: TiffSetGetFieldType::Uint16, pass_count: false, ok_to_change: false, name: "YCbCrPositioning" }, // TIFFTAG_YCBCRPOSITIONING [tiffFields]
    FieldInfo { tag: 532, read_count: 6, write_count: 6, field_type: TiffDataType::Rational, setget: TiffSetGetFieldType::C0Float, pass_count: false, ok_to_change: true, name: "ReferenceBlackWhite" }, // TIFFTAG_REFERENCEBLACKWHITE [tiffFields]
    FieldInfo { tag: 700, read_count: -3, write_count: -3, field_type: TiffDataType::Byte, setget: TiffSetGetFieldType::C32Uint8, pass_count: true, ok_to_change: true, name: "XMLPacket" }, // TIFFTAG_XMLPACKET [tiffFields]
    FieldInfo { tag: 32995, read_count: 1, write_count: 1, field_type: TiffDataType::Short, setget: TiffSetGetFieldType::Uint16, pass_count: false, ok_to_change: false, name: "Matteing" }, // TIFFTAG_MATTEING [tiffFields]
    FieldInfo { tag: 32996, read_count: -2, write_count: -1, field_type: TiffDataType::Short, setget: TiffSetGetFieldType::Uint16, pass_count: false, ok_to_change: false, name: "DataType" }, // TIFFTAG_DATATYPE [tiffFields]
    FieldInfo { tag: 32997, read_count: 1, write_count: 1, field_type: TiffDataType::Long, setget: TiffSetGetFieldType::Uint32, pass_count: false, ok_to_change: false, name: "ImageDepth" }, // TIFFTAG_IMAGEDEPTH [tiffFields]
    FieldInfo { tag: 32998, read_count: 1, write_count: 1, field_type: TiffDataType::Long, setget: TiffSetGetFieldType::Uint32, pass_count: false, ok_to_change: false, name: "TileDepth" }, // TIFFTAG_TILEDEPTH [tiffFields]
    FieldInfo { tag: 33300, read_count: 1, write_count: 1, field_type: TiffDataType::Long, setget: TiffSetGetFieldType::Uint32, pass_count: false, ok_to_change: true, name: "ImageFullWidth" }, // TIFFTAG_PIXAR_IMAGEFULLWIDTH [tiffFields]
    FieldInfo { tag: 33301, read_count: 1, write_count: 1, field_type: TiffDataType::Long, setget: TiffSetGetFieldType::Uint32, pass_count: false, ok_to_change: true, name: "ImageFullLength" }, // TIFFTAG_PIXAR_IMAGEFULLLENGTH [tiffFields]
    FieldInfo { tag: 33302, read_count: -1, write_count: -1, field_type: TiffDataType::Ascii, setget: TiffSetGetFieldType::Ascii, pass_count: false, ok_to_change: true, name: "TextureFormat" }, // TIFFTAG_PIXAR_TEXTUREFORMAT [tiffFields]
    FieldInfo { tag: 33303, read_count: -1, write_count: -1, field_type: TiffDataType::Ascii, setget: TiffSetGetFieldType::Ascii, pass_count: false, ok_to_change: true, name: "TextureWrapModes" }, // TIFFTAG_PIXAR_WRAPMODES [tiffFields]
    FieldInfo { tag: 33304, read_count: 1, write_count: 1, field_type: TiffDataType::Float, setget: TiffSetGetFieldType::Float, pass_count: false, ok_to_change: true, name: "FieldOfViewCotangent" }, // TIFFTAG_PIXAR_FOVCOT [tiffFields]
    FieldInfo { tag: 33305, read_count: 16, write_count: 16, field_type: TiffDataType::Float, setget: TiffSetGetFieldType::C0Float, pass_count: false, ok_to_change: true, name: "MatrixWorldToScreen" }, // TIFFTAG_PIXAR_MATRIX_WORLDTOSCREEN [tiffFields]
    FieldInfo { tag: 33306, read_count: 16, write_count: 16, field_type: TiffDataType::Float, setget: TiffSetGetFieldType::C0Float, pass_count: false, ok_to_change: true, name: "MatrixWorldToCamera" }, // TIFFTAG_PIXAR_MATRIX_WORLDTOCAMERA [tiffFields]
    FieldInfo { tag: 33432, read_count: -1, write_count: -1, field_type: TiffDataType::Ascii, setget: TiffSetGetFieldType::Ascii, pass_count: false, ok_to_change: true, name: "Copyright" }, // TIFFTAG_COPYRIGHT [tiffFields]
    FieldInfo { tag: 33723, read_count: -3, write_count: -3, field_type: TiffDataType::Undefined, setget: TiffSetGetFieldType::C32Uint8, pass_count: true, ok_to_change: true, name: "RichTIFFIPTC" }, // TIFFTAG_RICHTIFFIPTC [tiffFields]
    FieldInfo { tag: 34377, read_count: -3, write_count: -3, field_type: TiffDataType::Byte, setget: TiffSetGetFieldType::C32Uint8, pass_count: true, ok_to_change: true, name: "Photoshop" }, // TIFFTAG_PHOTOSHOP [tiffFields]
    FieldInfo { tag: 34665, read_count: 1, write_count: 1, field_type: TiffDataType::Long8, setget: TiffSetGetFieldType::Uint64, pass_count: false, ok_to_change: true, name: "EXIFIFDOffset" }, // TIFFTAG_EXIFIFD [tiffFields]
    FieldInfo { tag: 34675, read_count: -3, write_count: -3, field_type: TiffDataType::Undefined, setget: TiffSetGetFieldType::C32Uint8, pass_count: true, ok_to_change: true, name: "ICC Profile" }, // TIFFTAG_ICCPROFILE [tiffFields]
    FieldInfo { tag: 34853, read_count: 1, write_count: 1, field_type: TiffDataType::Long8, setget: TiffSetGetFieldType::Uint64, pass_count: false, ok_to_change: true, name: "GPSIFDOffset" }, // TIFFTAG_GPSIFD [tiffFields]
    FieldInfo { tag: 34908, read_count: 1, write_count: 1, field_type: TiffDataType::Long, setget: TiffSetGetFieldType::Uint32, pass_count: false, ok_to_change: true, name: "FaxRecvParams" }, // TIFFTAG_FAXRECVPARAMS [tiffFields]
    FieldInfo { tag: 34909, read_count: -1, write_count: -1, field_type: TiffDataType::Ascii, setget: TiffSetGetFieldType::Ascii, pass_count: false, ok_to_change: true, name: "FaxSubAddress" }, // TIFFTAG_FAXSUBADDRESS [tiffFields]
    FieldInfo { tag: 34910, read_count: 1, write_count: 1, field_type: TiffDataType::Long, setget: TiffSetGetFieldType::Uint32, pass_count: false, ok_to_change: true, name: "FaxRecvTime" }, // TIFFTAG_FAXRECVTIME [tiffFields]
    FieldInfo { tag: 34911, read_count: -1, write_count: -1, field_type: TiffDataType::Ascii, setget: TiffSetGetFieldType::Ascii, pass_count: false, ok_to_change: true, name: "FaxDcs" }, // TIFFTAG_FAXDCS [tiffFields]
    FieldInfo { tag: 37439, read_count: 1, write_count: 1, field_type: TiffDataType::Double, setget: TiffSetGetFieldType::Double, pass_count: false, ok_to_change: false, name: "StoNits" }, // TIFFTAG_STONITS [tiffFields]
    FieldInfo { tag: 37724, read_count: -3, write_count: -3, field_type: TiffDataType::Undefined, setget: TiffSetGetFieldType::C32Uint8, pass_count: true, ok_to_change: true, name: "Adobe Photoshop Document Data Block" }, // TIFFTAG_IMAGESOURCEDATA [tiffFields]
    FieldInfo { tag: 40965, read_count: 1, write_count: 1, field_type: TiffDataType::Ifd8, setget: TiffSetGetFieldType::Ifd8, pass_count: false, ok_to_change: false, name: "InteroperabilityIFDOffset" }, // TIFFTAG_INTEROPERABILITYIFD [tiffFields]
    FieldInfo { tag: 50674, read_count: -3, write_count: -3, field_type: TiffDataType::Long, setget: TiffSetGetFieldType::C32Uint32, pass_count: true, ok_to_change: true, name: "LercParameters" }, // TIFFTAG_LERC_PARAMETERS [lercFields]
    FieldInfo { tag: 50706, read_count: 4, write_count: 4, field_type: TiffDataType::Byte, setget: TiffSetGetFieldType::C0Uint8, pass_count: false, ok_to_change: true, name: "DNGVersion" }, // TIFFTAG_DNGVERSION [tiffFields]
    FieldInfo { tag: 50707, read_count: 4, write_count: 4, field_type: TiffDataType::Byte, setget: TiffSetGetFieldType::C0Uint8, pass_count: false, ok_to_change: true, name: "DNGBackwardVersion" }, // TIFFTAG_DNGBACKWARDVERSION [tiffFields]
    FieldInfo { tag: 50708, read_count: -1, write_count: -1, field_type: TiffDataType::Ascii, setget: TiffSetGetFieldType::Ascii, pass_count: false, ok_to_change: true, name: "UniqueCameraModel" }, // TIFFTAG_UNIQUECAMERAMODEL [tiffFields]
    FieldInfo { tag: 50709, read_count: -1, write_count: -1, field_type: TiffDataType::Byte, setget: TiffSetGetFieldType::C16Uint8, pass_count: true, ok_to_change: true, name: "LocalizedCameraModel" }, // TIFFTAG_LOCALIZEDCAMERAMODEL [tiffFields]
    FieldInfo { tag: 50710, read_count: -1, write_count: -1, field_type: TiffDataType::Byte, setget: TiffSetGetFieldType::C16Uint8, pass_count: true, ok_to_change: true, name: "CFAPlaneColor" }, // TIFFTAG_CFAPLANECOLOR [tiffFields]
    FieldInfo { tag: 50711, read_count: 1, write_count: 1, field_type: TiffDataType::Short, setget: TiffSetGetFieldType::Uint16, pass_count: false, ok_to_change: true, name: "CFALayout" }, // TIFFTAG_CFALAYOUT [tiffFields]
    FieldInfo { tag: 50712, read_count: -1, write_count: -1, field_type: TiffDataType::Short, setget: TiffSetGetFieldType::C16Uint16, pass_count: true, ok_to_change: true, name: "LinearizationTable" }, // TIFFTAG_LINEARIZATIONTABLE [tiffFields]
    FieldInfo { tag: 50713, read_count: 2, write_count: 2, field_type: TiffDataType::Short, setget: TiffSetGetFieldType::C0Uint16, pass_count: false, ok_to_change: true, name: "BlackLevelRepeatDim" }, // TIFFTAG_BLACKLEVELREPEATDIM [tiffFields]
    FieldInfo { tag: 50714, read_count: -1, write_count: -1, field_type: TiffDataType::Rational, setget: TiffSetGetFieldType::C16Float, pass_count: true, ok_to_change: true, name: "BlackLevel" }, // TIFFTAG_BLACKLEVEL [tiffFields]
    FieldInfo { tag: 50715, read_count: -1, write_count: -1, field_type: TiffDataType::Srational, setget: TiffSetGetFieldType::C16Float, pass_count: true, ok_to_change: true, name: "BlackLevelDeltaH" }, // TIFFTAG_BLACKLEVELDELTAH [tiffFields]
    FieldInfo { tag: 50716, read_count: -1, write_count: -1, field_type: TiffDataType::Srational, setget: TiffSetGetFieldType::C16Float, pass_count: true, ok_to_change: true, name: "BlackLevelDeltaV" }, // TIFFTAG_BLACKLEVELDELTAV [tiffFields]
    FieldInfo { tag: 50717, read_count: -1, write_count: -1, field_type: TiffDataType::Long, setget: TiffSetGetFieldType::C16Uint32, pass_count: true, ok_to_change: true, name: "WhiteLevel" }, // TIFFTAG_WHITELEVEL [tiffFields]
    FieldInfo { tag: 50718, read_count: 2, write_count: 2, field_type: TiffDataType::Rational, setget: TiffSetGetFieldType::C0Float, pass_count: false, ok_to_change: true, name: "DefaultScale" }, // TIFFTAG_DEFAULTSCALE [tiffFields]
    FieldInfo { tag: 50780, read_count: 1, write_count: 1, field_type: TiffDataType::Rational, setget: TiffSetGetFieldType::Float, pass_count: false, ok_to_change: true, name: "BestQualityScale" }, // TIFFTAG_BESTQUALITYSCALE [tiffFields]
    FieldInfo { tag: 50719, read_count: 2, write_count: 2, field_type: TiffDataType::Rational, setget: TiffSetGetFieldType::C0Float, pass_count: false, ok_to_change: true, name: "DefaultCropOrigin" }, // TIFFTAG_DEFAULTCROPORIGIN [tiffFields]
    FieldInfo { tag: 50720, read_count: 2, write_count: 2, field_type: TiffDataType::Rational, setget: TiffSetGetFieldType::C0Float, pass_count: false, ok_to_change: true, name: "DefaultCropSize" }, // TIFFTAG_DEFAULTCROPSIZE [tiffFields]
    FieldInfo { tag: 50721, read_count: -1, write_count: -1, field_type: TiffDataType::Srational, setget: TiffSetGetFieldType::C16Float, pass_count: true, ok_to_change: true, name: "ColorMatrix1" }, // TIFFTAG_COLORMATRIX1 [tiffFields]
    FieldInfo { tag: 50722, read_count: -1, write_count: -1, field_type: TiffDataType::Srational, setget: TiffSetGetFieldType::C16Float, pass_count: true, ok_to_change: true, name: "ColorMatrix2" }, // TIFFTAG_COLORMATRIX2 [tiffFields]
    FieldInfo { tag: 50723, read_count: -1, write_count: -1, field_type: TiffDataType::Srational, setget: TiffSetGetFieldType::C16Float, pass_count: true, ok_to_change: true, name: "CameraCalibration1" }, // TIFFTAG_CAMERACALIBRATION1 [tiffFields]
    FieldInfo { tag: 50724, read_count: -1, write_count: -1, field_type: TiffDataType::Srational, setget: TiffSetGetFieldType::C16Float, pass_count: true, ok_to_change: true, name: "CameraCalibration2" }, // TIFFTAG_CAMERACALIBRATION2 [tiffFields]
    FieldInfo { tag: 50725, read_count: -1, write_count: -1, field_type: TiffDataType::Srational, setget: TiffSetGetFieldType::C16Float, pass_count: true, ok_to_change: true, name: "ReductionMatrix1" }, // TIFFTAG_REDUCTIONMATRIX1 [tiffFields]
    FieldInfo { tag: 50726, read_count: -1, write_count: -1, field_type: TiffDataType::Srational, setget: TiffSetGetFieldType::C16Float, pass_count: true, ok_to_change: true, name: "ReductionMatrix2" }, // TIFFTAG_REDUCTIONMATRIX2 [tiffFields]
    FieldInfo { tag: 50727, read_count: -1, write_count: -1, field_type: TiffDataType::Rational, setget: TiffSetGetFieldType::C16Float, pass_count: true, ok_to_change: true, name: "AnalogBalance" }, // TIFFTAG_ANALOGBALANCE [tiffFields]
    FieldInfo { tag: 50728, read_count: -1, write_count: -1, field_type: TiffDataType::Rational, setget: TiffSetGetFieldType::C16Float, pass_count: true, ok_to_change: true, name: "AsShotNeutral" }, // TIFFTAG_ASSHOTNEUTRAL [tiffFields]
    FieldInfo { tag: 50729, read_count: 2, write_count: 2, field_type: TiffDataType::Rational, setget: TiffSetGetFieldType::C0Float, pass_count: false, ok_to_change: true, name: "AsShotWhiteXY" }, // TIFFTAG_ASSHOTWHITEXY [tiffFields]
    FieldInfo { tag: 50730, read_count: 1, write_count: 1, field_type: TiffDataType::Srational, setget: TiffSetGetFieldType::Float, pass_count: false, ok_to_change: true, name: "BaselineExposure" }, // TIFFTAG_BASELINEEXPOSURE [tiffFields]
    FieldInfo { tag: 50731, read_count: 1, write_count: 1, field_type: TiffDataType::Rational, setget: TiffSetGetFieldType::Float, pass_count: false, ok_to_change: true, name: "BaselineNoise" }, // TIFFTAG_BASELINENOISE [tiffFields]
    FieldInfo { tag: 50732, read_count: 1, write_count: 1, field_type: TiffDataType::Rational, setget: TiffSetGetFieldType::Float, pass_count: false, ok_to_change: true, name: "BaselineSharpness" }, // TIFFTAG_BASELINESHARPNESS [tiffFields]
    FieldInfo { tag: 50733, read_count: 1, write_count: 1, field_type: TiffDataType::Long, setget: TiffSetGetFieldType::Uint32, pass_count: false, ok_to_change: true, name: "BayerGreenSplit" }, // TIFFTAG_BAYERGREENSPLIT [tiffFields]
    FieldInfo { tag: 50734, read_count: 1, write_count: 1, field_type: TiffDataType::Rational, setget: TiffSetGetFieldType::Float, pass_count: false, ok_to_change: true, name: "LinearResponseLimit" }, // TIFFTAG_LINEARRESPONSELIMIT [tiffFields]
    FieldInfo { tag: 50735, read_count: -1, write_count: -1, field_type: TiffDataType::Ascii, setget: TiffSetGetFieldType::Ascii, pass_count: false, ok_to_change: true, name: "CameraSerialNumber" }, // TIFFTAG_CAMERASERIALNUMBER [tiffFields]
    FieldInfo { tag: 50736, read_count: 4, write_count: 4, field_type: TiffDataType::Rational, setget: TiffSetGetFieldType::C0Float, pass_count: false, ok_to_change: true, name: "LensInfo" }, // TIFFTAG_LENSINFO [tiffFields]
    FieldInfo { tag: 50737, read_count: 1, write_count: 1, field_type: TiffDataType::Rational, setget: TiffSetGetFieldType::Float, pass_count: false, ok_to_change: true, name: "ChromaBlurRadius" }, // TIFFTAG_CHROMABLURRADIUS [tiffFields]
    FieldInfo { tag: 50738, read_count: 1, write_count: 1, field_type: TiffDataType::Rational, setget: TiffSetGetFieldType::Float, pass_count: false, ok_to_change: true, name: "AntiAliasStrength" }, // TIFFTAG_ANTIALIASSTRENGTH [tiffFields]
    FieldInfo { tag: 50739, read_count: 1, write_count: 1, field_type: TiffDataType::Rational, setget: TiffSetGetFieldType::Float, pass_count: false, ok_to_change: true, name: "ShadowScale" }, // TIFFTAG_SHADOWSCALE [tiffFields]
    FieldInfo { tag: 50740, read_count: -1, write_count: -1, field_type: TiffDataType::Byte, setget: TiffSetGetFieldType::C16Uint8, pass_count: true, ok_to_change: true, name: "DNGPrivateData" }, // TIFFTAG_DNGPRIVATEDATA [tiffFields]
    FieldInfo { tag: 50741, read_count: 1, write_count: 1, field_type: TiffDataType::Short, setget: TiffSetGetFieldType::Uint16, pass_count: false, ok_to_change: true, name: "MakerNoteSafety" }, // TIFFTAG_MAKERNOTESAFETY [tiffFields]
    FieldInfo { tag: 50778, read_count: 1, write_count: 1, field_type: TiffDataType::Short, setget: TiffSetGetFieldType::Uint16, pass_count: false, ok_to_change: true, name: "CalibrationIlluminant1" }, // TIFFTAG_CALIBRATIONILLUMINANT1 [tiffFields]
    FieldInfo { tag: 50779, read_count: 1, write_count: 1, field_type: TiffDataType::Short, setget: TiffSetGetFieldType::Uint16, pass_count: false, ok_to_change: true, name: "CalibrationIlluminant2" }, // TIFFTAG_CALIBRATIONILLUMINANT2 [tiffFields]
    FieldInfo { tag: 50781, read_count: 16, write_count: 16, field_type: TiffDataType::Byte, setget: TiffSetGetFieldType::C0Uint8, pass_count: false, ok_to_change: true, name: "RawDataUniqueID" }, // TIFFTAG_RAWDATAUNIQUEID [tiffFields]
    FieldInfo { tag: 50827, read_count: -1, write_count: -1, field_type: TiffDataType::Byte, setget: TiffSetGetFieldType::C16Uint8, pass_count: true, ok_to_change: true, name: "OriginalRawFileName" }, // TIFFTAG_ORIGINALRAWFILENAME [tiffFields]
    FieldInfo { tag: 50828, read_count: -1, write_count: -1, field_type: TiffDataType::Undefined, setget: TiffSetGetFieldType::C16Uint8, pass_count: true, ok_to_change: true, name: "OriginalRawFileData" }, // TIFFTAG_ORIGINALRAWFILEDATA [tiffFields]
    FieldInfo { tag: 50829, read_count: 4, write_count: 4, field_type: TiffDataType::Long, setget: TiffSetGetFieldType::C0Uint32, pass_count: false, ok_to_change: true, name: "ActiveArea" }, // TIFFTAG_ACTIVEAREA [tiffFields]
    FieldInfo { tag: 50830, read_count: -1, write_count: -1, field_type: TiffDataType::Long, setget: TiffSetGetFieldType::C16Uint32, pass_count: true, ok_to_change: true, name: "MaskedAreas" }, // TIFFTAG_MASKEDAREAS [tiffFields]
    FieldInfo { tag: 50831, read_count: -1, write_count: -1, field_type: TiffDataType::Undefined, setget: TiffSetGetFieldType::C16Uint8, pass_count: true, ok_to_change: true, name: "AsShotICCProfile" }, // TIFFTAG_ASSHOTICCPROFILE [tiffFields]
    FieldInfo { tag: 50832, read_count: -1, write_count: -1, field_type: TiffDataType::Srational, setget: TiffSetGetFieldType::C16Float, pass_count: true, ok_to_change: true, name: "AsShotPreProfileMatrix" }, // TIFFTAG_ASSHOTPREPROFILEMATRIX [tiffFields]
    FieldInfo { tag: 50833, read_count: -1, write_count: -1, field_type: TiffDataType::Undefined, setget: TiffSetGetFieldType::C16Uint8, pass_count: true, ok_to_change: true, name: "CurrentICCProfile" }, // TIFFTAG_CURRENTICCPROFILE [tiffFields]
    FieldInfo { tag: 50834, read_count: -1, write_count: -1, field_type: TiffDataType::Srational, setget: TiffSetGetFieldType::C16Float, pass_count: true, ok_to_change: true, name: "CurrentPreProfileMatrix" }, // TIFFTAG_CURRENTPREPROFILEMATRIX [tiffFields]
    FieldInfo { tag: 33421, read_count: 2, write_count: 2, field_type: TiffDataType::Short, setget: TiffSetGetFieldType::C0Uint16, pass_count: false, ok_to_change: true, name: "EP CFARepeatPatternDim" }, // TIFFTAG_EP_CFAREPEATPATTERNDIM [tiffFields]
    FieldInfo { tag: 33422, read_count: -1, write_count: -1, field_type: TiffDataType::Byte, setget: TiffSetGetFieldType::C16Uint8, pass_count: true, ok_to_change: true, name: "EP CFAPattern" }, // TIFFTAG_EP_CFAPATTERN [tiffFields]
    FieldInfo { tag: 346, read_count: 1, write_count: 1, field_type: TiffDataType::Short, setget: TiffSetGetFieldType::Uint16, pass_count: false, ok_to_change: true, name: "Indexed" }, // TIFFTAG_INDEXED [tiffFields]
    FieldInfo { tag: 400, read_count: 1, write_count: 1, field_type: TiffDataType::Ifd8, setget: TiffSetGetFieldType::Ifd8, pass_count: false, ok_to_change: true, name: "GlobalParametersIFD" }, // TIFFTAG_GLOBALPARAMETERSIFD [tiffFields]
    FieldInfo { tag: 401, read_count: 1, write_count: 1, field_type: TiffDataType::Long, setget: TiffSetGetFieldType::Uint32, pass_count: false, ok_to_change: true, name: "ProfileType" }, // TIFFTAG_PROFILETYPE [tiffFields]
    FieldInfo { tag: 402, read_count: 1, write_count: 1, field_type: TiffDataType::Byte, setget: TiffSetGetFieldType::Uint8, pass_count: false, ok_to_change: true, name: "FaxProfile" }, // TIFFTAG_FAXPROFILE [tiffFields]
    FieldInfo { tag: 403, read_count: 1, write_count: 1, field_type: TiffDataType::Long, setget: TiffSetGetFieldType::Uint32, pass_count: false, ok_to_change: true, name: "CodingMethods" }, // TIFFTAG_CODINGMETHODS [tiffFields]
    FieldInfo { tag: 404, read_count: 4, write_count: 4, field_type: TiffDataType::Byte, setget: TiffSetGetFieldType::C0Uint8, pass_count: false, ok_to_change: true, name: "VersionYear" }, // TIFFTAG_VERSIONYEAR [tiffFields]
    FieldInfo { tag: 405, read_count: 1, write_count: 1, field_type: TiffDataType::Byte, setget: TiffSetGetFieldType::Uint8, pass_count: false, ok_to_change: true, name: "ModeNumber" }, // TIFFTAG_MODENUMBER [tiffFields]
    FieldInfo { tag: 433, read_count: -1, write_count: -1, field_type: TiffDataType::Srational, setget: TiffSetGetFieldType::C16Float, pass_count: true, ok_to_change: true, name: "Decode" }, // TIFFTAG_DECODE [tiffFields]
    FieldInfo { tag: 434, read_count: -1, write_count: -1, field_type: TiffDataType::Short, setget: TiffSetGetFieldType::C16Uint16, pass_count: true, ok_to_change: true, name: "ImageBaseColor" }, // TIFFTAG_IMAGEBASECOLOR [tiffFields]
    FieldInfo { tag: 435, read_count: 1, write_count: 1, field_type: TiffDataType::Long, setget: TiffSetGetFieldType::Uint32, pass_count: false, ok_to_change: true, name: "T82Options" }, // TIFFTAG_T82OPTIONS [tiffFields]
    FieldInfo { tag: 559, read_count: -1, write_count: -1, field_type: TiffDataType::Long, setget: TiffSetGetFieldType::C16Uint32, pass_count: true, ok_to_change: true, name: "StripRowCounts" }, // TIFFTAG_STRIPROWCOUNTS [tiffFields]
    FieldInfo { tag: 34732, read_count: 2, write_count: 2, field_type: TiffDataType::Long, setget: TiffSetGetFieldType::C0Uint32, pass_count: false, ok_to_change: true, name: "ImageLayer" }, // TIFFTAG_IMAGELAYER [tiffFields]
    FieldInfo { tag: 33434, read_count: 1, write_count: 1, field_type: TiffDataType::Rational, setget: TiffSetGetFieldType::Float, pass_count: false, ok_to_change: true, name: "ExposureTime" }, // EXIFTAG_EXPOSURETIME [exifFields]
    FieldInfo { tag: 33437, read_count: 1, write_count: 1, field_type: TiffDataType::Rational, setget: TiffSetGetFieldType::Float, pass_count: false, ok_to_change: true, name: "FNumber" }, // EXIFTAG_FNUMBER [exifFields]
    FieldInfo { tag: 34850, read_count: 1, write_count: 1, field_type: TiffDataType::Short, setget: TiffSetGetFieldType::Uint16, pass_count: false, ok_to_change: true, name: "ExposureProgram" }, // EXIFTAG_EXPOSUREPROGRAM [exifFields]
    FieldInfo { tag: 34852, read_count: -1, write_count: -1, field_type: TiffDataType::Ascii, setget: TiffSetGetFieldType::Ascii, pass_count: false, ok_to_change: true, name: "SpectralSensitivity" }, // EXIFTAG_SPECTRALSENSITIVITY [exifFields]
    FieldInfo { tag: 34855, read_count: -1, write_count: -1, field_type: TiffDataType::Short, setget: TiffSetGetFieldType::C16Uint16, pass_count: true, ok_to_change: true, name: "ISOSpeedRatings" }, // EXIFTAG_ISOSPEEDRATINGS [exifFields]
    FieldInfo { tag: 34856, read_count: -1, write_count: -1, field_type: TiffDataType::Undefined, setget: TiffSetGetFieldType::C16Uint8, pass_count: true, ok_to_change: true, name: "OptoelectricConversionFactor" }, // EXIFTAG_OECF [exifFields]
    FieldInfo { tag: 34864, read_count: 1, write_count: 1, field_type: TiffDataType::Short, setget: TiffSetGetFieldType::Uint16, pass_count: false, ok_to_change: true, name: "SensitivityType" }, // EXIFTAG_SENSITIVITYTYPE [exifFields]
    FieldInfo { tag: 34865, read_count: 1, write_count: 1, field_type: TiffDataType::Long, setget: TiffSetGetFieldType::Uint32, pass_count: false, ok_to_change: true, name: "StandardOutputSensitivity" }, // EXIFTAG_STANDARDOUTPUTSENSITIVITY [exifFields]
    FieldInfo { tag: 34866, read_count: 1, write_count: 1, field_type: TiffDataType::Long, setget: TiffSetGetFieldType::Uint32, pass_count: false, ok_to_change: true, name: "RecommendedExposureIndex" }, // EXIFTAG_RECOMMENDEDEXPOSUREINDEX [exifFields]
    FieldInfo { tag: 34867, read_count: 1, write_count: 1, field_type: TiffDataType::Long, setget: TiffSetGetFieldType::Uint32, pass_count: false, ok_to_change: true, name: "ISOSpeed" }, // EXIFTAG_ISOSPEED [exifFields]
    FieldInfo { tag: 34868, read_count: 1, write_count: 1, field_type: TiffDataType::Long, setget: TiffSetGetFieldType::Uint32, pass_count: false, ok_to_change: true, name: "ISOSpeedLatitudeyyy" }, // EXIFTAG_ISOSPEEDLATITUDEYYY [exifFields]
    FieldInfo { tag: 34869, read_count: 1, write_count: 1, field_type: TiffDataType::Long, setget: TiffSetGetFieldType::Uint32, pass_count: false, ok_to_change: true, name: "ISOSpeedLatitudezzz" }, // EXIFTAG_ISOSPEEDLATITUDEZZZ [exifFields]
    FieldInfo { tag: 36864, read_count: 4, write_count: 4, field_type: TiffDataType::Undefined, setget: TiffSetGetFieldType::C0Uint8, pass_count: false, ok_to_change: true, name: "ExifVersion" }, // EXIFTAG_EXIFVERSION [exifFields]
    FieldInfo { tag: 36867, read_count: 20, write_count: 20, field_type: TiffDataType::Ascii, setget: TiffSetGetFieldType::Ascii, pass_count: false, ok_to_change: true, name: "DateTimeOriginal" }, // EXIFTAG_DATETIMEORIGINAL [exifFields]
    FieldInfo { tag: 36868, read_count: 20, write_count: 20, field_type: TiffDataType::Ascii, setget: TiffSetGetFieldType::Ascii, pass_count: false, ok_to_change: true, name: "DateTimeDigitized" }, // EXIFTAG_DATETIMEDIGITIZED [exifFields]
    FieldInfo { tag: 36880, read_count: 7, write_count: 7, field_type: TiffDataType::Ascii, setget: TiffSetGetFieldType::Ascii, pass_count: false, ok_to_change: true, name: "OffsetTime" }, // EXIFTAG_OFFSETTIME [exifFields]
    FieldInfo { tag: 36881, read_count: 7, write_count: 7, field_type: TiffDataType::Ascii, setget: TiffSetGetFieldType::Ascii, pass_count: false, ok_to_change: true, name: "OffsetTimeOriginal" }, // EXIFTAG_OFFSETTIMEORIGINAL [exifFields]
    FieldInfo { tag: 36882, read_count: 7, write_count: 7, field_type: TiffDataType::Ascii, setget: TiffSetGetFieldType::Ascii, pass_count: false, ok_to_change: true, name: "OffsetTimeDigitized" }, // EXIFTAG_OFFSETTIMEDIGITIZED [exifFields]
    FieldInfo { tag: 37121, read_count: 4, write_count: 4, field_type: TiffDataType::Undefined, setget: TiffSetGetFieldType::C0Uint8, pass_count: false, ok_to_change: true, name: "ComponentsConfiguration" }, // EXIFTAG_COMPONENTSCONFIGURATION [exifFields]
    FieldInfo { tag: 37122, read_count: 1, write_count: 1, field_type: TiffDataType::Rational, setget: TiffSetGetFieldType::Float, pass_count: false, ok_to_change: true, name: "CompressedBitsPerPixel" }, // EXIFTAG_COMPRESSEDBITSPERPIXEL [exifFields]
    FieldInfo { tag: 37377, read_count: 1, write_count: 1, field_type: TiffDataType::Srational, setget: TiffSetGetFieldType::Float, pass_count: false, ok_to_change: true, name: "ShutterSpeedValue" }, // EXIFTAG_SHUTTERSPEEDVALUE [exifFields]
    FieldInfo { tag: 37378, read_count: 1, write_count: 1, field_type: TiffDataType::Rational, setget: TiffSetGetFieldType::Float, pass_count: false, ok_to_change: true, name: "ApertureValue" }, // EXIFTAG_APERTUREVALUE [exifFields]
    FieldInfo { tag: 37379, read_count: 1, write_count: 1, field_type: TiffDataType::Srational, setget: TiffSetGetFieldType::Float, pass_count: false, ok_to_change: true, name: "BrightnessValue" }, // EXIFTAG_BRIGHTNESSVALUE [exifFields]
    FieldInfo { tag: 37380, read_count: 1, write_count: 1, field_type: TiffDataType::Srational, setget: TiffSetGetFieldType::Float, pass_count: false, ok_to_change: true, name: "ExposureBiasValue" }, // EXIFTAG_EXPOSUREBIASVALUE [exifFields]
    FieldInfo { tag: 37381, read_count: 1, write_count: 1, field_type: TiffDataType::Rational, setget: TiffSetGetFieldType::Float, pass_count: false, ok_to_change: true, name: "MaxApertureValue" }, // EXIFTAG_MAXAPERTUREVALUE [exifFields]
    FieldInfo { tag: 37382, read_count: 1, write_count: 1, field_type: TiffDataType::Rational, setget: TiffSetGetFieldType::Float, pass_count: false, ok_to_change: true, name: "SubjectDistance" }, // EXIFTAG_SUBJECTDISTANCE [exifFields]
    FieldInfo { tag: 37383, read_count: 1, write_count: 1, field_type: TiffDataType::Short, setget: TiffSetGetFieldType::Uint16, pass_count: false, ok_to_change: true, name: "MeteringMode" }, // EXIFTAG_METERINGMODE [exifFields]
    FieldInfo { tag: 37384, read_count: 1, write_count: 1, field_type: TiffDataType::Short, setget: TiffSetGetFieldType::Uint16, pass_count: false, ok_to_change: true, name: "LightSource" }, // EXIFTAG_LIGHTSOURCE [exifFields]
    FieldInfo { tag: 37385, read_count: 1, write_count: 1, field_type: TiffDataType::Short, setget: TiffSetGetFieldType::Uint16, pass_count: false, ok_to_change: true, name: "Flash" }, // EXIFTAG_FLASH [exifFields]
    FieldInfo { tag: 37386, read_count: 1, write_count: 1, field_type: TiffDataType::Rational, setget: TiffSetGetFieldType::Float, pass_count: false, ok_to_change: true, name: "FocalLength" }, // EXIFTAG_FOCALLENGTH [exifFields]
    FieldInfo { tag: 37396, read_count: -1, write_count: -1, field_type: TiffDataType::Short, setget: TiffSetGetFieldType::C16Uint16, pass_count: true, ok_to_change: true, name: "SubjectArea" }, // EXIFTAG_SUBJECTAREA [exifFields]
    FieldInfo { tag: 37500, read_count: -1, write_count: -1, field_type: TiffDataType::Undefined, setget: TiffSetGetFieldType::C16Uint8, pass_count: true, ok_to_change: true, name: "MakerNote" }, // EXIFTAG_MAKERNOTE [exifFields]
    FieldInfo { tag: 37510, read_count: -1, write_count: -1, field_type: TiffDataType::Undefined, setget: TiffSetGetFieldType::C16Uint8, pass_count: true, ok_to_change: true, name: "UserComment" }, // EXIFTAG_USERCOMMENT [exifFields]
    FieldInfo { tag: 37520, read_count: -1, write_count: -1, field_type: TiffDataType::Ascii, setget: TiffSetGetFieldType::Ascii, pass_count: false, ok_to_change: true, name: "SubSecTime" }, // EXIFTAG_SUBSECTIME [exifFields]
    FieldInfo { tag: 37521, read_count: -1, write_count: -1, field_type: TiffDataType::Ascii, setget: TiffSetGetFieldType::Ascii, pass_count: false, ok_to_change: true, name: "SubSecTimeOriginal" }, // EXIFTAG_SUBSECTIMEORIGINAL [exifFields]
    FieldInfo { tag: 37522, read_count: -1, write_count: -1, field_type: TiffDataType::Ascii, setget: TiffSetGetFieldType::Ascii, pass_count: false, ok_to_change: true, name: "SubSecTimeDigitized" }, // EXIFTAG_SUBSECTIMEDIGITIZED [exifFields]
    FieldInfo { tag: 37888, read_count: 1, write_count: 1, field_type: TiffDataType::Srational, setget: TiffSetGetFieldType::Float, pass_count: false, ok_to_change: true, name: "Temperature" }, // EXIFTAG_TEMPERATURE [exifFields]
    FieldInfo { tag: 37889, read_count: 1, write_count: 1, field_type: TiffDataType::Rational, setget: TiffSetGetFieldType::Float, pass_count: false, ok_to_change: true, name: "Humidity" }, // EXIFTAG_HUMIDITY [exifFields]
    FieldInfo { tag: 37890, read_count: 1, write_count: 1, field_type: TiffDataType::Rational, setget: TiffSetGetFieldType::Float, pass_count: false, ok_to_change: true, name: "Pressure" }, // EXIFTAG_PRESSURE [exifFields]
    FieldInfo { tag: 37891, read_count: 1, write_count: 1, field_type: TiffDataType::Srational, setget: TiffSetGetFieldType::Float, pass_count: false, ok_to_change: true, name: "WaterDepth" }, // EXIFTAG_WATERDEPTH [exifFields]
    FieldInfo { tag: 37892, read_count: 1, write_count: 1, field_type: TiffDataType::Rational, setget: TiffSetGetFieldType::Float, pass_count: false, ok_to_change: true, name: "Acceleration" }, // EXIFTAG_ACCELERATION [exifFields]
    FieldInfo { tag: 37893, read_count: 1, write_count: 1, field_type: TiffDataType::Srational, setget: TiffSetGetFieldType::Float, pass_count: false, ok_to_change: true, name: "CameraElevationAngle" }, // EXIFTAG_CAMERAELEVATIONANGLE [exifFields]
    FieldInfo { tag: 40960, read_count: 4, write_count: 4, field_type: TiffDataType::Undefined, setget: TiffSetGetFieldType::C0Uint8, pass_count: false, ok_to_change: true, name: "FlashpixVersion" }, // EXIFTAG_FLASHPIXVERSION [exifFields]
    FieldInfo { tag: 40961, read_count: 1, write_count: 1, field_type: TiffDataType::Short, setget: TiffSetGetFieldType::Uint16, pass_count: false, ok_to_change: true, name: "ColorSpace" }, // EXIFTAG_COLORSPACE [exifFields]
    FieldInfo { tag: 40962, read_count: 1, write_count: 1, field_type: TiffDataType::Long, setget: TiffSetGetFieldType::Uint32, pass_count: false, ok_to_change: true, name: "PixelXDimension" }, // EXIFTAG_PIXELXDIMENSION [exifFields]
    FieldInfo { tag: 40963, read_count: 1, write_count: 1, field_type: TiffDataType::Long, setget: TiffSetGetFieldType::Uint32, pass_count: false, ok_to_change: true, name: "PixelYDimension" }, // EXIFTAG_PIXELYDIMENSION [exifFields]
    FieldInfo { tag: 40964, read_count: 13, write_count: 13, field_type: TiffDataType::Ascii, setget: TiffSetGetFieldType::Ascii, pass_count: false, ok_to_change: true, name: "RelatedSoundFile" }, // EXIFTAG_RELATEDSOUNDFILE [exifFields]
    FieldInfo { tag: 41483, read_count: 1, write_count: 1, field_type: TiffDataType::Rational, setget: TiffSetGetFieldType::Float, pass_count: false, ok_to_change: true, name: "FlashEnergy" }, // EXIFTAG_FLASHENERGY [exifFields]
    FieldInfo { tag: 41484, read_count: -1, write_count: -1, field_type: TiffDataType::Undefined, setget: TiffSetGetFieldType::C16Uint8, pass_count: true, ok_to_change: true, name: "SpatialFrequencyResponse" }, // EXIFTAG_SPATIALFREQUENCYRESPONSE [exifFields]
    FieldInfo { tag: 41486, read_count: 1, write_count: 1, field_type: TiffDataType::Rational, setget: TiffSetGetFieldType::Float, pass_count: false, ok_to_change: true, name: "FocalPlaneXResolution" }, // EXIFTAG_FOCALPLANEXRESOLUTION [exifFields]
    FieldInfo { tag: 41487, read_count: 1, write_count: 1, field_type: TiffDataType::Rational, setget: TiffSetGetFieldType::Float, pass_count: false, ok_to_change: true, name: "FocalPlaneYResolution" }, // EXIFTAG_FOCALPLANEYRESOLUTION [exifFields]
    FieldInfo { tag: 41488, read_count: 1, write_count: 1, field_type: TiffDataType::Short, setget: TiffSetGetFieldType::Uint16, pass_count: false, ok_to_change: true, name: "FocalPlaneResolutionUnit" }, // EXIFTAG_FOCALPLANERESOLUTIONUNIT [exifFields]
    FieldInfo { tag: 41492, read_count: 2, write_count: 2, field_type: TiffDataType::Short, setget: TiffSetGetFieldType::C0Uint16, pass_count: false, ok_to_change: true, name: "SubjectLocation" }, // EXIFTAG_SUBJECTLOCATION [exifFields]
    FieldInfo { tag: 41493, read_count: 1, write_count: 1, field_type: TiffDataType::Rational, setget: TiffSetGetFieldType::Float, pass_count: false, ok_to_change: true, name: "ExposureIndex" }, // EXIFTAG_EXPOSUREINDEX [exifFields]
    FieldInfo { tag: 41495, read_count: 1, write_count: 1, field_type: TiffDataType::Short, setget: TiffSetGetFieldType::Uint16, pass_count: false, ok_to_change: true, name: "SensingMethod" }, // EXIFTAG_SENSINGMETHOD [exifFields]
    FieldInfo { tag: 41728, read_count: 1, write_count: 1, field_type: TiffDataType::Undefined, setget: TiffSetGetFieldType::Uint8, pass_count: false, ok_to_change: true, name: "FileSource" }, // EXIFTAG_FILESOURCE [exifFields]
    FieldInfo { tag: 41729, read_count: 1, write_count: 1, field_type: TiffDataType::Undefined, setget: TiffSetGetFieldType::Uint8, pass_count: false, ok_to_change: true, name: "SceneType" }, // EXIFTAG_SCENETYPE [exifFields]
    FieldInfo { tag: 41730, read_count: -1, write_count: -1, field_type: TiffDataType::Undefined, setget: TiffSetGetFieldType::C16Uint8, pass_count: true, ok_to_change: true, name: "CFAPattern" }, // EXIFTAG_CFAPATTERN [exifFields]
    FieldInfo { tag: 41985, read_count: 1, write_count: 1, field_type: TiffDataType::Short, setget: TiffSetGetFieldType::Uint16, pass_count: false, ok_to_change: true, name: "CustomRendered" }, // EXIFTAG_CUSTOMRENDERED [exifFields]
    FieldInfo { tag: 41986, read_count: 1, write_count: 1, field_type: TiffDataType::Short, setget: TiffSetGetFieldType::Uint16, pass_count: false, ok_to_change: true, name: "ExposureMode" }, // EXIFTAG_EXPOSUREMODE [exifFields]
    FieldInfo { tag: 41987, read_count: 1, write_count: 1, field_type: TiffDataType::Short, setget: TiffSetGetFieldType::Uint16, pass_count: false, ok_to_change: true, name: "WhiteBalance" }, // EXIFTAG_WHITEBALANCE [exifFields]
    FieldInfo { tag: 41988, read_count: 1, write_count: 1, field_type: TiffDataType::Rational, setget: TiffSetGetFieldType::Float, pass_count: false, ok_to_change: true, name: "DigitalZoomRatio" }, // EXIFTAG_DIGITALZOOMRATIO [exifFields]
    FieldInfo { tag: 41989, read_count: 1, write_count: 1, field_type: TiffDataType::Short, setget: TiffSetGetFieldType::Uint16, pass_count: false, ok_to_change: true, name: "FocalLengthIn35mmFilm" }, // EXIFTAG_FOCALLENGTHIN35MMFILM [exifFields]
    FieldInfo { tag: 41990, read_count: 1, write_count: 1, field_type: TiffDataType::Short, setget: TiffSetGetFieldType::Uint16, pass_count: false, ok_to_change: true, name: "SceneCaptureType" }, // EXIFTAG_SCENECAPTURETYPE [exifFields]
    FieldInfo { tag: 41991, read_count: 1, write_count: 1, field_type: TiffDataType::Rational, setget: TiffSetGetFieldType::Float, pass_count: false, ok_to_change: true, name: "GainControl" }, // EXIFTAG_GAINCONTROL [exifFields]
    FieldInfo { tag: 41992, read_count: 1, write_count: 1, field_type: TiffDataType::Short, setget: TiffSetGetFieldType::Uint16, pass_count: false, ok_to_change: true, name: "Contrast" }, // EXIFTAG_CONTRAST [exifFields]
    FieldInfo { tag: 41993, read_count: 1, write_count: 1, field_type: TiffDataType::Short, setget: TiffSetGetFieldType::Uint16, pass_count: false, ok_to_change: true, name: "Saturation" }, // EXIFTAG_SATURATION [exifFields]
    FieldInfo { tag: 41994, read_count: 1, write_count: 1, field_type: TiffDataType::Short, setget: TiffSetGetFieldType::Uint16, pass_count: false, ok_to_change: true, name: "Sharpness" }, // EXIFTAG_SHARPNESS [exifFields]
    FieldInfo { tag: 41995, read_count: -1, write_count: -1, field_type: TiffDataType::Undefined, setget: TiffSetGetFieldType::C16Uint8, pass_count: true, ok_to_change: true, name: "DeviceSettingDescription" }, // EXIFTAG_DEVICESETTINGDESCRIPTION [exifFields]
    FieldInfo { tag: 41996, read_count: 1, write_count: 1, field_type: TiffDataType::Short, setget: TiffSetGetFieldType::Uint16, pass_count: false, ok_to_change: true, name: "SubjectDistanceRange" }, // EXIFTAG_SUBJECTDISTANCERANGE [exifFields]
    FieldInfo { tag: 42016, read_count: 33, write_count: 33, field_type: TiffDataType::Ascii, setget: TiffSetGetFieldType::Ascii, pass_count: false, ok_to_change: true, name: "ImageUniqueID" }, // EXIFTAG_IMAGEUNIQUEID [exifFields]
    FieldInfo { tag: 42032, read_count: -1, write_count: -1, field_type: TiffDataType::Ascii, setget: TiffSetGetFieldType::Ascii, pass_count: false, ok_to_change: true, name: "CameraOwnerName" }, // EXIFTAG_CAMERAOWNERNAME [exifFields]
    FieldInfo { tag: 42033, read_count: -1, write_count: -1, field_type: TiffDataType::Ascii, setget: TiffSetGetFieldType::Ascii, pass_count: false, ok_to_change: true, name: "BodySerialNumber" }, // EXIFTAG_BODYSERIALNUMBER [exifFields]
    FieldInfo { tag: 42034, read_count: 4, write_count: 4, field_type: TiffDataType::Rational, setget: TiffSetGetFieldType::C0Float, pass_count: false, ok_to_change: true, name: "LensSpecification" }, // EXIFTAG_LENSSPECIFICATION [exifFields]
    FieldInfo { tag: 42035, read_count: -1, write_count: -1, field_type: TiffDataType::Ascii, setget: TiffSetGetFieldType::Ascii, pass_count: false, ok_to_change: true, name: "LensMake" }, // EXIFTAG_LENSMAKE [exifFields]
    FieldInfo { tag: 42036, read_count: -1, write_count: -1, field_type: TiffDataType::Ascii, setget: TiffSetGetFieldType::Ascii, pass_count: false, ok_to_change: true, name: "LensModel" }, // EXIFTAG_LENSMODEL [exifFields]
    FieldInfo { tag: 42037, read_count: -1, write_count: -1, field_type: TiffDataType::Ascii, setget: TiffSetGetFieldType::Ascii, pass_count: false, ok_to_change: true, name: "LensSerialNumber" }, // EXIFTAG_LENSSERIALNUMBER [exifFields]
    FieldInfo { tag: 42240, read_count: 1, write_count: 1, field_type: TiffDataType::Rational, setget: TiffSetGetFieldType::Float, pass_count: false, ok_to_change: true, name: "Gamma" }, // EXIFTAG_GAMMA [exifFields]
    FieldInfo { tag: 42080, read_count: 1, write_count: 1, field_type: TiffDataType::Short, setget: TiffSetGetFieldType::Uint16, pass_count: false, ok_to_change: true, name: "CompositeImage" }, // EXIFTAG_COMPOSITEIMAGE [exifFields]
    FieldInfo { tag: 42081, read_count: 2, write_count: 2, field_type: TiffDataType::Short, setget: TiffSetGetFieldType::C0Uint16, pass_count: false, ok_to_change: true, name: "SourceImageNumberOfCompositeImage" }, // EXIFTAG_SOURCEIMAGENUMBEROFCOMPOSITEIMAGE [exifFields]
    FieldInfo { tag: 42082, read_count: -1, write_count: -1, field_type: TiffDataType::Undefined, setget: TiffSetGetFieldType::C16Uint8, pass_count: true, ok_to_change: true, name: "SourceExposureTimesOfCompositeImage" }, // EXIFTAG_SOURCEEXPOSURETIMESOFCOMPOSITEIMAGE [exifFields]
    FieldInfo { tag: 0, read_count: 4, write_count: 4, field_type: TiffDataType::Byte, setget: TiffSetGetFieldType::C0Uint8, pass_count: false, ok_to_change: true, name: "VersionID" }, // GPSTAG_VERSIONID [gpsFields]
    FieldInfo { tag: 1, read_count: 2, write_count: 2, field_type: TiffDataType::Ascii, setget: TiffSetGetFieldType::Ascii, pass_count: false, ok_to_change: true, name: "LatitudeRef" }, // GPSTAG_LATITUDEREF [gpsFields]
    FieldInfo { tag: 2, read_count: 3, write_count: 3, field_type: TiffDataType::Rational, setget: TiffSetGetFieldType::C0Double, pass_count: false, ok_to_change: true, name: "Latitude" }, // GPSTAG_LATITUDE [gpsFields]
    FieldInfo { tag: 3, read_count: 2, write_count: 2, field_type: TiffDataType::Ascii, setget: TiffSetGetFieldType::Ascii, pass_count: false, ok_to_change: true, name: "LongitudeRef" }, // GPSTAG_LONGITUDEREF [gpsFields]
    FieldInfo { tag: 4, read_count: 3, write_count: 3, field_type: TiffDataType::Rational, setget: TiffSetGetFieldType::C0Double, pass_count: false, ok_to_change: true, name: "Longitude" }, // GPSTAG_LONGITUDE [gpsFields]
    FieldInfo { tag: 5, read_count: 1, write_count: 1, field_type: TiffDataType::Byte, setget: TiffSetGetFieldType::Uint8, pass_count: false, ok_to_change: true, name: "AltitudeRef" }, // GPSTAG_ALTITUDEREF [gpsFields]
    FieldInfo { tag: 6, read_count: 1, write_count: 1, field_type: TiffDataType::Rational, setget: TiffSetGetFieldType::Double, pass_count: false, ok_to_change: true, name: "Altitude" }, // GPSTAG_ALTITUDE [gpsFields]
    FieldInfo { tag: 7, read_count: 3, write_count: 3, field_type: TiffDataType::Rational, setget: TiffSetGetFieldType::C0Double, pass_count: false, ok_to_change: true, name: "TimeStamp" }, // GPSTAG_TIMESTAMP [gpsFields]
    FieldInfo { tag: 8, read_count: -1, write_count: -1, field_type: TiffDataType::Ascii, setget: TiffSetGetFieldType::Ascii, pass_count: false, ok_to_change: true, name: "Satellites" }, // GPSTAG_SATELLITES [gpsFields]
    FieldInfo { tag: 9, read_count: 2, write_count: 2, field_type: TiffDataType::Ascii, setget: TiffSetGetFieldType::Ascii, pass_count: false, ok_to_change: true, name: "Status" }, // GPSTAG_STATUS [gpsFields]
    FieldInfo { tag: 10, read_count: 2, write_count: 2, field_type: TiffDataType::Ascii, setget: TiffSetGetFieldType::Ascii, pass_count: false, ok_to_change: true, name: "MeasureMode" }, // GPSTAG_MEASUREMODE [gpsFields]
    FieldInfo { tag: 11, read_count: 1, write_count: 1, field_type: TiffDataType::Rational, setget: TiffSetGetFieldType::Double, pass_count: false, ok_to_change: true, name: "DOP" }, // GPSTAG_DOP [gpsFields]
    FieldInfo { tag: 12, read_count: 2, write_count: 2, field_type: TiffDataType::Ascii, setget: TiffSetGetFieldType::Ascii, pass_count: false, ok_to_change: true, name: "SpeedRef" }, // GPSTAG_SPEEDREF [gpsFields]
    FieldInfo { tag: 13, read_count: 1, write_count: 1, field_type: TiffDataType::Rational, setget: TiffSetGetFieldType::Double, pass_count: false, ok_to_change: true, name: "Speed" }, // GPSTAG_SPEED [gpsFields]
    FieldInfo { tag: 14, read_count: 2, write_count: 2, field_type: TiffDataType::Ascii, setget: TiffSetGetFieldType::Ascii, pass_count: false, ok_to_change: true, name: "TrackRef" }, // GPSTAG_TRACKREF [gpsFields]
    FieldInfo { tag: 15, read_count: 1, write_count: 1, field_type: TiffDataType::Rational, setget: TiffSetGetFieldType::Double, pass_count: false, ok_to_change: true, name: "Track" }, // GPSTAG_TRACK [gpsFields]
    FieldInfo { tag: 16, read_count: 2, write_count: 2, field_type: TiffDataType::Ascii, setget: TiffSetGetFieldType::Ascii, pass_count: false, ok_to_change: true, name: "ImgDirectionRef" }, // GPSTAG_IMGDIRECTIONREF [gpsFields]
    FieldInfo { tag: 17, read_count: 1, write_count: 1, field_type: TiffDataType::Rational, setget: TiffSetGetFieldType::Double, pass_count: false, ok_to_change: true, name: "ImgDirection" }, // GPSTAG_IMGDIRECTION [gpsFields]
    FieldInfo { tag: 18, read_count: -1, write_count: -1, field_type: TiffDataType::Ascii, setget: TiffSetGetFieldType::Ascii, pass_count: false, ok_to_change: true, name: "MapDatum" }, // GPSTAG_MAPDATUM [gpsFields]
    FieldInfo { tag: 19, read_count: 2, write_count: 2, field_type: TiffDataType::Ascii, setget: TiffSetGetFieldType::Ascii, pass_count: false, ok_to_change: true, name: "DestLatitudeRef" }, // GPSTAG_DESTLATITUDEREF [gpsFields]
    FieldInfo { tag: 20, read_count: 3, write_count: 3, field_type: TiffDataType::Rational, setget: TiffSetGetFieldType::C0Double, pass_count: false, ok_to_change: true, name: "DestLatitude" }, // GPSTAG_DESTLATITUDE [gpsFields]
    FieldInfo { tag: 21, read_count: 2, write_count: 2, field_type: TiffDataType::Ascii, setget: TiffSetGetFieldType::Ascii, pass_count: false, ok_to_change: true, name: "DestLongitudeRef" }, // GPSTAG_DESTLONGITUDEREF [gpsFields]
    FieldInfo { tag: 22, read_count: 3, write_count: 3, field_type: TiffDataType::Rational, setget: TiffSetGetFieldType::C0Double, pass_count: false, ok_to_change: true, name: "DestLongitude" }, // GPSTAG_DESTLONGITUDE [gpsFields]
    FieldInfo { tag: 23, read_count: 2, write_count: 2, field_type: TiffDataType::Ascii, setget: TiffSetGetFieldType::Ascii, pass_count: false, ok_to_change: true, name: "DestBearingRef" }, // GPSTAG_DESTBEARINGREF [gpsFields]
    FieldInfo { tag: 24, read_count: 1, write_count: 1, field_type: TiffDataType::Rational, setget: TiffSetGetFieldType::Double, pass_count: false, ok_to_change: true, name: "DestBearing" }, // GPSTAG_DESTBEARING [gpsFields]
    FieldInfo { tag: 25, read_count: 2, write_count: 2, field_type: TiffDataType::Ascii, setget: TiffSetGetFieldType::Ascii, pass_count: false, ok_to_change: true, name: "DestDistanceRef" }, // GPSTAG_DESTDISTANCEREF [gpsFields]
    FieldInfo { tag: 26, read_count: 1, write_count: 1, field_type: TiffDataType::Rational, setget: TiffSetGetFieldType::Double, pass_count: false, ok_to_change: true, name: "DestDistance" }, // GPSTAG_DESTDISTANCE [gpsFields]
    FieldInfo { tag: 27, read_count: -1, write_count: -1, field_type: TiffDataType::Undefined, setget: TiffSetGetFieldType::C16Uint8, pass_count: true, ok_to_change: true, name: "ProcessingMethod" }, // GPSTAG_PROCESSINGMETHOD [gpsFields]
    FieldInfo { tag: 28, read_count: -1, write_count: -1, field_type: TiffDataType::Undefined, setget: TiffSetGetFieldType::C16Uint8, pass_count: true, ok_to_change: true, name: "AreaInformation" }, // GPSTAG_AREAINFORMATION [gpsFields]
    FieldInfo { tag: 29, read_count: 11, write_count: 11, field_type: TiffDataType::Ascii, setget: TiffSetGetFieldType::Ascii, pass_count: false, ok_to_change: true, name: "DateStamp" }, // GPSTAG_DATESTAMP [gpsFields]
    FieldInfo { tag: 30, read_count: 1, write_count: 1, field_type: TiffDataType::Short, setget: TiffSetGetFieldType::Uint16, pass_count: false, ok_to_change: true, name: "Differential" }, // GPSTAG_DIFFERENTIAL [gpsFields]
    FieldInfo { tag: 31, read_count: 1, write_count: 1, field_type: TiffDataType::Rational, setget: TiffSetGetFieldType::Double, pass_count: false, ok_to_change: true, name: "HorizontalPositioningError" }, // GPSTAG_GPSHPOSITIONINGERROR [gpsFields]
    FieldInfo { tag: 317, read_count: 1, write_count: 1, field_type: TiffDataType::Short, setget: TiffSetGetFieldType::Uint16, pass_count: false, ok_to_change: false, name: "Predictor" }, // TIFFTAG_PREDICTOR [predictFields]
    FieldInfo { tag: 347, read_count: -3, write_count: -3, field_type: TiffDataType::Undefined, setget: TiffSetGetFieldType::C32Uint8, pass_count: true, ok_to_change: false, name: "JPEGTables" }, // TIFFTAG_JPEGTABLES [jpegFields]
    FieldInfo { tag: 512, read_count: 1, write_count: 1, field_type: TiffDataType::Short, setget: TiffSetGetFieldType::Uint16, pass_count: false, ok_to_change: false, name: "JpegProc" }, // TIFFTAG_JPEGPROC [ojpegFields]
    FieldInfo { tag: 513, read_count: 1, write_count: 1, field_type: TiffDataType::Long8, setget: TiffSetGetFieldType::Uint64, pass_count: true, ok_to_change: false, name: "JpegInterchangeFormat" }, // TIFFTAG_JPEGIFOFFSET [ojpegFields]
    FieldInfo { tag: 514, read_count: 1, write_count: 1, field_type: TiffDataType::Long8, setget: TiffSetGetFieldType::Uint64, pass_count: true, ok_to_change: false, name: "JpegInterchangeFormatLength" }, // TIFFTAG_JPEGIFBYTECOUNT [ojpegFields]
    FieldInfo { tag: 515, read_count: 1, write_count: 1, field_type: TiffDataType::Short, setget: TiffSetGetFieldType::Uint16, pass_count: false, ok_to_change: false, name: "JpegRestartInterval" }, // TIFFTAG_JPEGRESTARTINTERVAL [ojpegFields]
    FieldInfo { tag: 517, read_count: 1, write_count: 1, field_type: TiffDataType::Short, setget: TiffSetGetFieldType::Uint16, pass_count: false, ok_to_change: false, name: "JPEGLosslessPredictors" }, // TIFFTAG_JPEGLOSSLESSPREDICTORS
    FieldInfo { tag: 518, read_count: 1, write_count: 1, field_type: TiffDataType::Short, setget: TiffSetGetFieldType::Uint16, pass_count: false, ok_to_change: false, name: "JPEGPointTransform" }, // TIFFTAG_JPEGPOINTTRANSFORM
    FieldInfo { tag: 519, read_count: -2, write_count: -2, field_type: TiffDataType::Long8, setget: TiffSetGetFieldType::C32Uint64, pass_count: false, ok_to_change: true, name: "JpegQTables" }, // TIFFTAG_JPEGQTABLES [ojpegFields]
    FieldInfo { tag: 520, read_count: -2, write_count: -2, field_type: TiffDataType::Long8, setget: TiffSetGetFieldType::C32Uint64, pass_count: false, ok_to_change: true, name: "JpegDcTables" }, // TIFFTAG_JPEGDCTABLES [ojpegFields]
    FieldInfo { tag: 521, read_count: -2, write_count: -2, field_type: TiffDataType::Long8, setget: TiffSetGetFieldType::C32Uint64, pass_count: false, ok_to_change: true, name: "JpegAcTables" }, // TIFFTAG_JPEGACTABLES [ojpegFields]
    FieldInfo { tag: 65537, read_count: 0, write_count: 0, field_type: TiffDataType::Any, setget: TiffSetGetFieldType::Int, pass_count: false, ok_to_change: true, name: "" }, // TIFFTAG_JPEGQUALITY [jpegFields pseudo]
    FieldInfo { tag: 65538, read_count: 0, write_count: 0, field_type: TiffDataType::Any, setget: TiffSetGetFieldType::Int, pass_count: false, ok_to_change: true, name: "" }, // TIFFTAG_JPEGCOLORMODE [jpegFields pseudo]
    FieldInfo { tag: 65539, read_count: 0, write_count: 0, field_type: TiffDataType::Any, setget: TiffSetGetFieldType::Int, pass_count: false, ok_to_change: false, name: "" }, // TIFFTAG_JPEGTABLESMODE [jpegFields pseudo]
    FieldInfo { tag: 65548, read_count: 0, write_count: 0, field_type: TiffDataType::Any, setget: TiffSetGetFieldType::Int, pass_count: false, ok_to_change: true, name: "" }, // TIFFTAG_ZIPQUALITY [zipFields pseudo]
    FieldInfo { tag: 65549, read_count: 0, write_count: 0, field_type: TiffDataType::Any, setget: TiffSetGetFieldType::Int, pass_count: false, ok_to_change: false, name: "" }, // TIFFTAG_PIXARLOGDATAFMT [pixarlogFields pseudo]
    FieldInfo { tag: 65550, read_count: 0, write_count: 0, field_type: TiffDataType::Any, setget: TiffSetGetFieldType::Int, pass_count: false, ok_to_change: false, name: "" }, // TIFFTAG_PIXARLOGQUALITY [pixarlogFields pseudo]
    FieldInfo { tag: 65560, read_count: 0, write_count: 0, field_type: TiffDataType::Short, setget: TiffSetGetFieldType::Int, pass_count: false, ok_to_change: false, name: "SGILogDataFmt" }, // TIFFTAG_SGILOGDATAFMT [luvFields pseudo]
    FieldInfo { tag: 65562, read_count: 0, write_count: 0, field_type: TiffDataType::Any, setget: TiffSetGetFieldType::Int, pass_count: false, ok_to_change: true, name: "LZMA2 Compression Preset" }, // TIFFTAG_LZMAPRESET [lzmaFields pseudo]
    FieldInfo { tag: 65563, read_count: 0, write_count: 0, field_type: TiffDataType::Short, setget: TiffSetGetFieldType::Undefined, pass_count: false, ok_to_change: true, name: "PerSample" }, // TIFFTAG_PERSAMPLE [tiffFields pseudo]
    FieldInfo { tag: 65564, read_count: 0, write_count: 0, field_type: TiffDataType::Any, setget: TiffSetGetFieldType::Int, pass_count: false, ok_to_change: true, name: "ZSTD zstd_compress_level" }, // TIFFTAG_ZSTD_LEVEL [zstdFields pseudo]
    FieldInfo { tag: 65565, read_count: 0, write_count: 0, field_type: TiffDataType::Any, setget: TiffSetGetFieldType::Uint32, pass_count: false, ok_to_change: false, name: "LercVersion" }, // TIFFTAG_LERC_VERSION [lercFields pseudo]
    FieldInfo { tag: 65566, read_count: 0, write_count: 0, field_type: TiffDataType::Any, setget: TiffSetGetFieldType::Uint32, pass_count: false, ok_to_change: false, name: "LercAdditionalCompression" }, // TIFFTAG_LERC_ADD_COMPRESSION [lercFields pseudo]
    FieldInfo { tag: 65567, read_count: 0, write_count: 0, field_type: TiffDataType::Any, setget: TiffSetGetFieldType::Double, pass_count: false, ok_to_change: true, name: "LercMaximumError" }, // TIFFTAG_LERC_MAXZERROR [lercFields pseudo]
    FieldInfo { tag: 65568, read_count: 0, write_count: 0, field_type: TiffDataType::Any, setget: TiffSetGetFieldType::Int, pass_count: false, ok_to_change: false, name: "WEBP quality" }, // TIFFTAG_WEBP_LEVEL [webpFields pseudo]
    FieldInfo { tag: 65569, read_count: 0, write_count: 0, field_type: TiffDataType::Any, setget: TiffSetGetFieldType::Int, pass_count: false, ok_to_change: false, name: "WEBP lossless/lossy" }, // TIFFTAG_WEBP_LOSSLESS [webpFields pseudo]
    FieldInfo { tag: 65570, read_count: 0, write_count: 0, field_type: TiffDataType::Any, setget: TiffSetGetFieldType::Int, pass_count: false, ok_to_change: false, name: "WEBP exact lossless" }, // TIFFTAG_WEBP_LOSSLESS_EXACT [webpFields pseudo]
];

/// The standard field table.
pub fn standard_fields() -> &'static [FieldInfo] {
    STANDARD_FIELDS
}

/// Merge `extra` fields into `base`: an extra field whose
/// `(tag, field_type)` matches an existing entry replaces it in
/// place; otherwise it is appended.  Mirrors `TIFFMergeFieldInfo`.
pub fn merge_field_info(base: &[FieldInfo], extra: &[FieldInfo]) -> Vec<FieldInfo> {
    let mut merged: Vec<FieldInfo> = base.to_vec();
    for field in extra {
        match merged
            .iter_mut()
            .find(|f| f.tag == field.tag && f.field_type == field.field_type)
        {
            Some(existing) => *existing = *field,
            None => merged.push(*field),
        }
    }
    merged
}

/// Find a standard field by tag and data type (`TiffDataType::Any` matches any type).
pub fn find_field(tag: u32, data_type: TiffDataType) -> Option<&'static FieldInfo> {
    STANDARD_FIELDS.iter().find(|f| {
        f.tag == tag && (data_type == TiffDataType::Any || f.field_type == data_type)
    })
}

/// Find the first standard field with `tag`.
pub fn field_with_tag(tag: u32) -> Option<&'static FieldInfo> {
    STANDARD_FIELDS.iter().find(|f| f.tag == tag)
}

/// Find the first standard field named `name`.
pub fn field_with_name(name: &str) -> Option<&'static FieldInfo> {
    STANDARD_FIELDS.iter().find(|f| f.name == name)
}

impl std::fmt::Debug for FieldRegistry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FieldRegistry")
            .field("fields", &self.fields)
            .field("extender", &self.extender.is_some())
            .finish()
    }
}

/// Tag extender hook stored in a registry; see
/// [`FieldRegistry::set_tag_extender`].
pub type FieldExtenderCallback = Arc<dyn Fn(&mut FieldRegistry) + Send + Sync>;

/// An owned field registry, usually holding [`STANDARD_FIELDS`]
/// possibly merged with codec/custom fields.
#[derive(Clone, Default)]
pub struct FieldRegistry {
    fields: Vec<FieldInfo>,
    extender: Option<FieldExtenderCallback>,
}

impl FieldRegistry {
    /// An empty registry.
    pub fn new() -> Self {
        Self::default()
    }

    /// Registry containing all standard fields.
    pub fn standard() -> Self {
        Self::from_slice(STANDARD_FIELDS)
    }

    /// Alias for [`FieldRegistry::standard`].
    pub fn with_standard_fields() -> Self {
        Self::standard()
    }

    /// Registry from an owned field list.
    pub fn from_fields(fields: Vec<FieldInfo>) -> Self {
        Self {
            fields,
            extender: None,
        }
    }

    /// Registry cloning a field slice.
    pub fn from_slice(fields: &[FieldInfo]) -> Self {
        Self {
            fields: fields.to_vec(),
            extender: None,
        }
    }

    /// All registered fields, in registration order.
    pub fn fields(&self) -> &[FieldInfo] {
        &self.fields
    }

    /// Number of registered fields.
    pub fn len(&self) -> usize {
        self.fields.len()
    }

    /// Whether the registry is empty.
    pub fn is_empty(&self) -> bool {
        self.fields.is_empty()
    }

    /// Iterate registered fields.
    pub fn iter(&self) -> impl Iterator<Item = &FieldInfo> {
        self.fields.iter()
    }

    /// Find a field by tag and data type (`TiffDataType::Any` matches any type).
    pub fn find_field(&self, tag: u32, data_type: TiffDataType) -> Option<&FieldInfo> {
        self.fields.iter().find(|f| {
            f.tag == tag && (data_type == TiffDataType::Any || f.field_type == data_type)
        })
    }

    /// Find the first field with `tag`.
    pub fn field_with_tag(&self, tag: u32) -> Option<&FieldInfo> {
        self.fields.iter().find(|f| f.tag == tag)
    }

    /// Find the first field named `name`.
    pub fn field_with_name(&self, name: &str) -> Option<&FieldInfo> {
        self.fields.iter().find(|f| f.name == name)
    }

    /// Register one field, replacing an existing `(tag, field_type)`
    /// entry in place.
    pub fn register(&mut self, field: FieldInfo) {
        self.merge_field_info(std::slice::from_ref(&field));
    }

    /// Merge `extra` fields into this registry
    /// (same semantics as the free [`merge_field_info`]).
    pub fn merge_field_info(&mut self, extra: &[FieldInfo]) {
        self.fields = merge_field_info(&self.fields, extra);
    }

    /// Alias for [`FieldRegistry::merge_field_info`].
    pub fn merge(&mut self, extra: &[FieldInfo]) {
        self.merge_field_info(extra);
    }

    /// Install a tag extender hook (C `TIFFSetTagExtender`). The hook
    /// is not run by this setter; call [`Self::apply_tag_extender`]
    /// (documents run it immediately in
    /// `TiffDocument::set_tag_extender`).
    pub fn set_tag_extender<F>(&mut self, extender: F)
    where
        F: Fn(&mut FieldRegistry) + Send + Sync + 'static,
    {
        self.extender = Some(Arc::new(extender));
    }

    /// The installed tag extender, if any.
    pub fn tag_extender(&self) -> Option<&FieldExtenderCallback> {
        self.extender.as_ref()
    }

    /// Run the installed tag extender against this registry, if any.
    pub fn apply_tag_extender(&mut self) {
        if let Some(extender) = self.extender.clone() {
            extender(self);
        }
    }
}

impl From<Vec<FieldInfo>> for FieldRegistry {
    fn from(fields: Vec<FieldInfo>) -> Self {
        Self::from_fields(fields)
    }
}

impl From<&[FieldInfo]> for FieldRegistry {
    fn from(fields: &[FieldInfo]) -> Self {
        Self::from_slice(fields)
    }
}

impl IntoIterator for FieldRegistry {
    type Item = FieldInfo;
    type IntoIter = std::vec::IntoIter<FieldInfo>;

    fn into_iter(self) -> Self::IntoIter {
        self.fields.into_iter()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_type_codes_and_widths() {
        assert_eq!(TiffDataType::Byte.to_u16(), 1);
        assert_eq!(TiffDataType::Ascii.to_u16(), 2);
        assert_eq!(TiffDataType::Short.to_u16(), 3);
        assert_eq!(TiffDataType::Long.to_u16(), 4);
        assert_eq!(TiffDataType::Rational.to_u16(), 5);
        assert_eq!(TiffDataType::Sbyte.to_u16(), 6);
        assert_eq!(TiffDataType::Undefined.to_u16(), 7);
        assert_eq!(TiffDataType::Sshort.to_u16(), 8);
        assert_eq!(TiffDataType::Slong.to_u16(), 9);
        assert_eq!(TiffDataType::Srational.to_u16(), 10);
        assert_eq!(TiffDataType::Float.to_u16(), 11);
        assert_eq!(TiffDataType::Double.to_u16(), 12);
        assert_eq!(TiffDataType::Ifd.to_u16(), 13);
        assert_eq!(TiffDataType::Long8.to_u16(), 16);
        assert_eq!(TiffDataType::Slong8.to_u16(), 17);
        assert_eq!(TiffDataType::Ifd8.to_u16(), 18);
        assert_eq!(TiffDataType::from_u16(14), None);
        assert_eq!(TiffDataType::from_u16(15), None);
        assert_eq!(TiffDataType::from_u16(19), None);

        assert_eq!(data_width(TiffDataType::Byte), 1);
        assert_eq!(data_width(TiffDataType::Ascii), 1);
        assert_eq!(data_width(TiffDataType::Short), 2);
        assert_eq!(data_width(TiffDataType::Long), 4);
        assert_eq!(data_width(TiffDataType::Rational), 8);
        assert_eq!(data_width(TiffDataType::Sshort), 2);
        assert_eq!(data_width(TiffDataType::Srational), 8);
        assert_eq!(data_width(TiffDataType::Float), 4);
        assert_eq!(data_width(TiffDataType::Double), 8);
        assert_eq!(data_width(TiffDataType::Ifd), 4);
        assert_eq!(data_width(TiffDataType::Long8), 8);
        assert_eq!(data_width(TiffDataType::Ifd8), 8);
        assert_eq!(TiffDataType::Short.width(), 2);
    }

    #[test]
    fn setget_codes() {
        assert_eq!(TiffSetGetFieldType::Undefined.to_u16(), 0);
        assert_eq!(TiffSetGetFieldType::Uint16.to_u16(), 4);
        assert_eq!(TiffSetGetFieldType::Uint32.to_u16(), 6);
        assert_eq!(TiffSetGetFieldType::Uint16Pair.to_u16(), 14);
        assert_eq!(TiffSetGetFieldType::C0Float.to_u16(), 24);
        assert_eq!(TiffSetGetFieldType::C32Uint8.to_u16(), 40);
        assert_eq!(TiffSetGetFieldType::Other.to_u16(), 51);
        assert_eq!(TiffSetGetFieldType::from_u16(52), None);
        for v in 0..=51u16 {
            let t = TiffSetGetFieldType::from_u16(v).unwrap();
            assert_eq!(t.to_u16(), v);
        }
    }

    #[test]
    fn standard_registry_contents() {
        let reg = FieldRegistry::standard();
        assert_eq!(reg.len(), 295);
        assert_eq!(standard_fields().len(), 295);

        let w = reg.field_with_tag(256).unwrap();
        assert_eq!(w.name, "ImageWidth");
        assert_eq!(w.field_type, TiffDataType::Long);
        assert_eq!(w.setget, TiffSetGetFieldType::Uint32);
        assert_eq!(w.read_count, 1);

        let bps = reg.field_with_name("BitsPerSample").unwrap();
        assert_eq!(bps.tag, 258);
        assert_eq!(bps.field_type, TiffDataType::Short);
        assert_eq!(bps.setget, TiffSetGetFieldType::Uint16);

        let minv = reg.field_with_name("MinSampleValue").unwrap();
        assert_eq!(minv.read_count, -2);
        let doc = reg.field_with_name("DocumentName").unwrap();
        assert_eq!(doc.read_count, -1);
        assert_eq!(doc.field_type, TiffDataType::Ascii);
        assert!(!doc.pass_count && doc.ok_to_change);

        let extra = reg.field_with_tag(338).unwrap();
        assert_eq!(extra.name, "ExtraSamples");
        assert!(extra.pass_count && !extra.ok_to_change);

        assert!(reg.field_with_tag(65538).is_some());
        assert_eq!(reg.field_with_name("PerSample").unwrap().tag, 65563);

        let sub = reg.field_with_name("SubIFD").unwrap();
        assert!(sub.pass_count && sub.ok_to_change);
        assert_eq!(sub.field_type, TiffDataType::Ifd8);

        assert_eq!(reg.field_with_tag(317).unwrap().name, "Predictor");
        assert_eq!(reg.field_with_tag(347).unwrap().name, "JPEGTables");
        assert_eq!(reg.field_with_name("JpegProc").unwrap().tag, 512);
        assert_eq!(reg.field_with_name("JpegQTables").unwrap().tag, 519);

        assert!(reg.field_with_name("ExposureTime").is_some());
        assert_eq!(reg.field_with_name("EXIFIFDOffset").unwrap().tag, 34665);
        assert_eq!(reg.field_with_name("GPSIFDOffset").unwrap().tag, 34853);
        assert!(reg.field_with_name("Latitude").is_some());
        assert!(reg.field_with_name("NoSuchField").is_none());
    }

    #[test]
    fn find_field_by_type() {
        assert!(find_field(256, TiffDataType::Long).is_some());
        assert!(find_field(256, TiffDataType::Any).is_some());
        assert!(find_field(256, TiffDataType::Short).is_none());
        let f = find_field(258, TiffDataType::Short).unwrap();
        assert_eq!(f.name, "BitsPerSample");
        assert!(field_with_tag(9999).is_none());
        assert!(field_with_name("PhotometricInterpretation").is_some());
        let reg = FieldRegistry::standard();
        assert_eq!(
            reg.find_field(317, TiffDataType::Short).unwrap().name,
            "Predictor"
        );
    }

    #[test]
    fn merge_replaces_and_appends() {
        let custom = FieldInfo::new(
            256,
            1,
            1,
            TiffDataType::Long,
            TiffSetGetFieldType::Uint32,
            false,
            true,
            "CustomWidth",
        );
        let extra = FieldInfo::new(
            65000,
            -1,
            -1,
            TiffDataType::Ascii,
            TiffSetGetFieldType::Ascii,
            true,
            true,
            "CustomAscii",
        );
        let merged = merge_field_info(STANDARD_FIELDS, &[custom, extra]);
        assert_eq!(merged.len(), STANDARD_FIELDS.len() + 1);
        assert_eq!(merged[2].name, "CustomWidth");
        assert_eq!(merged.last().unwrap().name, "CustomAscii");

        let mut reg = FieldRegistry::standard();
        reg.merge_field_info(&[custom]);
        assert_eq!(reg.field_with_tag(256).unwrap().name, "CustomWidth");
        assert_eq!(reg.len(), STANDARD_FIELDS.len());
        reg.register(extra);
        assert_eq!(reg.field_with_name("CustomAscii").unwrap().tag, 65000);
    }
}

#![forbid(unsafe_code)]
//! Safe core layer implementing libtiff read-path semantics over the
//! `image-tiff` engine.
//!
//! This crate has no `unsafe` code. It provides:
//! * [`TiffDocument`]: directory navigation, raw/encoded strip and tile
//!   reads, and strip-cached scanline reads with C libtiff semantics
//!   (no WhiteIsZero inversion in encoded reads, all samples preserved,
//!   full padded tiles, FillOrder handling, Fax3 support).
//! * [`fields`]: the field-info registry generated from upstream
//!   `tif_dirinfo.c`, with merge hooks.
//! * [`tags`]: `TIFFGetField`-shaped tag values and
//!   `TIFFGetFieldDefaulted` defaults.
//! * [`geometry`]: exact strip/tile size and index formulas from
//!   `tif_strip.c`/`tif_tile.c`.
//! * [`rgba`]: packed-ABGR conversion mirroring `tif_getimage.c`
//!   (`TIFFReadRGBAImage[Oriented]`, `TIFFReadRGBAStrip`,
//!   `TIFFReadRGBATile`).
//! * [`codec_query`]: configured-codec queries (OJPEG/LZMA disabled).

pub mod codec_query;
pub mod codecs_ext;
pub mod codecs_jbig;
pub mod codecs_more;
pub mod jpeg_encode;
pub mod decode;
pub mod encode;
pub mod error;
pub mod fields;
pub mod geometry;
pub mod io;
pub mod rgba;
pub mod tags;

pub use codec_query::{CodecInfo, configured_codecs, is_codec_configured};
pub use decode::{DirectoryInfo, TiffDocument};
pub use encode::WriteOpenMode;
pub use error::{CoreResult, DiagnosticHandler, OpenOptions, TiffCoreError};
pub use fields::{
    FieldExtenderCallback, FieldInfo, FieldRegistry, TiffDataType, TiffSetGetFieldType,
    data_width, field_with_name,
    field_with_tag, find_field, merge_field_info, standard_fields, STANDARD_FIELDS,
};
pub use geometry::ImageGeometry;
pub use io::{SeekRead, SeekReader};
pub use rgba::{
    read_rgba_image, read_rgba_image_oriented, read_rgba_strip, read_rgba_tile, rgba_image_ok,
};
pub use tags::{IfdTagMap, TagValue};

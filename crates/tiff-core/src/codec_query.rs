//! Compression-codec configuration queries.
//!
//! Mirrors the set of codecs configured in libtiff for this build
//! (via the `tiff` crate features enabled in `crates/tiff-core/Cargo.toml`):
//! none, CCITT (`RLE`/`FAX3`/`FAX4`), LZW, JPEG, Deflate/AdobeDeflate,
//! PackBits, ZSTD and WebP are available; OJPEG and LZMA are not.

/// Compression scheme codes (TIFF `Compression` tag values).
pub const SCHEME_NONE: u16 = 1;
/// CCITT RLE.
pub const SCHEME_CCITTRLE: u16 = 2;
/// CCITT Group 3 fax (T.4).
pub const SCHEME_CCITTFAX3: u16 = 3;
/// CCITT Group 4 fax (T.6).
pub const SCHEME_CCITTFAX4: u16 = 4;
/// LZW.
pub const SCHEME_LZW: u16 = 5;
/// Old-JPEG (not configured).
pub const SCHEME_OJPEG: u16 = 6;
/// JPEG (new-style).
pub const SCHEME_JPEG: u16 = 7;
/// Adobe Deflate (zlib).
pub const SCHEME_ADOBE_DEFLATE: u16 = 8;
/// PackBits.
pub const SCHEME_PACKBITS: u16 = 32773;
/// Deflate (zlib).
pub const SCHEME_DEFLATE: u16 = 32946;
/// LZMA (not configured).
pub const SCHEME_LZMA: u16 = 34925;
/// ZSTD.
pub const SCHEME_ZSTD: u16 = 50000;
/// WebP.
pub const SCHEME_WEBP: u16 = 50001;

/// A configured compression codec.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CodecInfo {
    /// Human/codec name as used by libtiff.
    pub name: &'static str,
    /// TIFF compression scheme code.
    pub scheme: u16,
}

impl CodecInfo {
    /// Create a codec descriptor.
    pub const fn new(name: &'static str, scheme: u16) -> Self {
        Self { name, scheme }
    }
}

/// All codecs configured in this build, in scheme order.
pub static CONFIGURED_CODECS: &[CodecInfo] = &[
    CodecInfo { name: "None", scheme: SCHEME_NONE },
    CodecInfo { name: "CCITTRLE", scheme: SCHEME_CCITTRLE },
    CodecInfo { name: "CCITTFAX3", scheme: SCHEME_CCITTFAX3 },
    CodecInfo { name: "CCITTFAX4", scheme: SCHEME_CCITTFAX4 },
    CodecInfo { name: "LZW", scheme: SCHEME_LZW },
    CodecInfo { name: "JPEG", scheme: SCHEME_JPEG },
    CodecInfo { name: "AdobeDeflate", scheme: SCHEME_ADOBE_DEFLATE },
    CodecInfo { name: "PackBits", scheme: SCHEME_PACKBITS },
    CodecInfo { name: "Deflate", scheme: SCHEME_DEFLATE },
    CodecInfo { name: "ZSTD", scheme: SCHEME_ZSTD },
    CodecInfo { name: "WebP", scheme: SCHEME_WEBP },
];

/// Every scheme named by libtiff, configured or not.
static ALL_CODECS: &[CodecInfo] = &[
    CodecInfo { name: "None", scheme: SCHEME_NONE },
    CodecInfo { name: "CCITTRLE", scheme: SCHEME_CCITTRLE },
    CodecInfo { name: "CCITTFAX3", scheme: SCHEME_CCITTFAX3 },
    CodecInfo { name: "CCITTFAX4", scheme: SCHEME_CCITTFAX4 },
    CodecInfo { name: "LZW", scheme: SCHEME_LZW },
    CodecInfo { name: "OJPEG", scheme: SCHEME_OJPEG },
    CodecInfo { name: "JPEG", scheme: SCHEME_JPEG },
    CodecInfo { name: "AdobeDeflate", scheme: SCHEME_ADOBE_DEFLATE },
    CodecInfo { name: "PackBits", scheme: SCHEME_PACKBITS },
    CodecInfo { name: "Deflate", scheme: SCHEME_DEFLATE },
    CodecInfo { name: "LZMA", scheme: SCHEME_LZMA },
    CodecInfo { name: "ZSTD", scheme: SCHEME_ZSTD },
    CodecInfo { name: "WebP", scheme: SCHEME_WEBP },
];

/// Whether `scheme` names a codec configured in this build.
pub fn is_codec_configured(scheme: u16) -> bool {
    CONFIGURED_CODECS.iter().any(|c| c.scheme == scheme)
}

/// Alias for [`is_codec_configured`].
pub fn is_configured(scheme: u16) -> bool {
    is_codec_configured(scheme)
}

/// All codecs configured in this build.
pub fn configured_codecs() -> &'static [CodecInfo] {
    CONFIGURED_CODECS
}

/// Descriptor for any libtiff-named scheme, configured or not.
pub fn codec_info(scheme: u16) -> Option<&'static CodecInfo> {
    ALL_CODECS.iter().find(|c| c.scheme == scheme)
}

/// Codec name for any libtiff-named scheme, configured or not.
pub fn codec_name(scheme: u16) -> Option<&'static str> {
    codec_info(scheme).map(|c| c.name)
}

/// Whether the scheme's codec can use the Predictor tag in this build.
pub fn is_predictor_capable(scheme: u16) -> bool {
    matches!(
        scheme,
        SCHEME_LZW
            | SCHEME_DEFLATE
            | SCHEME_ADOBE_DEFLATE
            | SCHEME_LZMA
            | SCHEME_ZSTD
            | SCHEME_WEBP
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn configured_schemes() {
        for scheme in [
            SCHEME_NONE,
            SCHEME_CCITTRLE,
            SCHEME_CCITTFAX3,
            SCHEME_CCITTFAX4,
            SCHEME_LZW,
            SCHEME_JPEG,
            SCHEME_ADOBE_DEFLATE,
            SCHEME_PACKBITS,
            SCHEME_DEFLATE,
            SCHEME_ZSTD,
            SCHEME_WEBP,
        ] {
            assert!(is_codec_configured(scheme), "scheme {scheme} should be configured");
        }
    }

    #[test]
    fn unconfigured_schemes() {
        assert!(!is_codec_configured(SCHEME_LZMA));
        assert!(!is_codec_configured(SCHEME_OJPEG));
        assert!(!is_codec_configured(0));
        assert!(!is_codec_configured(9999));
        assert_eq!(codec_name(SCHEME_LZMA), Some("LZMA"));
        assert_eq!(codec_name(SCHEME_OJPEG), Some("OJPEG"));
    }

    #[test]
    fn configured_codecs_list() {
        let codecs = configured_codecs();
        assert_eq!(codecs.len(), 11);
        assert_eq!(codecs[0].scheme, 1);
        assert!(codecs.iter().any(|c| c.name == "ZSTD" && c.scheme == 50000));
        assert!(codecs.iter().any(|c| c.name == "WebP" && c.scheme == 50001));
        assert!(!codecs.iter().any(|c| c.scheme == SCHEME_LZMA));
        assert!(!codecs.iter().any(|c| c.scheme == SCHEME_OJPEG));
    }

    #[test]
    fn predictor_capability() {
        assert!(is_predictor_capable(SCHEME_LZW));
        assert!(is_predictor_capable(SCHEME_DEFLATE));
        assert!(is_predictor_capable(SCHEME_ADOBE_DEFLATE));
        assert!(is_predictor_capable(SCHEME_ZSTD));
        assert!(!is_predictor_capable(SCHEME_NONE));
        assert!(!is_predictor_capable(SCHEME_JPEG));
        assert!(!is_predictor_capable(SCHEME_PACKBITS));
    }
}

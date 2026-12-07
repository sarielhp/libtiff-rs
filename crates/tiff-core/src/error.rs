//! Error type and open options for the safe TIFF core.

use std::fmt;
use std::sync::Arc;

/// Errors reported by `tiff-core` operations.
#[derive(Debug)]
pub enum TiffCoreError {
    /// Underlying I/O failure.
    Io(std::io::Error),
    /// A tag value was missing or had an unexpected type.
    InvalidTag(u16),
    /// A TIFF data type code outside the known `1..=18` range (and `0`).
    InvalidDataType(u16),
    /// A value was structurally invalid for the requested operation.
    InvalidValue(&'static str),
    /// A geometric size computation overflowed or was otherwise impossible.
    InvalidGeometry(&'static str),
    /// A required buffer would exceed the configured allocation limits.
    MemoryLimitExceeded,
    /// Compression scheme is not configured in this build.
    UnsupportedCodec(u16),
    /// A field/codec lookup succeeded in finding a tag but not the value.
    MissingField(u16),
    /// A directory (main-chain index) was out of range.
    InvalidDirectory(u32),
    /// A tag was not present in the current directory.
    TagNotFound(u32),
    /// An argument was structurally invalid for the requested operation.
    InvalidArgument(String),
    /// The caller-provided output buffer was too small.
    InsufficientBuffer {
        /// Bytes the operation needed to write.
        needed: usize,
        /// Bytes the caller provided.
        provided: usize,
    },
    /// A strip (strile) index was out of range.
    StripOutOfRange(u32),
    /// A tile (strile) index was out of range.
    TileOutOfRange(u32),
    /// Coordinates (row / sample / tile position) were out of range.
    CoordinatesOutOfRange(String),
    /// An allocation would exceed the configured memory limits.
    LimitsExceeded(String),
    /// The compression scheme cannot be decoded by this build.
    UnsupportedCompression(u16),
    /// The Predictor value cannot be applied to this data.
    UnsupportedPredictor(String),
    /// The underlying decoder rejected the image data.
    Decode(String),
}

impl fmt::Display for TiffCoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "i/o error: {e}"),
            Self::InvalidTag(tag) => write!(f, "invalid tag {tag}"),
            Self::InvalidDataType(t) => write!(f, "invalid TIFF data type {t}"),
            Self::InvalidValue(msg) => write!(f, "invalid value: {msg}"),
            Self::InvalidGeometry(msg) => write!(f, "invalid geometry: {msg}"),
            Self::MemoryLimitExceeded => write!(f, "memory allocation limit exceeded"),
            Self::UnsupportedCodec(scheme) => {
                write!(f, "unsupported compression scheme {scheme}")
            }
            Self::MissingField(tag) => write!(f, "missing field for tag {tag}"),
            Self::InvalidDirectory(n) => write!(f, "invalid directory {n}"),
            Self::TagNotFound(tag) => write!(f, "tag {tag} not found"),
            Self::InvalidArgument(msg) => write!(f, "invalid argument: {msg}"),
            Self::InsufficientBuffer { needed, provided } => {
                write!(f, "insufficient buffer: need {needed} bytes, have {provided}")
            }
            Self::StripOutOfRange(n) => write!(f, "strip {n} out of range"),
            Self::TileOutOfRange(n) => write!(f, "tile {n} out of range"),
            Self::CoordinatesOutOfRange(msg) => write!(f, "coordinates out of range: {msg}"),
            Self::LimitsExceeded(msg) => write!(f, "allocation limit exceeded: {msg}"),
            Self::UnsupportedCompression(scheme) => {
                write!(f, "unsupported compression scheme {scheme}")
            }
            Self::UnsupportedPredictor(msg) => write!(f, "unsupported predictor: {msg}"),
            Self::Decode(msg) => write!(f, "decode error: {msg}"),
        }
    }
}

impl std::error::Error for TiffCoreError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(e) => Some(e),
            _ => None,
        }
    }
}

impl From<std::io::Error> for TiffCoreError {
    fn from(value: std::io::Error) -> Self {
        Self::Io(value)
    }
}

impl From<tiff::TiffError> for TiffCoreError {
    fn from(value: tiff::TiffError) -> Self {
        match value {
            tiff::TiffError::IoError(e) => Self::Io(e),
            other => Self::Decode(other.to_string()),
        }
    }
}

/// Convenience result type used throughout `tiff-core`.
pub type CoreResult<T> = Result<T, TiffCoreError>;

/// Diagnostic callback invoked with `(module, message)`, mirroring the
/// libtiff error/warning handler signature.
pub type DiagnosticHandler = Arc<dyn Fn(&str, &str) + Send + Sync>;

/// Options controlling limits and diagnostics when opening a TIFF.
#[derive(Clone)]
pub struct OpenOptions {
    /// Maximum size of any single allocation, in bytes.
    pub max_single_mem_alloc: usize,
    /// Maximum cumulated allocation size, in bytes.
    pub max_cumulated_mem_alloc: usize,
    /// Whether to warn about directory tags that are not registered fields.
    pub warn_about_unknown_tags: bool,
    /// Defer unknown-tag warnings during initial open until a tag extender runs.
    pub defer_initial_unknown_tag_warnings: bool,
    /// Optional thread limit for multi-chunk RGBA operations:
    /// `None` defers to `LIBTIFF_RS_THREADS` (defaulting to `1` single-threaded),
    /// `Some(1)` forces single-threaded execution, `Some(0)` auto-detects CPUs,
    /// and `Some(n)` caps worker threads at `n`.
    pub max_threads: Option<usize>,
    /// Optional error diagnostic hook `(module, message)`.
    pub error_handler: Option<DiagnosticHandler>,
    /// Optional warning diagnostic hook `(module, message)`.
    pub warning_handler: Option<DiagnosticHandler>,
}

impl Default for OpenOptions {
    fn default() -> Self {
        Self {
            max_single_mem_alloc: 512 * 1024 * 1024,
            max_cumulated_mem_alloc: 1024 * 1024 * 1024,
            warn_about_unknown_tags: true,
            defer_initial_unknown_tag_warnings: false,
            max_threads: None,
            error_handler: None,
            warning_handler: None,
        }
    }
}

impl OpenOptions {
    /// Create options with libtiff-like default limits.
    pub fn new() -> Self {
        Self::default()
    }

    /// Builder-style setter for `max_single_mem_alloc`.
    pub fn with_max_single_mem_alloc(mut self, value: usize) -> Self {
        self.max_single_mem_alloc = value;
        self
    }

    /// Builder-style setter for `max_cumulated_mem_alloc`.
    pub fn with_max_cumulated_mem_alloc(mut self, value: usize) -> Self {
        self.max_cumulated_mem_alloc = value;
        self
    }

    /// Builder-style setter for `warn_about_unknown_tags`.
    pub fn with_warn_about_unknown_tags(mut self, value: bool) -> Self {
        self.warn_about_unknown_tags = value;
        self
    }

    /// Builder-style setter for `max_threads` (`0` = auto, `1` = single-threaded).
    pub fn with_max_threads(mut self, value: usize) -> Self {
        self.max_threads = Some(value);
        self
    }

    /// Imperative setter for `max_threads` (`0` = auto, `1` = single-threaded).
    pub fn set_max_threads(&mut self, value: usize) -> &mut Self {
        self.max_threads = Some(value);
        self
    }

    /// Parse a thread limit setting (`"auto"` / `"0"`, `"1"` / `"off"`, or positive integer).
    pub fn parse_thread_setting(raw: &str) -> Option<usize> {
        let s = raw.trim();
        if s.eq_ignore_ascii_case("auto")
            || s.eq_ignore_ascii_case("true")
            || s.eq_ignore_ascii_case("yes")
            || s.eq_ignore_ascii_case("on")
            || s == "0"
        {
            return Some(0);
        }
        if s.is_empty()
            || s.eq_ignore_ascii_case("off")
            || s.eq_ignore_ascii_case("false")
            || s.eq_ignore_ascii_case("no")
        {
            return Some(1);
        }
        s.parse::<usize>().ok().map(|n| if n == 0 { 0 } else { n.min(64) })
    }

    /// Resolve effective worker thread count (`1` when unset so C callers
    /// never encounter unexpected background threads by default).
    pub fn effective_threads(&self) -> usize {
        let requested = self.max_threads.unwrap_or_else(|| {
            std::env::var("LIBTIFF_RS_THREADS")
                .ok()
                .as_deref()
                .and_then(Self::parse_thread_setting)
                .unwrap_or(1)
        });
        if requested == 0 {
            std::thread::available_parallelism()
                .map(|p| p.get())
                .unwrap_or(1)
                .clamp(1, 16)
        } else {
            requested.clamp(1, 64)
        }
    }

    /// Whether a single allocation of `size` bytes is within limits.
    pub fn allows_single_alloc(&self, size: usize) -> bool {
        size <= self.max_single_mem_alloc
    }

    /// Install an error diagnostic callback (builder style).
    /// Mirrors `TIFFOpenOptionsSetErrorHandlerExtR`.
    pub fn with_error_handler<F>(mut self, handler: F) -> Self
    where
        F: Fn(&str, &str) + Send + Sync + 'static,
    {
        self.error_handler = Some(Arc::new(handler));
        self
    }

    /// Install a warning diagnostic callback (builder style).
    /// Mirrors `TIFFOpenOptionsSetWarningHandlerExtR`.
    pub fn with_warning_handler<F>(mut self, handler: F) -> Self
    where
        F: Fn(&str, &str) + Send + Sync + 'static,
    {
        self.warning_handler = Some(Arc::new(handler));
        self
    }

    /// Install an error diagnostic callback.
    pub fn set_error_handler<F>(&mut self, handler: F) -> &mut Self
    where
        F: Fn(&str, &str) + Send + Sync + 'static,
    {
        self.error_handler = Some(Arc::new(handler));
        self
    }

    /// Install a warning diagnostic callback.
    pub fn set_warning_handler<F>(&mut self, handler: F) -> &mut Self
    where
        F: Fn(&str, &str) + Send + Sync + 'static,
    {
        self.warning_handler = Some(Arc::new(handler));
        self
    }

    pub(crate) fn emit_error(&self, module: &str, message: &str) {
        if let Some(handler) = &self.error_handler {
            handler(module, message);
        }
    }

    pub(crate) fn emit_warning(&self, module: &str, message: &str) {
        if let Some(handler) = &self.warning_handler {
            handler(module, message);
        }
    }
}

impl fmt::Debug for OpenOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OpenOptions")
            .field("max_single_mem_alloc", &self.max_single_mem_alloc)
            .field("max_cumulated_mem_alloc", &self.max_cumulated_mem_alloc)
            .field("warn_about_unknown_tags", &self.warn_about_unknown_tags)
            .field("max_threads", &self.max_threads)
            .field("error_handler", &self.error_handler.is_some())
            .field("warning_handler", &self.warning_handler.is_some())
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_options_defaults() {
        let opts = OpenOptions::default();
        assert!(opts.max_single_mem_alloc > 0);
        assert!(opts.max_cumulated_mem_alloc >= opts.max_single_mem_alloc);
        assert!(opts.warn_about_unknown_tags);
        assert!(opts.allows_single_alloc(1));
        assert!(!opts.allows_single_alloc(opts.max_single_mem_alloc + 1));
    }

    #[test]
    fn open_options_builder() {
        let opts = OpenOptions::new()
            .with_max_single_mem_alloc(10)
            .with_max_cumulated_mem_alloc(20)
            .with_warn_about_unknown_tags(false)
            .with_max_threads(4);
        assert_eq!(opts.max_single_mem_alloc, 10);
        assert_eq!(opts.max_cumulated_mem_alloc, 20);
        assert!(!opts.warn_about_unknown_tags);
        assert_eq!(opts.effective_threads(), 4);
        assert_eq!(OpenOptions::parse_thread_setting("auto"), Some(0));
        assert_eq!(OpenOptions::parse_thread_setting("off"), Some(1));
        assert_eq!(OpenOptions::parse_thread_setting("8"), Some(8));
        assert!(OpenOptions::new().with_max_threads(0).effective_threads() >= 1);
        assert_eq!(OpenOptions::new().with_max_threads(1).effective_threads(), 1);
    }

    #[test]
    fn io_error_conversion() {
        let err: TiffCoreError =
            std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "x").into();
        assert!(format!("{err}").contains("i/o error"));
    }
}

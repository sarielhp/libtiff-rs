//! Seekable-read abstraction used by the core directory reader.
//!
//! The C library works with a random-access byte stream.  The safe-core
//! equivalent is a [`SeekRead`]: anything implementing both
//! [`std::io::Read`] and [`std::io::Seek`].  `std::io::Cursor<Vec<u8>>`,
//! `std::fs::File`, and the adapters in this module all qualify.

use crate::error::CoreResult;
use std::io::{self, Cursor, Read, Seek, SeekFrom};

/// A readable, seekable byte source.
pub trait SeekRead: Read + Seek {
    /// Read exactly `buf.len()` bytes starting at absolute `offset`,
    /// restoring the caller-visible position afterwards where possible.
    ///
    /// If seeking back fails the read result is still returned when the
    /// data read succeeded; subsequent operations use [`Seek`] directly.
    fn read_exact_at(&mut self, offset: u64, buf: &mut [u8]) -> CoreResult<()> {
        let saved = self.stream_position().ok();
        self.seek(SeekFrom::Start(offset))?;
        self.read_exact(buf)?;
        if let Some(pos) = saved {
            let _ = self.seek(SeekFrom::Start(pos));
        }
        Ok(())
    }

    /// Read exactly `buf.len()` bytes starting at absolute `offset`,
    /// leaving the stream positioned after the data read.
    fn read_exact_from(&mut self, offset: u64, buf: &mut [u8]) -> CoreResult<()> {
        self.seek(SeekFrom::Start(offset))?;
        self.read_exact(buf)?;
        Ok(())
    }
}

impl<T: Read + Seek> SeekRead for T {}

/// Thin adapter wrapping any `Read + Seek` source with a
/// [`SeekRead`]-facing API and accessors for the wrapped value.
#[derive(Debug)]
pub struct SeekReader<R> {
    inner: R,
}

impl<R> SeekReader<R> {
    /// Wrap `inner`.
    pub fn new(inner: R) -> Self {
        Self { inner }
    }

    /// Reference to the wrapped source.
    pub fn get_ref(&self) -> &R {
        &self.inner
    }

    /// Mutable reference to the wrapped source.
    pub fn get_mut(&mut self) -> &mut R {
        &mut self.inner
    }

    /// Unwrap into the inner source.
    pub fn into_inner(self) -> R {
        self.inner
    }
}

impl<R: Read> Read for SeekReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.inner.read(buf)
    }
}

impl<R: Seek> Seek for SeekReader<R> {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.inner.seek(pos)
    }
}

impl<R: Seek> SeekReader<R> {
    /// Current stream position.
    pub fn position(&mut self) -> CoreResult<u64> {
        Ok(self.inner.stream_position()?)
    }
}

/// Adapter presenting an in-memory cursor as a [`SeekRead`] reader.
///
/// This is the usual source for already-loaded TIFF bytes.
pub type CursorReader = SeekReader<Cursor<Vec<u8>>>;

/// Build a [`CursorReader`] over owned bytes.
pub fn cursor_reader(data: Vec<u8>) -> CursorReader {
    SeekReader::new(Cursor::new(data))
}

/// Build a plain `Cursor<Vec<u8>>` source.
pub fn cursor(data: Vec<u8>) -> Cursor<Vec<u8>> {
    Cursor::new(data)
}

/// Read exactly `buf.len()` bytes at `offset` from any [`SeekRead`].
pub fn read_exact_at<R: SeekRead>(reader: &mut R, offset: u64, buf: &mut [u8]) -> CoreResult<()> {
    reader.read_exact_at(offset, buf)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cursor_reader_round_trip() -> CoreResult<()> {
        let mut reader = cursor_reader(b"hello world".to_vec());
        let mut buf = [0u8; 5];
        reader.read_exact_at(6, &mut buf)?;
        assert_eq!(&buf, b"world");
        // Position restored to where it was (start).
        assert_eq!(reader.position().unwrap(), 0);
        let mut head = [0u8; 5];
        reader.read_exact_at(0, &mut head)?;
        assert_eq!(&head, b"hello");
        Ok::<(), crate::error::TiffCoreError>(())
    }

    #[test]
    fn plain_cursor_is_seek_read() -> CoreResult<()> {
        let mut cur = cursor(vec![1, 2, 3, 4]);
        let mut buf = [0u8; 2];
        cur.read_exact_from(2, &mut buf)?;
        assert_eq!(buf, [3, 4]);
        assert_eq!(cur.position(), 4);
        Ok::<(), crate::error::TiffCoreError>(())
    }

    #[test]
    fn read_beyond_end_errors() {
        let mut reader = cursor_reader(vec![1, 2, 3]);
        let mut buf = [0u8; 4];
        assert!(reader.read_exact_at(0, &mut buf).is_err());
    }
}

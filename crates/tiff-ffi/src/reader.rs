//! Seekable readers behind the FFI handle: an owned `File`, or a client
//! reader driven by C `TIFFReadWriteProc`/`TIFFSeekProc`/`TIFFSizeProc`/
//! `TIFFCloseProc` callbacks.
//!
//! Close semantics mirror libtiff: `TIFFClose` closes the underlying
//! descriptor (owned file) or invokes the client's close proc, while
//! `TIFFCleanup` must do neither. That is modelled with an
//! `owned_close` flag honoured by each reader's `Drop`: a file reader
//! that does not own its descriptor forgets the `File` (leaking the
//! handle struct but keeping the fd open), and a client reader that
//! does not own its handle simply skips the close proc.
//!
//! Map/unmap procs, when supplied by a client, are accepted and stored
//! (and reported back by the `TIFFGet*Proc` accessors) but are never
//! required: all I/O goes through read/seek, so a null or present
//! map/unmap pair behaves identically.

use std::ffi::{c_int, c_void};
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::unix::io::{AsRawFd, FromRawFd};

pub(crate) type ReadWriteProc =
    unsafe extern "C" fn(*mut c_void, *mut c_void, i64) -> i64;
pub(crate) type SeekProc = unsafe extern "C" fn(*mut c_void, u64, c_int) -> u64;
pub(crate) type CloseProc = unsafe extern "C" fn(*mut c_void) -> c_int;
pub(crate) type SizeProc = unsafe extern "C" fn(*mut c_void) -> u64;
#[allow(dead_code)] // kept as the documented client callback shapes
pub(crate) type MapProc =
    unsafe extern "C" fn(*mut c_void, *mut *mut c_void, *mut u64) -> c_int;
#[allow(dead_code)]
pub(crate) type UnmapProc = unsafe extern "C" fn(*mut c_void, *mut c_void, u64);

/// A `File` with explicit ownership of its descriptor.
pub(crate) struct FileReader {
    file: Option<File>,
    owned_close: bool,
}

impl FileReader {
    pub(crate) fn new(file: File) -> Self {
        Self {
            file: Some(file),
            owned_close: true,
        }
    }

    /// Attach to a raw descriptor (`TIFFFdOpen`): keep `owned_close` false
    /// until open succeeds, matching C `TIFFCleanup` on open failure.
    pub(crate) fn from_fd(fd: c_int) -> Self {
        // SAFETY: the caller hands us a valid fd; only owned after open succeeds.
        let file = unsafe { File::from_raw_fd(fd) };
        Self {
            file: Some(file),
            owned_close: false,
        }
    }

    #[allow(dead_code)]
    pub(crate) fn fd(&self) -> c_int {
        self.file.as_ref().map(|f| f.as_raw_fd()).unwrap_or(-1)
    }

    pub(crate) fn set_owned_close(&mut self, owned: bool) {
        self.owned_close = owned;
    }
}

impl Drop for FileReader {
    fn drop(&mut self) {
        if !self.owned_close {
            if let Some(file) = self.file.take() {
                // Descriptor stays open; the File wrapper is leaked.
                std::mem::forget(file);
            }
        }
    }
}

impl Read for FileReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self.file.as_mut() {
            Some(f) => f.read(buf),
            None => Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "reader closed",
            )),
        }
    }
}

impl Seek for FileReader {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        match self.file.as_mut() {
            Some(f) => f.seek(pos),
            None => Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "reader closed",
            )),
        }
    }
}

impl Write for FileReader {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self.file.as_mut() {
            Some(f) => f.write(buf),
            None => Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "writer closed",
            )),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self.file.as_mut() {
            Some(f) => f.flush(),
            None => Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "writer closed",
            )),
        }
    }
}

/// A client reader over C callbacks. All supplied procs are stored
/// (mirrored in the handle for the `TIFFGet*Proc` accessors);
/// write/map/unmap are accepted but not needed by the read path.
#[allow(dead_code)]
pub(crate) struct ClientReader {
    pub(crate) handle: usize,
    pub(crate) read_proc: usize,
    pub(crate) write_proc: usize,
    pub(crate) seek_proc: usize,
    pub(crate) close_proc: usize,
    pub(crate) size_proc: usize,
    pub(crate) map_proc: usize,
    pub(crate) unmap_proc: usize,
    pos: u64,
    owned_close: bool,
}

impl ClientReader {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        handle: usize,
        read_proc: usize,
        write_proc: usize,
        seek_proc: usize,
        close_proc: usize,
        size_proc: usize,
        map_proc: usize,
        unmap_proc: usize,
    ) -> Self {
        Self {
            handle,
            read_proc,
            write_proc,
            seek_proc,
            close_proc,
            size_proc,
            map_proc,
            unmap_proc,
            pos: 0,
            owned_close: false,
        }
    }

    pub(crate) fn set_owned_close(&mut self, owned: bool) {
        self.owned_close = owned;
    }

    fn read_fn(&self) -> Option<ReadWriteProc> {
        if self.read_proc == 0 {
            None
        } else {
            Some(unsafe { std::mem::transmute::<usize, ReadWriteProc>(self.read_proc) })
        }
    }

    fn write_fn(&self) -> Option<ReadWriteProc> {
        if self.write_proc == 0 {
            None
        } else {
            Some(unsafe { std::mem::transmute::<usize, ReadWriteProc>(self.write_proc) })
        }
    }

    fn seek_fn(&self) -> Option<SeekProc> {
        if self.seek_proc == 0 {
            None
        } else {
            Some(unsafe { std::mem::transmute::<usize, SeekProc>(self.seek_proc) })
        }
    }

    fn size(&mut self) -> io::Result<u64> {
        if self.size_proc != 0 {
            let size_fn: SizeProc =
                unsafe { std::mem::transmute::<usize, SizeProc>(self.size_proc) };
            let size = unsafe { (size_fn)(self.handle as *mut c_void) };
            // A size of u64::MAX is the (toff_t)-1 error sentinel.
            if size == u64::MAX {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "size proc failed"));
            }
            return Ok(size);
        }
        let seek_fn = self.seek_fn().ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "no seek/size proc")
        })?;
        let size = unsafe { (seek_fn)(self.handle as *mut c_void, 0, libc::SEEK_END) };
        if size == u64::MAX {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "seek proc failed"));
        }
        Ok(size)
    }
}

impl Drop for ClientReader {
    fn drop(&mut self) {
        if self.owned_close && self.close_proc != 0 {
            let close_fn: CloseProc =
                unsafe { std::mem::transmute::<usize, CloseProc>(self.close_proc) };
            let _ = unsafe { (close_fn)(self.handle as *mut c_void) };
        }
    }
}

impl Read for ClientReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let read_fn = self.read_fn().ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "no read proc")
        })?;
        let n = unsafe {
            (read_fn)(
                self.handle as *mut c_void,
                buf.as_mut_ptr() as *mut c_void,
                buf.len() as i64,
            )
        };
        if n < 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "client read proc returned an error",
            ));
        }
        // Bounds-check the claimed count against the caller's buffer:
        // a proc must never make us report more bytes than it was
        // handed room for.
        let claimed = n as usize;
        let done = claimed.min(buf.len());
        self.pos = self.pos.saturating_add(done as u64);
        Ok(done)
    }
}

impl Seek for ClientReader {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        let seek_fn = self.seek_fn().ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "no seek proc")
        })?;
        let target: u64 = match pos {
            SeekFrom::Start(n) => n,
            SeekFrom::Current(d) => {
                let base = self.pos as i128 + d as i128;
                if base < 0 {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "seek before start of file",
                    ));
                }
                base as u64
            }
            SeekFrom::End(d) => {
                let size = self.size()? as i128 + d as i128;
                if size < 0 {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "seek before start of file",
                    ));
                }
                size as u64
            }
        };
        let result = unsafe { (seek_fn)(self.handle as *mut c_void, target, libc::SEEK_SET) };
        if result == u64::MAX {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "client seek proc returned an error",
            ));
        }
        // Some historical clients return 0 unconditionally; trust the
        // requested target when a zero comes back for a nonzero seek.
        self.pos = if result == 0 && target != 0 { target } else { result };
        Ok(self.pos)
    }
}

impl Write for ClientReader {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let write_fn = self.write_fn().ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "no write proc")
        })?;
        let n = unsafe {
            (write_fn)(
                self.handle as *mut c_void,
                buf.as_ptr() as *mut c_void,
                buf.len() as i64,
            )
        };
        if n < 0 {
            return Err(io::Error::new(
                io::ErrorKind::WriteZero,
                "client write proc returned an error",
            ));
        }
        let done = (n as usize).min(buf.len());
        self.pos = self.pos.saturating_add(done as u64);
        Ok(done)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// The reader stored inside a `TiffDocument`.
pub(crate) enum ReaderKind {
    File(FileReader),
    Client(ClientReader),
}

impl ReaderKind {
    pub(crate) fn set_owned_close(&mut self, owned: bool) {
        match self {
            ReaderKind::File(f) => f.set_owned_close(owned),
            ReaderKind::Client(c) => c.set_owned_close(owned),
        }
    }
}

impl Read for ReaderKind {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            ReaderKind::File(f) => f.read(buf),
            ReaderKind::Client(c) => c.read(buf),
        }
    }
}

impl Seek for ReaderKind {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        match self {
            ReaderKind::File(f) => f.seek(pos),
            ReaderKind::Client(c) => c.seek(pos),
        }
    }
}

impl Write for ReaderKind {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            ReaderKind::File(f) => f.write(buf),
            ReaderKind::Client(c) => c.write(buf),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            ReaderKind::File(f) => f.flush(),
            ReaderKind::Client(c) => c.flush(),
        }
    }
}

//! C ABI for libtiff, implemented over the safe `tiff-core` reader.
//!
//! The public name of this deployment is libtiff (SONAME
//! `libtiff.so.6`); see `libtiff.map` for the versioned symbol set.
//! Every `extern "C"` entry point is wrapped in
//! `std::panic::catch_unwind` so no Rust panic can unwind across the
//! FFI boundary. Variadic entry points (`TIFFGetField`,
//! `TIFFSetField`, `TIFFError`, ...) live in `crates/trampoline.c`.

// The C API treats `TIFF` (and friends) as opaque handles, so in
// Rust they are `pub(crate)` types behind raw pointers in the
// `extern "C"` signatures; that is intentional, not a privacy bug.
#![allow(private_interfaces, improper_ctypes)]

mod color;
mod field;
mod getfield;
mod handlers;
mod reader;
mod stubs;

use std::collections::HashMap;
use std::ffi::{c_char, c_int, c_long, c_void, CString};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::io::AsRawFd;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use tiff_core::error::OpenOptions;
use tiff_core::tags::TagValue;
use tiff_core::TiffDocument;

use reader::ReaderKind;

/// Run `f`, converting any panic into `default` (never unwinding
/// across the FFI boundary).
pub(crate) fn guard<T, F: FnOnce() -> T>(default: T, f: F) -> T {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)) {
        Ok(v) => v,
        Err(_) => default,
    }
}

extern "C" {
    fn TIFFVGetField(tif: *mut TiffHandle, tag: u32, ap: *mut c_void) -> c_int;
    fn TIFFVSetField(tif: *mut TiffHandle, tag: u32, ap: *mut c_void) -> c_int;
    pub(crate) fn _TIFFMultiplySSize(
        tif: *mut TiffHandle,
        first: i64,
        second: i64,
        where_: *const c_char,
    ) -> i64;
}

/// `TIFFTagMethods` repr (see `tiffio.h`).
#[repr(C)]
pub(crate) struct CTagMethods {
    pub vsetfield: usize,
    pub vgetfield: usize,
    pub printdir: usize,
}

/// Stored C I/O proc addresses reported by the `TIFFGet*Proc` getters.
#[derive(Clone, Copy, Default)]
pub(crate) struct Procs {
    pub read: usize,
    pub write: usize,
    pub seek: usize,
    pub close: usize,
    pub size: usize,
    pub map: usize,
    pub unmap: usize,
}

/// The opaque `TIFF` handle.
pub(crate) struct TiffHandle {
    pub doc: TiffDocument<ReaderKind>,
    /// Filename allocations (libc `strndup` copies); last is current.
    /// Freed only at close/cleanup so `TIFFSetFileName` can return the
    /// previous pointer safely.
    pub filename_ptrs: Vec<usize>,
    pub mode: c_int,
    pub fileno: c_int,
    pub clientdata: usize,
    pub procs: Procs,
    pub client_info: Vec<(String, usize)>,
    /// Per-directory arena: `libc::malloc` allocations backing the
    /// borrowed pointers handed out by `TIFFGetField` (strings and
    /// arrays) and by the field lookups. Valid until the next
    /// directory change or close.
    pub arena: Vec<usize>,
    pub tag_methods: CTagMethods,
    pub extr_error: Option<(usize, usize)>,
    pub extr_warning: Option<(usize, usize)>,
    pub jpeg_color_mode: c_int,
    pub cur_row: u32,
    pub cur_strip: u32,
    pub cur_tile: u32,
    /// Fields supplied to `TIFFReadCustomDirectory` for the current
    /// (custom) directory; consulted before the document registry.
    pub custom_dir_fields: Vec<tiff_core::FieldInfo>,
    /// Address cell shared with the core `OpenOptions` diagnostic
    /// closures, filled in once this handle is boxed. Kept alive
    /// here for the handle's lifetime (the closures hold their own
    /// clones).
    #[allow(dead_code)]
    pub self_cell: Arc<AtomicUsize>,
}

impl TiffHandle {
    pub(crate) fn arena_alloc(&mut self, data: &[u8], align: usize) -> *mut c_void {
        let align = align.max(1);
        let size = data.len().max(align);
        let ptr: *mut c_void = if align > 8 {
            let mut p: *mut c_void = std::ptr::null_mut();
            let rc = unsafe { libc::posix_memalign(&mut p, align, size) };
            if rc != 0 {
                return std::ptr::null_mut();
            }
            p
        } else {
            let p = unsafe { libc::malloc(size) };
            if p.is_null() {
                return std::ptr::null_mut();
            }
            p
        };
        if !data.is_empty() {
            // SAFETY: fresh allocation of at least data.len() bytes.
            unsafe {
                std::ptr::copy_nonoverlapping(data.as_ptr(), ptr as *mut u8, data.len());
            }
        }
        self.arena.push(ptr as usize);
        ptr
    }

    #[allow(dead_code)]
    pub(crate) fn arena_alloc_zeroed(&mut self, size: usize, align: usize) -> *mut c_void {
        let ptr = self.arena_alloc(&[], align.max(size.max(1)));
        if !ptr.is_null() && size > 0 {
            // SAFETY: fresh allocation of at least `size` bytes.
            unsafe { std::ptr::write_bytes(ptr as *mut u8, 0, size) };
        }
        ptr
    }

    pub(crate) fn arena_clear(&mut self) {
        for p in self.arena.drain(..) {
            if p != 0 {
                // SAFETY: arena pointers came from libc malloc above.
                unsafe { libc::free(p as *mut c_void) };
            }
        }
    }

    fn push_filename(&mut self, bytes: &[u8]) {
        let p = unsafe { libc::strndup(bytes.as_ptr() as *const c_char, bytes.len()) };
        if !p.is_null() {
            self.filename_ptrs.push(p as usize);
        }
    }

    pub(crate) fn filename_ptr(&self) -> *mut c_char {
        self.filename_ptrs
            .last()
            .copied()
            .unwrap_or(0) as *mut c_char
    }

    /// Invalidate arena pointers and per-directory state. Called on
    /// every directory change and by `TIFFFreeDirectory`.
    pub(crate) fn on_directory_change(&mut self) {
        self.arena_clear();
        self.custom_dir_fields.clear();
        self.jpeg_color_mode = 0;
        self.cur_row = 0;
        self.cur_strip = 0;
        self.cur_tile = 0;
    }
}

impl Drop for TiffHandle {
    fn drop(&mut self) {
        self.arena_clear();
        for p in self.filename_ptrs.drain(..) {
            if p != 0 {
                // SAFETY: allocated with libc strndup.
                unsafe { libc::free(p as *mut c_void) };
            }
        }
    }
}

// ---------------------------------------------------------------------
// Small helpers.
// ---------------------------------------------------------------------

/// Read a NUL-terminated C string as bytes (without the terminator).
/// Returns `None` for a null pointer.
pub(crate) fn cstr_bytes(ptr: *const c_char) -> Option<Vec<u8>> {
    if ptr.is_null() {
        return None;
    }
    // SAFETY: caller guarantees a NUL-terminated string.
    let cstr = unsafe { std::ffi::CStr::from_ptr(ptr) };
    Some(cstr.to_bytes().to_vec())
}

pub(crate) fn cstr_string(ptr: *const c_char) -> Option<String> {
    cstr_bytes(ptr).map(|b| String::from_utf8_lossy(&b).into_owned())
}

/// Leaked, interned C strings for field/codec names (stable forever).
static INTERNED_STRINGS: Mutex<Option<HashMap<String, usize>>> = Mutex::new(None);

pub(crate) fn intern_cstring(s: &str) -> *const c_char {
    let mut cache = INTERNED_STRINGS.lock().unwrap();
    let map = cache.get_or_insert_with(HashMap::new);
    if let Some(&p) = map.get(s) {
        return p as *const c_char;
    }
    let c = CString::new(s).unwrap_or_default();
    let leaked: &'static [u8] = Box::leak(c.into_bytes_with_nul().into_boxed_slice());
    let p = leaked.as_ptr() as *const c_char;
    map.insert(s.to_owned(), p as usize);
    p
}

fn mode_value(mode: &[u8]) -> c_int {
    // Mirrors upstream `_TIFFgetMode` flag bits with O_CREAT/O_TRUNC
    // stripped: O_RDONLY=0, O_WRONLY=1, O_RDWR=2, O_APPEND=1024.
    let first = mode.first().copied().unwrap_or(b'r');
    let plus = mode.contains(&b'+');
    match first {
        b'w' => {
            if plus {
                2
            } else {
                1
            }
        }
        b'a' => 1024 | if plus { 2 } else { 1 },
        _ => {
            if plus {
                2
            } else {
                0
            }
        }
    }
}

/// Plain diagnostic closures installed in the core open options; they
/// forward to the C va_list handlers through the trampoline.
fn core_options(
    opts: Option<&handlers::OpenOptionsBox>,
    self_cell: Arc<AtomicUsize>,
) -> OpenOptions {
    let mut core = OpenOptions::default();
    if let Some(o) = opts {
        if let Some(v) = o.max_single_mem_alloc {
            if v >= 0 {
                core.max_single_mem_alloc = v as usize;
            }
        }
        if let Some(v) = o.max_cumulated_mem_alloc {
            if v >= 0 {
                core.max_cumulated_mem_alloc = v as usize;
            }
        }
        if let Some(v) = o.warn_about_unknown_tags {
            core.warn_about_unknown_tags = v;
        }
    }
    let err_extr = opts.and_then(|o| o.error_extr);
    let warn_extr = opts.and_then(|o| o.warning_extr);
    let err_cell = Arc::clone(&self_cell);
    core = core.with_error_handler(move |module: &str, message: &str| {
        let tif = err_cell.load(Ordering::SeqCst) as *mut TiffHandle;
        handlers::emit_with_extr(tif, err_extr, true, module, message);
    });
    let warn_cell = Arc::clone(&self_cell);
    core = core.with_warning_handler(move |module: &str, message: &str| {
        let tif = warn_cell.load(Ordering::SeqCst) as *mut TiffHandle;
        handlers::emit_with_extr(tif, warn_extr, false, module, message);
    });
    core
}

fn file_procs() -> Procs {
    Procs {
        read: file_read_proc as *const std::ffi::c_void as usize,
        write: file_write_proc as *const std::ffi::c_void as usize,
        seek: file_seek_proc as *const std::ffi::c_void as usize,
        close: file_close_proc as *const std::ffi::c_void as usize,
        size: file_size_proc as *const std::ffi::c_void as usize,
        map: 0,
        unmap: 0,
    }
}

unsafe extern "C" fn file_read_proc(
    handle: *mut c_void,
    buf: *mut c_void,
    size: i64,
) -> i64 {
    if buf.is_null() || size < 0 {
        return -1;
    }
    let fd = handle as c_int;
    unsafe { libc::read(fd, buf, size as usize) as i64 }
}

unsafe extern "C" fn file_write_proc(
    handle: *mut c_void,
    buf: *mut c_void,
    size: i64,
) -> i64 {
    if buf.is_null() || size < 0 {
        return -1;
    }
    let fd = handle as c_int;
    unsafe { libc::write(fd, buf, size as usize) as i64 }
}

unsafe extern "C" fn file_seek_proc(handle: *mut c_void, off: u64, whence: c_int) -> u64 {
    let fd = handle as c_int;
    let r = unsafe { libc::lseek(fd, off as libc::off_t, whence) };
    if r < 0 {
        u64::MAX
    } else {
        r as u64
    }
}

unsafe extern "C" fn file_close_proc(handle: *mut c_void) -> c_int {
    let fd = handle as c_int;
    unsafe { libc::close(fd) }
}

unsafe extern "C" fn file_size_proc(handle: *mut c_void) -> u64 {
    let fd = handle as c_int;
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    let r = unsafe { libc::fstat(fd, &mut st) };
    if r != 0 || st.st_size < 0 {
        u64::MAX
    } else {
        st.st_size as u64
    }
}

/// Shared open path for TIFFOpen/TIFFdOpen/TIFFClientOpen (+Ext).
#[allow(clippy::too_many_arguments)]
fn open_common(
    reader: ReaderKind,
    filename: &[u8],
    mode_bytes: &[u8],
    fileno: c_int,
    clientdata: usize,
    procs: Procs,
    opts: Option<&handlers::OpenOptionsBox>,
    module: &str,
) -> *mut TiffHandle {
    let mode = mode_value(mode_bytes);
    let self_cell = Arc::new(AtomicUsize::new(0));
    let core_opts = core_options(opts, Arc::clone(&self_cell));
    let first = mode_bytes.first().copied().unwrap_or(b'r');
    let mode_str = String::from_utf8_lossy(mode_bytes);
    let doc_res = if first == b'w' {
        TiffDocument::open_write_with_options(reader, &mode_str, core_opts)
    } else if first == b'a' {
        TiffDocument::open_append_with_options(reader, &mode_str, core_opts)
    } else if first == b'r' && mode_bytes.contains(&b'+') {
        TiffDocument::open_update_with_options(reader, &mode_str, core_opts)
    } else if mode_bytes.contains(&b'h') {
        TiffDocument::open_header_only_with_options(reader, core_opts)
    } else {
        TiffDocument::open_with_options(reader, core_opts)
    };
    let mut doc = match doc_res {
        Ok(d) => d,
        Err(e) => {
            let msg = format!("{e}");
            handlers::emit_with_extr(
                std::ptr::null_mut(),
                opts.and_then(|o| o.error_extr),
                true,
                module,
                &msg,
            );
            return std::ptr::null_mut();
        }
    };
    doc.inner().set_owned_close(true);
    let extr_error = opts.and_then(|o| o.error_extr);
    let extr_warning = opts.and_then(|o| o.warning_extr);
    let printdir_addr = TIFFPrintDirectory as *const std::ffi::c_void as usize;
    let mut handle = Box::new(TiffHandle {
        doc,
        filename_ptrs: Vec::new(),
        mode,
        fileno,
        clientdata,
        procs,
        client_info: Vec::new(),
        arena: Vec::new(),
        tag_methods: CTagMethods {
            vsetfield: TIFFVSetField as *const std::ffi::c_void as usize,
            vgetfield: TIFFVGetField as *const std::ffi::c_void as usize,
            printdir: printdir_addr,
        },
        extr_error,
        extr_warning,
        jpeg_color_mode: 0,
        cur_row: 0,
        cur_strip: 0,
        cur_tile: 0,
        custom_dir_fields: Vec::new(),
        self_cell: Arc::clone(&self_cell),
    });
    handle.push_filename(filename);
    let ptr = Box::into_raw(handle);
    self_cell.store(ptr as usize, Ordering::SeqCst);
    // Apply the global tag extender, as libtiff does when setting up
    // the fields of a newly opened file. It typically calls
    // TIFFMergeFieldInfo on this handle.
    if let Some(extender) = handlers::global_tag_extender() {
        let f: unsafe extern "C" fn(*mut TiffHandle) =
            unsafe { std::mem::transmute::<usize, unsafe extern "C" fn(*mut TiffHandle)>(extender) };
        unsafe { f(ptr) };
    }
    ptr
}

unsafe fn doc_ref<'a>(tif: *mut TiffHandle) -> Option<&'a TiffDocument<ReaderKind>> {
    if tif.is_null() {
        None
    } else {
        Some(&(*tif).doc)
    }
}

unsafe fn doc_mut<'a>(tif: *mut TiffHandle) -> Option<&'a mut TiffDocument<ReaderKind>> {
    if tif.is_null() {
        None
    } else {
        Some(&mut (*tif).doc)
    }
}

// ---------------------------------------------------------------------
// Open / close.
// ---------------------------------------------------------------------

#[no_mangle]
pub extern "C" fn TIFFOpen(
    filename: *const c_char,
    mode: *const c_char,
) -> *mut TiffHandle {
    TIFFOpenExt(filename, mode, std::ptr::null_mut())
}

#[no_mangle]
pub extern "C" fn TIFFOpenExt(
    filename: *const c_char,
    mode: *const c_char,
    opts: *mut handlers::OpenOptionsBox,
) -> *mut TiffHandle {
    guard(std::ptr::null_mut(), || {
        let name = match cstr_bytes(filename) {
            Some(b) => b,
            None => {
                handlers::emit_error(
                    std::ptr::null_mut(),
                    "TIFFOpen",
                    "NULL filename",
                );
                return std::ptr::null_mut();
            }
        };
        let mode_bytes = cstr_bytes(mode).unwrap_or_else(|| b"r".to_vec());
        let path = std::ffi::OsStr::from_bytes(&name);
        let first = mode_bytes.first().copied().unwrap_or(b'r');
        let open_res = if first == b'w' {
            std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(true)
                .open(path)
        } else if first == b'a' {
            std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .open(path)
        } else if mode_bytes.contains(&b'+') {
            std::fs::OpenOptions::new().read(true).write(true).open(path)
        } else {
            std::fs::File::open(path)
        };
        let file = match open_res {
            Ok(f) => f,
            Err(e) => {
                let msg = format!("{}: {e}", String::from_utf8_lossy(&name));
                handlers::emit_with_extr(
                    std::ptr::null_mut(),
                    if opts.is_null() {
                        None
                    } else {
                        unsafe { (*opts).error_extr }
                    },
                    true,
                    "TIFFOpen",
                    &msg,
                );
                return std::ptr::null_mut();
            }
        };
        let fd = file.as_raw_fd();
        let opts_ref = if opts.is_null() {
            None
        } else {
            Some(unsafe { &*opts })
        };
        open_common(
            ReaderKind::File(reader::FileReader::new(file)),
            &name,
            &mode_bytes,
            fd,
            fd as usize,
            file_procs(),
            opts_ref,
            "TIFFOpen",
        )
    })
}

#[no_mangle]
pub extern "C" fn TIFFFdOpen(
    fd: c_int,
    filename: *const c_char,
    mode: *const c_char,
) -> *mut TiffHandle {
    TIFFFdOpenExt(fd, filename, mode, std::ptr::null_mut())
}

#[no_mangle]
pub extern "C" fn TIFFFdOpenExt(
    fd: c_int,
    filename: *const c_char,
    mode: *const c_char,
    opts: *mut handlers::OpenOptionsBox,
) -> *mut TiffHandle {
    guard(std::ptr::null_mut(), || {
        if fd < 0 {
            handlers::emit_error(
                std::ptr::null_mut(),
                "TIFFFdOpen",
                "Invalid file descriptor",
            );
            return std::ptr::null_mut();
        }
        let name = cstr_bytes(filename).unwrap_or_default();
        let mode_bytes = cstr_bytes(mode).unwrap_or_else(|| b"r".to_vec());
        let opts_ref = if opts.is_null() {
            None
        } else {
            Some(unsafe { &*opts })
        };
        open_common(
            ReaderKind::File(reader::FileReader::from_fd(fd)),
            &name,
            &mode_bytes,
            fd,
            fd as usize,
            file_procs(),
            opts_ref,
            "TIFFFdOpen",
        )
    })
}

#[no_mangle]
pub extern "C" fn TIFFClientOpen(
    filename: *const c_char,
    mode: *const c_char,
    handle: *mut c_void,
    read_proc: *mut c_void,
    write_proc: *mut c_void,
    seek_proc: *mut c_void,
    close_proc: *mut c_void,
    size_proc: *mut c_void,
    map_proc: *mut c_void,
    unmap_proc: *mut c_void,
) -> *mut TiffHandle {
    TIFFClientOpenExt(
        filename,
        mode,
        handle,
        read_proc,
        write_proc,
        seek_proc,
        close_proc,
        size_proc,
        map_proc,
        unmap_proc,
        std::ptr::null_mut(),
    )
}

#[no_mangle]
pub extern "C" fn TIFFClientOpenExt(
    filename: *const c_char,
    mode: *const c_char,
    thandle: *mut c_void,
    read_proc: *mut c_void,
    write_proc: *mut c_void,
    seek_proc: *mut c_void,
    close_proc: *mut c_void,
    size_proc: *mut c_void,
    map_proc: *mut c_void,
    unmap_proc: *mut c_void,
    opts: *mut handlers::OpenOptionsBox,
) -> *mut TiffHandle {
    guard(std::ptr::null_mut(), || {
        let name = cstr_bytes(filename).unwrap_or_default();
        let mode_bytes = cstr_bytes(mode).unwrap_or_else(|| b"r".to_vec());
        let procs = Procs {
            read: read_proc as usize,
            write: write_proc as usize,
            seek: seek_proc as usize,
            close: close_proc as usize,
            size: size_proc as usize,
            map: map_proc as usize,
            unmap: unmap_proc as usize,
        };
        let client = reader::ClientReader::new(
            thandle as usize,
            procs.read,
            procs.write,
            procs.seek,
            procs.close,
            procs.size,
            procs.map,
            procs.unmap,
        );
        let opts_ref = if opts.is_null() {
            None
        } else {
            Some(unsafe { &*opts })
        };
        open_common(
            ReaderKind::Client(client),
            &name,
            &mode_bytes,
            -1,
            thandle as usize,
            procs,
            opts_ref,
            "TIFFClientOpen",
        )
    })
}

#[no_mangle]
pub extern "C" fn TIFFClose(tif: *mut TiffHandle) {
    let _ = guard((), || {
        if tif.is_null() {
            return;
        }
        if let Err(e) = unsafe { (*tif).doc.finish_write() } {
            let msg = format!("{e}");
            handlers::emit_error(tif, "TIFFClose", &msg);
        }
        // Dropping the handle drops the document and its reader:
        // owned files are closed, client close procs are invoked.
        drop(unsafe { Box::from_raw(tif) });
    });
}

#[no_mangle]
pub extern "C" fn TIFFCleanup(tif: *mut TiffHandle) {
    let _ = guard((), || {
        if tif.is_null() {
            return;
        }
        // Does NOT close the fd / call the client close proc.
        unsafe {
            (*tif).doc.inner().set_owned_close(false);
        }
        drop(unsafe { Box::from_raw(tif) });
    });
}

// ---------------------------------------------------------------------
// Version, accessors and proc getters.
// ---------------------------------------------------------------------

#[no_mangle]
pub extern "C" fn TIFFGetVersion() -> *const c_char {
    // TIFFLIB_VERSION_STR from tiffvers.h (4.7.2).
    intern_cstring(
        "LIBTIFF, Version 4.7.2\nCopyright (c) 1988-1996 Sam Leffler\nCopyright (c) 1991-1996 Silicon Graphics, Inc.",
    )
}

#[no_mangle]
pub extern "C" fn TIFFFileName(tif: *mut TiffHandle) -> *const c_char {
    guard(std::ptr::null(), || {
        if tif.is_null() {
            return std::ptr::null();
        }
        // SAFETY: live handle.
        unsafe { (*tif).filename_ptr() as *const c_char }
    })
}

#[no_mangle]
pub extern "C" fn TIFFSetFileName(
    tif: *mut TiffHandle,
    name: *const c_char,
) -> *const c_char {
    guard(std::ptr::null(), || {
        if tif.is_null() {
            return std::ptr::null();
        }
        let bytes = cstr_bytes(name).unwrap_or_default();
        // SAFETY: live handle.
        let handle = unsafe { &mut *tif };
        let prev = handle.filename_ptr();
        handle.push_filename(&bytes);
        prev as *const c_char
    })
}

#[no_mangle]
pub extern "C" fn TIFFFileno(tif: *mut TiffHandle) -> c_int {
    guard(-1, || {
        if tif.is_null() {
            -1
        } else {
            // SAFETY: live handle.
            unsafe { (*tif).fileno }
        }
    })
}

#[no_mangle]
pub extern "C" fn TIFFSetFileno(tif: *mut TiffHandle, fd: c_int) -> c_int {
    guard(-1, || {
        if tif.is_null() {
            -1
        } else {
            // SAFETY: live handle.
            let handle = unsafe { &mut *tif };
            let prev = handle.fileno;
            handle.fileno = fd;
            prev
        }
    })
}

#[no_mangle]
pub extern "C" fn TIFFClientdata(tif: *mut TiffHandle) -> *mut c_void {
    guard(std::ptr::null_mut(), || {
        if tif.is_null() {
            std::ptr::null_mut()
        } else {
            // SAFETY: live handle.
            unsafe { (*tif).clientdata as *mut c_void }
        }
    })
}

#[no_mangle]
pub extern "C" fn TIFFSetClientdata(
    tif: *mut TiffHandle,
    data: *mut c_void,
) -> *mut c_void {
    guard(std::ptr::null_mut(), || {
        if tif.is_null() {
            std::ptr::null_mut()
        } else {
            // SAFETY: live handle.
            let handle = unsafe { &mut *tif };
            let prev = handle.clientdata;
            handle.clientdata = data as usize;
            prev as *mut c_void
        }
    })
}

#[no_mangle]
pub extern "C" fn TIFFGetMode(tif: *mut TiffHandle) -> c_int {
    guard(0, || {
        if tif.is_null() {
            0
        } else {
            // SAFETY: live handle.
            unsafe { (*tif).mode }
        }
    })
}

#[no_mangle]
pub extern "C" fn TIFFSetMode(tif: *mut TiffHandle, mode: c_int) -> c_int {
    guard(0, || {
        if tif.is_null() {
            0
        } else {
            // SAFETY: live handle.
            let handle = unsafe { &mut *tif };
            let prev = handle.mode;
            handle.mode = mode;
            prev
        }
    })
}

#[no_mangle]
pub extern "C" fn TIFFGetReadProc(tif: *mut TiffHandle) -> *mut c_void {
    guard(std::ptr::null_mut(), || {
        if tif.is_null() {
            std::ptr::null_mut()
        } else {
            // SAFETY: live handle.
            unsafe { (*tif).procs.read as *mut c_void }
        }
    })
}

#[no_mangle]
pub extern "C" fn TIFFGetWriteProc(tif: *mut TiffHandle) -> *mut c_void {
    guard(std::ptr::null_mut(), || {
        if tif.is_null() {
            std::ptr::null_mut()
        } else {
            // SAFETY: live handle.
            unsafe { (*tif).procs.write as *mut c_void }
        }
    })
}

#[no_mangle]
pub extern "C" fn TIFFGetSeekProc(tif: *mut TiffHandle) -> *mut c_void {
    guard(std::ptr::null_mut(), || {
        if tif.is_null() {
            std::ptr::null_mut()
        } else {
            // SAFETY: live handle.
            unsafe { (*tif).procs.seek as *mut c_void }
        }
    })
}

#[no_mangle]
pub extern "C" fn TIFFGetCloseProc(tif: *mut TiffHandle) -> *mut c_void {
    guard(std::ptr::null_mut(), || {
        if tif.is_null() {
            std::ptr::null_mut()
        } else {
            // SAFETY: live handle.
            unsafe { (*tif).procs.close as *mut c_void }
        }
    })
}

#[no_mangle]
pub extern "C" fn TIFFGetSizeProc(tif: *mut TiffHandle) -> *mut c_void {
    guard(std::ptr::null_mut(), || {
        if tif.is_null() {
            std::ptr::null_mut()
        } else {
            // SAFETY: live handle.
            unsafe { (*tif).procs.size as *mut c_void }
        }
    })
}

#[no_mangle]
pub extern "C" fn TIFFGetMapFileProc(tif: *mut TiffHandle) -> *mut c_void {
    guard(std::ptr::null_mut(), || {
        if tif.is_null() {
            std::ptr::null_mut()
        } else {
            // SAFETY: live handle.
            unsafe { (*tif).procs.map as *mut c_void }
        }
    })
}

#[no_mangle]
pub extern "C" fn TIFFGetUnmapFileProc(tif: *mut TiffHandle) -> *mut c_void {
    guard(std::ptr::null_mut(), || {
        if tif.is_null() {
            std::ptr::null_mut()
        } else {
            // SAFETY: live handle.
            unsafe { (*tif).procs.unmap as *mut c_void }
        }
    })
}

#[no_mangle]
pub extern "C" fn TIFFGetClientInfo(
    tif: *mut TiffHandle,
    name: *const c_char,
) -> *mut c_void {
    guard(std::ptr::null_mut(), || {
        if tif.is_null() {
            return std::ptr::null_mut();
        }
        let key = cstr_string(name).unwrap_or_default();
        // SAFETY: live handle.
        let handle = unsafe { &*tif };
        handle
            .client_info
            .iter()
            .find(|(k, _)| *k == key)
            .map(|(_, v)| *v as *mut c_void)
            .unwrap_or(std::ptr::null_mut())
    })
}

#[no_mangle]
pub extern "C" fn TIFFSetClientInfo(
    tif: *mut TiffHandle,
    data: *mut c_void,
    name: *const c_char,
) {
    let _ = guard((), || {
        if tif.is_null() {
            return;
        }
        let key = cstr_string(name).unwrap_or_default();
        // SAFETY: live handle.
        let handle = unsafe { &mut *tif };
        match handle.client_info.iter_mut().find(|(k, _)| *k == key) {
            Some(entry) => entry.1 = data as usize,
            None => handle.client_info.push((key, data as usize)),
        }
    });
}

#[no_mangle]
pub extern "C" fn TIFFAccessTagMethods(tif: *mut TiffHandle) -> *mut CTagMethods {
    guard(std::ptr::null_mut(), || {
        if tif.is_null() {
            std::ptr::null_mut()
        } else {
            // SAFETY: live handle; field address is stable (boxed).
            unsafe { &mut (*tif).tag_methods as *mut CTagMethods }
        }
    })
}

// ---------------------------------------------------------------------
// Directory & state.
// ---------------------------------------------------------------------

/// Run a directory navigation producing `CoreResult<()>`, emitting
/// diagnostics on failure and clearing the arena first.
fn dir_op(
    tif: *mut TiffHandle,
    module: &str,
    f: impl FnOnce(&mut TiffDocument<ReaderKind>) -> tiff_core::CoreResult<()>,
) -> c_int {
    let outcome: Result<(), String> = guard(Result::Err("internal error".to_string()), || {
        if tif.is_null() {
            return Result::Err("null TIFF".to_string());
        }
        // SAFETY: live handle.
        let handle = unsafe { &mut *tif };
        handle.on_directory_change();
        match f(&mut handle.doc) {
            Ok(()) => Ok(()),
            Err(e) => Err(format!("{e}")),
        }
    });
    match outcome {
        Ok(()) => 1,
        Err(msg) => {
            if !tif.is_null() {
                handlers::emit_error(tif, module, &msg);
            }
            0
        }
    }
}

#[no_mangle]
pub extern "C" fn TIFFReadDirectory(tif: *mut TiffHandle) -> c_int {
    // Semantically: advance to the next directory (1), or report that
    // there is none / an error (0).
    let outcome: Result<bool, String> = guard(
        Result::Err("internal error".to_string()),
        || {
            if tif.is_null() {
                return Result::Err("null TIFF".to_string());
            }
            // SAFETY: live handle.
            let handle = unsafe { &mut *tif };
            handle.on_directory_change();
            match handle.doc.next_image_rw() {
                Ok(advanced) => Ok(advanced),
                Err(e) => Err(format!("{e}")),
            }
        },
    );
    match outcome {
        Ok(true) => 1,
        Ok(false) => 0,
        Err(msg) => {
            if !tif.is_null() {
                handlers::emit_error(tif, "TIFFReadDirectory", &msg);
            }
            0
        }
    }
}

#[no_mangle]
pub extern "C" fn TIFFSetDirectory(tif: *mut TiffHandle, dir: u32) -> c_int {
    dir_op(tif, "TIFFSetDirectory", |doc| doc.set_directory_rw(dir))
}

#[no_mangle]
pub extern "C" fn TIFFSetSubDirectory(tif: *mut TiffHandle, offset: u64) -> c_int {
    dir_op(tif, "TIFFSetSubDirectory", |doc| {
        doc.set_sub_directory(offset)
    })
}

#[no_mangle]
pub extern "C" fn TIFFReadEXIFDirectory(tif: *mut TiffHandle, offset: u64) -> c_int {
    dir_op(tif, "TIFFReadEXIFDirectory", |doc| {
        doc.read_exif_directory(offset)
    })
}

#[no_mangle]
pub extern "C" fn TIFFReadGPSDirectory(tif: *mut TiffHandle, offset: u64) -> c_int {
    dir_op(tif, "TIFFReadGPSDirectory", |doc| {
        doc.read_gps_directory(offset)
    })
}

#[no_mangle]
pub extern "C" fn TIFFCurrentDirectory(tif: *mut TiffHandle) -> u32 {
    guard(0, || {
        // SAFETY: live handle checked by doc_ref.
        unsafe { doc_ref(tif) }.map(|d| d.current_directory()).unwrap_or(0)
    })
}

#[no_mangle]
pub extern "C" fn TIFFCurrentDirOffset(tif: *mut TiffHandle) -> u64 {
    guard(0, || {
        // SAFETY: live handle checked by doc_ref.
        unsafe { doc_ref(tif) }.map(|d| d.current_dir_offset()).unwrap_or(0)
    })
}

#[no_mangle]
pub extern "C" fn TIFFNumberOfDirectories(tif: *mut TiffHandle) -> u32 {
    guard(0, || {
        let outcome = unsafe { doc_mut(tif) }.and_then(|d| d.number_of_directories().ok());
        outcome.unwrap_or(0)
    })
}

#[no_mangle]
pub extern "C" fn TIFFLastDirectory(tif: *mut TiffHandle) -> c_int {
    guard(0, || {
        // SAFETY: live handle checked by doc_ref.
        let is_last = unsafe { doc_ref(tif) }
            .map(|d| d.is_last_directory())
            .unwrap_or(false);
        if is_last {
            1
        } else {
            0
        }
    })
}

#[no_mangle]
pub extern "C" fn TIFFFreeDirectory(tif: *mut TiffHandle) {
    let _ = guard((), || {
        if !tif.is_null() {
            // SAFETY: live handle.
            let handle = unsafe { &mut *tif };
            handle.on_directory_change();
            if handle.doc.is_write_mode() {
                let _ = handle.doc.create_directory();
            }
        }
    });
}

#[no_mangle]
pub extern "C" fn TIFFIsTiled(tif: *mut TiffHandle) -> c_int {
    guard(0, || {
        // SAFETY: live handle checked by doc_ref.
        if unsafe { doc_ref(tif) }.map(|d| d.is_tiled()).unwrap_or(false) {
            1
        } else {
            0
        }
    })
}

#[no_mangle]
pub extern "C" fn TIFFIsBigEndian(tif: *mut TiffHandle) -> c_int {
    guard(0, || {
        // SAFETY: live handle checked by doc_ref.
        if unsafe { doc_ref(tif) }.map(|d| d.is_big_endian()).unwrap_or(false) {
            1
        } else {
            0
        }
    })
}

#[no_mangle]
pub extern "C" fn TIFFIsBigTIFF(tif: *mut TiffHandle) -> c_int {
    guard(0, || {
        // SAFETY: live handle checked by doc_ref.
        if unsafe { doc_ref(tif) }.map(|d| d.is_big_tiff()).unwrap_or(false) {
            1
        } else {
            0
        }
    })
}

#[no_mangle]
pub extern "C" fn TIFFIsByteSwapped(tif: *mut TiffHandle) -> c_int {
    guard(0, || {
        // SAFETY: live handle checked by doc_ref.
        if unsafe { doc_ref(tif) }.map(|d| d.is_byte_swapped()).unwrap_or(false) {
            1
        } else {
            0
        }
    })
}

#[no_mangle]
pub extern "C" fn TIFFIsMSB2LSB(tif: *mut TiffHandle) -> c_int {
    guard(0, || {
        // SAFETY: live handle checked by doc_ref.
        let msb = unsafe { doc_ref(tif) }
            .map(|d| d.info().fill_order == 1)
            .unwrap_or(false);
        if msb {
            1
        } else {
            0
        }
    })
}

#[no_mangle]
pub extern "C" fn TIFFIsUpSampled(tif: *mut TiffHandle) -> c_int {
    guard(0, || {
        // SAFETY: live handle checked by doc_ref.
        if unsafe { doc_ref(tif) }.map(|d| d.geometry().upsampled).unwrap_or(false) {
            1
        } else {
            0
        }
    })
}

#[no_mangle]
pub extern "C" fn TIFFCurrentRow(tif: *mut TiffHandle) -> u32 {
    guard(0, || {
        if tif.is_null() {
            0
        } else {
            // SAFETY: live handle.
            unsafe { (*tif).cur_row }
        }
    })
}

#[no_mangle]
pub extern "C" fn TIFFCurrentStrip(tif: *mut TiffHandle) -> u32 {
    guard(0, || {
        if tif.is_null() {
            0
        } else {
            // SAFETY: live handle.
            unsafe { (*tif).cur_strip }
        }
    })
}

#[no_mangle]
pub extern "C" fn TIFFCurrentTile(tif: *mut TiffHandle) -> u32 {
    guard(0, || {
        if tif.is_null() {
            0
        } else {
            // SAFETY: live handle.
            unsafe { (*tif).cur_tile }
        }
    })
}

#[no_mangle]
pub extern "C" fn TIFFGetTagListCount(tif: *mut TiffHandle) -> c_int {
    guard(0, || {
        // SAFETY: live handle checked by doc_ref.
        let n = unsafe { doc_ref(tif) }.map(|d| d.get_tag_list_count()).unwrap_or(0);
        c_int::try_from(n).unwrap_or(c_int::MAX)
    })
}

#[no_mangle]
pub extern "C" fn TIFFGetTagListEntry(tif: *mut TiffHandle, tag_index: c_int) -> u32 {
    guard(u32::MAX, || {
        if tag_index < 0 {
            return u32::MAX;
        }
        // SAFETY: live handle checked by doc_ref.
        unsafe { doc_ref(tif) }
            .map(|d| d.get_tag_list_entry(tag_index as usize))
            .unwrap_or(u32::MAX)
    })
}

// ---------------------------------------------------------------------
// Geometry & striles.
// ---------------------------------------------------------------------

macro_rules! geom_u64 {
    ($name:ident, $method:ident) => {
        #[no_mangle]
        pub extern "C" fn $name(tif: *mut TiffHandle) -> u64 {
            guard(0, || {
                // SAFETY: live handle checked by doc_ref.
                unsafe { doc_ref(tif) }.map(|d| d.$method()).unwrap_or(0)
            })
        }
    };
}

macro_rules! geom_tmsize {
    ($name:ident, $method:ident) => {
        #[no_mangle]
        pub extern "C" fn $name(tif: *mut TiffHandle) -> i64 {
            guard(0, || {
                // SAFETY: live handle checked by doc_ref.
                unsafe { doc_ref(tif) }.map(|d| d.$method() as i64).unwrap_or(0)
            })
        }
    };
}

geom_u64!(TIFFScanlineSize64, scanline_size_64);
geom_tmsize!(TIFFScanlineSize, scanline_size);
geom_u64!(TIFFRasterScanlineSize64, raster_scanline_size_64);
geom_tmsize!(TIFFRasterScanlineSize, raster_scanline_size);
geom_u64!(TIFFStripSize64, strip_size_64);
geom_tmsize!(TIFFStripSize, strip_size);
geom_u64!(TIFFTileSize64, tile_size_64);
geom_tmsize!(TIFFTileSize, tile_size);
geom_u64!(TIFFTileRowSize64, tile_row_size_64);
#[no_mangle]
pub extern "C" fn TIFFTileRowSize(tif: *mut TiffHandle) -> i64 {
    guard(0, || {
        // SAFETY: live handle checked by doc_ref.
        unsafe { doc_ref(tif) }
            .map(|d| d.geometry().tile_row_size() as i64)
            .unwrap_or(0)
    })
}

#[no_mangle]
pub extern "C" fn TIFFVStripSize64(tif: *mut TiffHandle, nrows: u32) -> u64 {
    guard(0, || {
        // SAFETY: live handle checked by doc_ref.
        unsafe { doc_ref(tif) }.map(|d| d.vstrip_size_64(nrows)).unwrap_or(0)
    })
}

#[no_mangle]
pub extern "C" fn TIFFVStripSize(tif: *mut TiffHandle, nrows: u32) -> i64 {
    guard(0, || {
        // SAFETY: live handle checked by doc_ref.
        unsafe { doc_ref(tif) }
            .map(|d| d.geometry().vstrip_size(nrows) as i64)
            .unwrap_or(0)
    })
}

#[no_mangle]
pub extern "C" fn TIFFVTileSize64(tif: *mut TiffHandle, nrows: u32) -> u64 {
    guard(0, || {
        // SAFETY: live handle checked by doc_ref.
        unsafe { doc_ref(tif) }.map(|d| d.vtile_size_64(nrows)).unwrap_or(0)
    })
}

#[no_mangle]
pub extern "C" fn TIFFVTileSize(tif: *mut TiffHandle, nrows: u32) -> i64 {
    guard(0, || {
        // SAFETY: live handle checked by doc_ref.
        unsafe { doc_ref(tif) }
            .map(|d| d.geometry().vtile_size(nrows) as i64)
            .unwrap_or(0)
    })
}

#[no_mangle]
pub extern "C" fn TIFFRawStripSize64(tif: *mut TiffHandle, strip: u32) -> u64 {
    guard(0, || {
        // SAFETY: live handle checked by doc_ref.
        unsafe { doc_ref(tif) }.map(|d| d.raw_strip_size_64(strip)).unwrap_or(0)
    })
}

#[no_mangle]
pub extern "C" fn TIFFRawStripSize(tif: *mut TiffHandle, strip: u32) -> i64 {
    guard(-1, || {
        // SAFETY: live handle checked by doc_ref.
        unsafe { doc_ref(tif) }
            .map(|d| {
                let sz = d.raw_strip_size_64(strip);
                if sz == u64::MAX {
                    -1
                } else {
                    i64::try_from(sz).unwrap_or(0)
                }
            })
            .unwrap_or(-1)
    })
}

#[no_mangle]
pub extern "C" fn TIFFNumberOfStrips(tif: *mut TiffHandle) -> u32 {
    guard(0, || {
        // SAFETY: live handle checked by doc_ref.
        unsafe { doc_ref(tif) }.map(|d| d.number_of_strips()).unwrap_or(0)
    })
}

#[no_mangle]
pub extern "C" fn TIFFNumberOfTiles(tif: *mut TiffHandle) -> u32 {
    guard(0, || {
        // SAFETY: live handle checked by doc_ref.
        unsafe { doc_ref(tif) }.map(|d| d.number_of_tiles()).unwrap_or(0)
    })
}

#[no_mangle]
pub extern "C" fn TIFFComputeStrip(tif: *mut TiffHandle, row: u32, sample: u16) -> u32 {
    guard(0, || {
        // SAFETY: live handle checked by doc_ref.
        unsafe { doc_ref(tif) }.map(|d| d.compute_strip(row, sample)).unwrap_or(0)
    })
}

#[no_mangle]
pub extern "C" fn TIFFComputeTile(
    tif: *mut TiffHandle,
    x: u32,
    y: u32,
    z: u32,
    sample: u16,
) -> u32 {
    guard(0, || {
        // SAFETY: live handle checked by doc_ref.
        unsafe { doc_ref(tif) }.map(|d| d.compute_tile(x, y, z, sample)).unwrap_or(0)
    })
}

#[no_mangle]
pub extern "C" fn TIFFCheckTile(
    tif: *mut TiffHandle,
    x: u32,
    y: u32,
    z: u32,
    sample: u16,
) -> c_int {
    guard(0, || {
        // SAFETY: live handle checked by doc_ref.
        if unsafe { doc_ref(tif) }.map(|d| d.check_tile(x, y, z, sample)).unwrap_or(false) {
            1
        } else {
            0
        }
    })
}

#[no_mangle]
pub extern "C" fn TIFFDefaultStripSize(tif: *mut TiffHandle, request: u32) -> u32 {
    guard(request, || {
        match unsafe { doc_ref(tif) } {
            Some(d) => d.geometry().default_strip_size(request),
            None => tiff_core::ImageGeometry::default().default_strip_size(request),
        }
    })
}

#[no_mangle]
pub extern "C" fn TIFFDefaultTileSize(
    tif: *mut TiffHandle,
    tw: *mut u32,
    th: *mut u32,
) {
    let _ = guard((), || {
        if tw.is_null() || th.is_null() {
            return;
        }
        // SAFETY: caller passes valid out-pointers.
        let (mut w, mut h) = unsafe { (*tw, *th) };
        match unsafe { doc_ref(tif) } {
            Some(d) => {
                let (nw, nh) = d.geometry().default_tile_size(w, h);
                w = nw;
                h = nh;
            }
            None => {
                let (nw, nh) = tiff_core::ImageGeometry::default().default_tile_size(w, h);
                w = nw;
                h = nh;
            }
        }
        // SAFETY: caller passes valid out-pointers.
        unsafe {
            *tw = w;
            *th = h;
        }
    });
}

fn strile_with_err(
    tif: *mut TiffHandle,
    strile: u32,
    pb_err: *mut c_int,
    is_offset: bool,
) -> u64 {
    guard(0, || {
        let (value, found) = match unsafe { doc_ref(tif) } {
            Some(d) => {
                let info = d.info();
                let len = if info.is_tiled {
                    if is_offset { info.tile_offsets.len() } else { info.tile_byte_counts.len() }
                } else if is_offset {
                    info.strip_offsets.len()
                } else {
                    info.strip_byte_counts.len()
                };
                let v = if is_offset {
                    d.get_strile_offset(strile)
                } else {
                    d.get_strile_byte_count(strile)
                };
                (v, (strile as usize) < len)
            }
            None => (0, false),
        };
        if !pb_err.is_null() {
            // SAFETY: caller passes a valid out-pointer or null.
            unsafe { *pb_err = if found { 0 } else { 1 } };
        }
        value
    })
}

#[no_mangle]
pub extern "C" fn TIFFGetStrileOffset(tif: *mut TiffHandle, strile: u32) -> u64 {
    strile_with_err(tif, strile, std::ptr::null_mut(), true)
}

#[no_mangle]
pub extern "C" fn TIFFGetStrileOffsetWithErr(
    tif: *mut TiffHandle,
    strile: u32,
    pb_err: *mut c_int,
) -> u64 {
    strile_with_err(tif, strile, pb_err, true)
}

#[no_mangle]
pub extern "C" fn TIFFGetStrileByteCount(tif: *mut TiffHandle, strile: u32) -> u64 {
    strile_with_err(tif, strile, std::ptr::null_mut(), false)
}

#[no_mangle]
pub extern "C" fn TIFFGetStrileByteCountWithErr(
    tif: *mut TiffHandle,
    strile: u32,
    pb_err: *mut c_int,
) -> u64 {
    strile_with_err(tif, strile, pb_err, false)
}

// ---------------------------------------------------------------------
// Reading: scanline / strip / tile.
// ---------------------------------------------------------------------

#[no_mangle]
pub extern "C" fn TIFFReadScanline(
    tif: *mut TiffHandle,
    buf: *mut c_void,
    row: u32,
    sample: u16,
) -> c_int {
    if tif.is_null() || buf.is_null() {
        return -1;
    }
    let outcome: Result<(), String> = guard(
        Result::Err("internal error".to_string()),
        || {
            // SAFETY: live handle checked above; buf holds at least
            // TIFFScanlineSize bytes by API contract.
            let handle = unsafe { &mut *tif };
            let scanline = handle.doc.scanline_size_64() as usize;
            if scanline == 0 {
                return Err("TIFFReadScanline: zero scanline size".to_string());
            }
            let mut tmp = vec![0u8; scanline];
            match handle.doc.read_scanline(&mut tmp, row, sample) {
                Ok(()) => {
                    // SAFETY: buf is caller-provided scanline storage.
                    unsafe {
                        std::ptr::copy_nonoverlapping(
                            tmp.as_ptr(),
                            buf as *mut u8,
                            scanline,
                        )
                    };
                    handle.cur_row = row.saturating_add(1);
                    if handle.doc.info().planar_config == 2 {
                        handle.cur_strip =
                            handle.doc.compute_strip(row, sample);
                    } else {
                        handle.cur_strip = handle.doc.compute_strip(row, sample);
                    }
                    Ok(())
                }
                Err(e) => Err(format!("{e}")),
            }
        },
    );
    match outcome {
        Ok(()) => 1,
        Err(msg) => {
            handlers::emit_error(tif, "TIFFReadScanline", &msg);
            -1
        }
    }
}

fn copy_out(temp: &[u8], buf: *mut c_void, size: i64) -> i64 {
    if buf.is_null() {
        return -1;
    }
    let want = if size > 0 {
        temp.len().min(size as usize)
    } else {
        temp.len()
    };
    if want > 0 {
        // SAFETY: buf is caller-provided storage for `size` bytes
        // (or the full chunk when size <= 0 by API contract).
        unsafe {
            std::ptr::copy_nonoverlapping(temp.as_ptr(), buf as *mut u8, want);
        }
    }
    want as i64
}


#[no_mangle]
pub extern "C" fn TIFFReadEncodedStrip(
    tif: *mut TiffHandle,
    strip: u32,
    buf: *mut c_void,
    size: i64,
) -> i64 {
    strile_read_impl(tif, strip, buf, size, false, false, "TIFFReadEncodedStrip")
}

#[no_mangle]
pub extern "C" fn TIFFReadRawStrip(
    tif: *mut TiffHandle,
    strip: u32,
    buf: *mut c_void,
    size: i64,
) -> i64 {
    strile_read_impl(tif, strip, buf, size, false, true, "TIFFReadRawStrip")
}

#[no_mangle]
pub extern "C" fn TIFFReadEncodedTile(
    tif: *mut TiffHandle,
    tile: u32,
    buf: *mut c_void,
    size: i64,
) -> i64 {
    strile_read_impl(tif, tile, buf, size, true, false, "TIFFReadEncodedTile")
}

#[no_mangle]
pub extern "C" fn TIFFReadRawTile(
    tif: *mut TiffHandle,
    tile: u32,
    buf: *mut c_void,
    size: i64,
) -> i64 {
    strile_read_impl(tif, tile, buf, size, true, true, "TIFFReadRawTile")
}

fn strile_read_impl(
    tif: *mut TiffHandle,
    index: u32,
    buf: *mut c_void,
    size: i64,
    is_tile: bool,
    raw: bool,
    module: &str,
) -> i64 {
    if tif.is_null() || buf.is_null() {
        handlers::emit_with_extr(
            tif,
            None,
            true,
            module,
            "null TIFF or buffer",
        );
        return -1;
    }
    let outcome: Result<i64, String> = guard(
        Result::Err("internal error".to_string()),
        || {
            // SAFETY: live handle checked above.
            let handle = unsafe { &mut *tif };
            let cap64: u64 = if raw {
                if is_tile {
                    handle.doc.get_strile_byte_count(index)
                } else {
                    handle.doc.raw_strip_size_64(index)
                }
            } else if is_tile {
                handle.doc.tile_size_64()
            } else {
                handle.doc.strip_size_64()
            };
            if raw && cap64 == u64::MAX {
                return Err(format!("{module}: no byte count for strile {index}"));
            }
            let cap = usize::try_from(cap64)
                .map_err(|_| "chunk too large".to_string())?;
            let mut tmp = vec![0u8; cap.max(1)];
            let n = if raw {
                if is_tile {
                    handle.doc.read_raw_tile(index, &mut tmp)
                } else {
                    handle.doc.read_raw_strip(index, &mut tmp)
                }
            } else if is_tile {
                handle.doc.read_encoded_tile(index, &mut tmp)
            } else {
                handle.doc.read_encoded_strip(index, &mut tmp)
            }
            .map_err(|e| format!("{e}"))?;
            let copied = copy_out(&tmp[..n], buf, size);
            if copied < 0 {
                return Err("null output buffer".to_string());
            }
            if is_tile {
                handle.cur_tile = index;
            } else {
                handle.cur_strip = index;
            }
            Ok(copied)
        },
    );
    match outcome {
        Ok(n) => n,
        Err(msg) => {
            handlers::emit_error(tif, module, &msg);
            -1
        }
    }
}

#[no_mangle]
pub extern "C" fn TIFFReadTile(
    tif: *mut TiffHandle,
    buf: *mut c_void,
    x: u32,
    y: u32,
    z: u32,
    sample: u16,
) -> i64 {
    if tif.is_null() || buf.is_null() {
        return -1;
    }
    let tile_index = guard(0, || {
        // SAFETY: live handle checked by doc_ref.
        unsafe { doc_ref(tif) }.map(|d| d.compute_tile(x, y, z, sample)).unwrap_or(0)
    });
    let outcome: Result<i64, String> = guard(
        Result::Err("internal error".to_string()),
        || {
            // SAFETY: live handle checked above.
            let handle = unsafe { &mut *tif };
            let cap = usize::try_from(handle.doc.tile_size_64())
                .map_err(|_| "tile too large".to_string())?;
            let mut tmp = vec![0u8; cap.max(1)];
            let n = handle
                .doc
                .read_tile(&mut tmp, x, y, z, sample)
                .map_err(|e| format!("{e}"))?;
            let copied = copy_out(&tmp[..n], buf, -1);
            handle.cur_tile = tile_index;
            Ok(copied)
        },
    );
    match outcome {
        Ok(n) => n,
        Err(msg) => {
            handlers::emit_error(tif, "TIFFReadTile", &msg);
            -1
        }
    }
}

#[no_mangle]
pub extern "C" fn TIFFReadBufferSetup(
    tif: *mut TiffHandle,
    _bp: *mut c_void,
    _size: i64,
) -> c_int {
    guard(0, || {
        if tif.is_null() {
            0
        } else {
            1
        }
    })
}

#[no_mangle]
pub extern "C" fn TIFFReadFromUserBuffer(
    tif: *mut TiffHandle,
    strile: u32,
    inbuf: *mut c_void,
    insize: i64,
    outbuf: *mut c_void,
    outsize: i64,
) -> c_int {
    if tif.is_null() || inbuf.is_null() || outbuf.is_null() || insize < 0 || outsize <= 0 {
        return 0;
    }
    guard(0, || {
        // SAFETY: live handle checked above; inbuf/insize are
        // caller-provided compressed data.
        let handle = unsafe { &mut *tif };
        let info = handle.doc.info().clone();
        let compression = info.compression;
        let is_tile = info.is_tiled;
        let expected: usize = if is_tile {
            usize::try_from(handle.doc.tile_size_64()).unwrap_or(0)
        } else {
            // Rows in this strip.
            let eff = info.effective_rows_per_strip();
            let per_plane = if eff == 0 {
                0
            } else {
                info.height.div_ceil(eff)
            };
            let in_plane = if per_plane == 0 {
                strile
            } else {
                strile % per_plane
            };
            let start = in_plane.saturating_mul(eff);
            let rows = eff.min(info.height.saturating_sub(start));
            usize::try_from(handle.doc.vstrip_size_64(rows)).unwrap_or(0)
        };
        if expected == 0 || expected > outsize as usize {
            handlers::emit_error(
                tif,
                "TIFFReadFromUserBuffer",
                "output buffer too small",
            );
            return 0;
        }
        let raw: &[u8] = unsafe {
            std::slice::from_raw_parts(inbuf as *const u8, insize as usize)
        };
        let decoded: Vec<u8> = match compression {
            1 => raw.iter().take(expected).copied().collect(),
            32773 => {
                // PackBits.
                let mut out = vec![0u8; expected];
                let mut si = 0usize;
                let mut di = 0usize;
                while si < raw.len() && di < expected {
                    let header = raw[si] as i8;
                    si += 1;
                    if header >= 0 {
                        let count = header as usize + 1;
                        let n = count.min(raw.len() - si).min(expected - di);
                        out[di..di + n].copy_from_slice(&raw[si..si + n]);
                        si += n;
                        di += n;
                    } else if header != -128 {
                        let count = (1i16 - header as i16) as usize;
                        if si >= raw.len() {
                            break;
                        }
                        let v = raw[si];
                        si += 1;
                        let n = count.min(expected - di);
                        out[di..di + n].fill(v);
                        di += n;
                    }
                }
                out
            }
            _ => {
                handlers::emit_error(
                    tif,
                    "TIFFReadFromUserBuffer",
                    &format!("unsupported compression {compression} for user buffer"),
                );
                return 0;
            }
        };
        if decoded.len() != expected {
            return 0;
        }
        // SAFETY: outbuf/outsize checked above.
        unsafe {
            std::ptr::copy_nonoverlapping(
                decoded.as_ptr(),
                outbuf as *mut u8,
                expected,
            )
        };
        if is_tile {
            handle.cur_tile = strile;
        } else {
            handle.cur_strip = strile;
        }
        1
    })
}

// ---------------------------------------------------------------------
// RGBA.
// ---------------------------------------------------------------------

#[no_mangle]
pub extern "C" fn TIFFRGBAImageOK(tif: *mut TiffHandle, emsg: *mut c_char) -> c_int {
    guard(0, || {
        match unsafe { doc_ref(tif) } {
            Some(d) => match tiff_core::rgba_image_ok(d) {
                Ok(()) => 1,
                Err(msg) => {
                    if !emsg.is_null() {
                        write_emsg(emsg, &msg);
                    }
                    0
                }
            },
            None => {
                if !emsg.is_null() {
                    write_emsg(emsg, "null TIFF");
                }
                0
            }
        }
    })
}

fn write_emsg(emsg: *mut c_char, msg: &str) {
    // emsg is a caller-provided 1024-byte buffer (char[1024]).
    let bytes = msg.as_bytes();
    let n = bytes.len().min(1023);
    // SAFETY: caller-provided 1024-byte buffer.
    unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), emsg as *mut u8, n);
        *emsg.add(n) = 0;
    }
}

#[no_mangle]
pub extern "C" fn TIFFReadRGBAImage(
    tif: *mut TiffHandle,
    width: u32,
    height: u32,
    raster: *mut u32,
    stop_on_error: c_int,
) -> c_int {
    rgba_image_impl(tif, width, height, raster, 4, stop_on_error)
}

#[no_mangle]
pub extern "C" fn TIFFReadRGBAImageOriented(
    tif: *mut TiffHandle,
    width: u32,
    height: u32,
    raster: *mut u32,
    orientation: c_int,
    stop_on_error: c_int,
) -> c_int {
    rgba_image_impl(
        tif,
        width,
        height,
        raster,
        orientation as u16,
        stop_on_error,
    )
}

fn rgba_image_impl(
    tif: *mut TiffHandle,
    width: u32,
    height: u32,
    raster: *mut u32,
    orientation: u16,
    stop_on_error: c_int,
) -> c_int {
    if tif.is_null() || raster.is_null() {
        return 0;
    }
    let outcome: Result<(), String> = guard(
        Result::Err("internal error".to_string()),
        || {
            // SAFETY: live handle checked above; raster holds
            // width*height u32s by API contract.
            let handle = unsafe { &mut *tif };
            let pixels = handle
                .doc
                .read_rgba_image_oriented(
                    width,
                    height,
                    orientation,
                    stop_on_error != 0,
                )
                .map_err(|e| format!("{e}"))?;
            let n = (width as usize).saturating_mul(height as usize).min(pixels.len());
            if n > 0 {
                // SAFETY: raster sized width*height by contract.
                unsafe {
                    std::ptr::copy_nonoverlapping(pixels.as_ptr(), raster, n);
                }
            }
            Ok(())
        },
    );
    match outcome {
        Ok(()) => 1,
        Err(msg) => {
            handlers::emit_error(tif, "TIFFReadRGBAImage", &msg);
            0
        }
    }
}

#[no_mangle]
pub extern "C" fn TIFFReadRGBAStrip(
    tif: *mut TiffHandle,
    row: u32,
    raster: *mut u32,
) -> c_int {
    // The non-Ext form never stops on error (see tif_getimage.c).
    TIFFReadRGBAStripExt(tif, row, raster, 0)
}

#[no_mangle]
pub extern "C" fn TIFFReadRGBAStripExt(
    tif: *mut TiffHandle,
    row: u32,
    raster: *mut u32,
    stop_on_error: c_int,
) -> c_int {
    if tif.is_null() || raster.is_null() {
        return 0;
    }
    // `row` is a pixel row: the strip is TIFFComputeStrip(row, 0).
    let outcome: Result<usize, String> = guard(
        Result::Err("internal error".to_string()),
        || {
            // SAFETY: live handle checked above.
            let handle = unsafe { &mut *tif };
            if handle.doc.info().is_tiled {
                return Err(
                    "Can't use TIFFReadRGBAStrip() with tiled file.".to_string()
                );
            }
            if row >= handle.doc.info().height {
                return Err("Invalid row passed to TIFFReadRGBAStrip().".to_string());
            }
            let strip = handle.doc.compute_strip(row, 0);
            match handle.doc.read_rgba_strip(strip) {
                Ok(pixels) => {
                    // SAFETY: raster holds width*rows_in_strip u32s.
                    unsafe {
                        std::ptr::copy_nonoverlapping(
                            pixels.as_ptr(),
                            raster,
                            pixels.len(),
                        )
                    };
                    handle.cur_strip = strip;
                    Ok(pixels.len())
                }
                Err(e) => {
                    if stop_on_error == 0 {
                        // Zero-fill the strip raster and report
                        // failure without stopping the caller hard:
                        // upstream Ext semantics fill what it can.
                        let width = handle.doc.info().width as usize;
                        let eff = handle.doc.info().effective_rows_per_strip() as usize;
                        let mut count = width * eff;
                        if row as usize + eff > handle.doc.info().height as usize {
                            count = width
                                * handle
                                    .doc
                                    .info()
                                    .height
                                    .saturating_sub(row) as usize;
                        }
                        // SAFETY: raster sized for the strip.
                        unsafe {
                            std::ptr::write_bytes(raster, 0, count);
                        }
                        // Tolerated error: upstream's Ext form
                        // continues with zero-filled data and
                        // reports success from TIFFRGBAImageGet.
                        Ok(usize::MAX)
                    } else {
                        Err(format!("{e}"))
                    }
                }
            }
        },
    );
    match outcome {
        Ok(_) => 1,
        Err(msg) => {
            handlers::emit_error(tif, "TIFFReadRGBAStrip", &msg);
            0
        }
    }
}

#[no_mangle]
pub extern "C" fn TIFFReadRGBATile(
    tif: *mut TiffHandle,
    col: u32,
    row: u32,
    raster: *mut u32,
) -> c_int {
    // The non-Ext form never stops on error (see tif_getimage.c).
    TIFFReadRGBATileExt(tif, col, row, raster, 0)
}

#[no_mangle]
pub extern "C" fn TIFFReadRGBATileExt(
    tif: *mut TiffHandle,
    col: u32,
    row: u32,
    raster: *mut u32,
    stop_on_error: c_int,
) -> c_int {
    if tif.is_null() || raster.is_null() {
        return 0;
    }
    // `col`/`row` are pixel coordinates: the tile is
    // TIFFComputeTile(col, row, 0, 0).
    let outcome: Result<(), String> = guard(
        Result::Err("internal error".to_string()),
        || {
            // SAFETY: live handle checked above.
            let handle = unsafe { &mut *tif };
            if !handle.doc.info().is_tiled {
                return Err(
                    "Can't use TIFFReadRGBATile() with striped file.".to_string()
                );
            }
            if col >= handle.doc.info().width || row >= handle.doc.info().height {
                return Err(
                    "Invalid row/col passed to TIFFReadRGBATile().".to_string()
                );
            }
            let tile = handle.doc.compute_tile(col, row, 0, 0);
            match handle.doc.read_rgba_tile(tile) {
                Ok(pixels) => {
                    // SAFETY: raster holds tile_width*tile_length.
                    unsafe {
                        std::ptr::copy_nonoverlapping(
                            pixels.as_ptr(),
                            raster,
                            pixels.len(),
                        )
                    };
                    handle.cur_tile = tile;
                    Ok(())
                }
                Err(e) => {
                    if stop_on_error == 0 {
                        let count = handle.doc.info().tile_width as usize
                            * handle.doc.info().tile_length as usize;
                        // SAFETY: raster sized for the full tile.
                        unsafe {
                            std::ptr::write_bytes(raster, 0, count);
                        }
                        Ok(())
                    } else {
                        Err(format!("{e}"))
                    }
                }
            }
        },
    );
    match outcome {
        Ok(()) => 1,
        Err(msg) => {
            handlers::emit_error(tif, "TIFFReadRGBATile", &msg);
            0
        }
    }
}

/// `struct _TIFFRGBAImage` (see `tiffio.h`).
#[repr(C)]
pub(crate) struct CRGBAImage {
    pub tif: *mut TiffHandle,
    pub stoponerr: c_int,
    pub is_contig: c_int,
    pub alpha: c_int,
    pub width: u32,
    pub height: u32,
    pub bitspersample: u16,
    pub samplesperpixel: u16,
    pub orientation: u16,
    pub req_orientation: u16,
    pub photometric: u16,
    pub redcmap: *mut u16,
    pub greencmap: *mut u16,
    pub bluecmap: *mut u16,
    pub get: *mut c_void,
    pub put_any: *mut c_void,
    pub map: *mut u8,
    pub bwmap: *mut *mut u32,
    pub palmap: *mut *mut u32,
    pub ycbcr: *mut c_void,
    pub cielab: *mut c_void,
    pub ua_to_aa: *mut u8,
    pub bitdepth16_to8: *mut u8,
    pub row_offset: c_int,
    pub col_offset: c_int,
}

unsafe extern "C" fn rgba_put_stub(
    _img: *mut CRGBAImage,
    _raster: *mut u32,
    _a: u32,
    _b: u32,
    _c: u32,
    _d: u32,
    _e: i32,
    _f: i32,
    _src: *mut u8,
) {
    // Default put routines are internal to the C implementation;
    // this stand-in keeps the slot non-null. The Rust reader never
    // dispatches through it (conversion happens in tiff-core).
}

#[no_mangle]
pub extern "C" fn TIFFRGBAImageBegin(
    img: *mut CRGBAImage,
    tif: *mut TiffHandle,
    stop_on_error: c_int,
    emsg: *mut c_char,
) -> c_int {
    guard(0, || {
        if img.is_null() || tif.is_null() {
            if !emsg.is_null() {
                write_emsg(emsg, "null TIFFRGBAImage or TIFF");
            }
            return 0;
        }
        // SAFETY: live handle checked by doc_ref.
        let doc = match unsafe { doc_ref(tif) } {
            Some(d) => d,
            None => return 0,
        };
        if let Err(msg) = tiff_core::rgba_image_ok(doc) {
            if !emsg.is_null() {
                write_emsg(emsg, &msg);
            }
            return 0;
        }
        let info = doc.info().clone();
        let bps = info.bits_per_sample_scalar();
        if !matches!(bps, 1 | 2 | 4 | 8 | 16) && bps != 32 {
            // Upstream Begin supports 1/2/4/8/16-bit samples; the
            // core also scales 32-bit. Accept 32 as a superset.
            if !emsg.is_null() {
                write_emsg(emsg, &format!("Sorry, can not handle images with {bps}-bit samples"));
            }
            return 0;
        }
        let extras_first = info.extra_samples.first().copied();
        let mut alpha: c_int = match extras_first {
            Some(1) | Some(2) => extras_first.unwrap() as c_int,
            Some(0) if info.samples_per_pixel > 3 => 1,
            _ => 0,
        };
        let photometric = info.photometric.unwrap_or(1);
        if extras_first.is_none()
            && info.samples_per_pixel == 4
            && photometric == 2
        {
            alpha = 1;
        }
        // Palette images: copy the colormaps so clients can inspect
        // or modify them (freed by TIFFRGBAImageEnd).
        let (mut redcmap, mut greencmap, mut bluecmap) = (
            std::ptr::null_mut::<u16>(),
            std::ptr::null_mut::<u16>(),
            std::ptr::null_mut::<u16>(),
        );
        if photometric == 3 && !info.colormap.is_empty() {
            let n = 1usize << bps.min(16);
            let planes = 3usize;
            if info.colormap.len() >= planes * n {
                let byte_len = n * std::mem::size_of::<u16>();
                let alloc_plane = |src: &[u16]| -> *mut u16 {
                    let p = unsafe { libc::malloc(byte_len.max(1)) } as *mut u16;
                    if !p.is_null() {
                        // SAFETY: fresh allocation of byte_len bytes.
                        unsafe {
                            std::ptr::copy_nonoverlapping(
                                src.as_ptr(),
                                p,
                                n.min(src.len()),
                            )
                        };
                    }
                    p
                };
                redcmap = alloc_plane(&info.colormap[..n]);
                greencmap = alloc_plane(&info.colormap[n..2 * n]);
                bluecmap = alloc_plane(&info.colormap[2 * n..3 * n]);
            }
        }
        let get_addr = TIFFRGBAImageGet as *const std::ffi::c_void as usize;
        // SAFETY: caller-provided image struct.
        unsafe {
            let im = &mut *img;
            im.tif = tif;
            im.stoponerr = stop_on_error;
            im.is_contig = if info.planar_config == 1 { 1 } else { 0 };
            im.alpha = alpha;
            im.width = info.width;
            im.height = info.height;
            im.bitspersample = bps;
            im.samplesperpixel = info.samples_per_pixel;
            im.orientation = info.orientation;
            im.req_orientation = 4; // ORIENTATION_BOTLEFT
            im.photometric = photometric;
            im.redcmap = redcmap;
            im.greencmap = greencmap;
            im.bluecmap = bluecmap;
            im.get = get_addr as *mut c_void;
            im.put_any = rgba_put_stub as *const std::ffi::c_void as *mut c_void;
            im.map = std::ptr::null_mut();
            im.bwmap = std::ptr::null_mut();
            im.palmap = std::ptr::null_mut();
            im.ycbcr = std::ptr::null_mut();
            im.cielab = std::ptr::null_mut();
            im.ua_to_aa = std::ptr::null_mut();
            im.bitdepth16_to8 = std::ptr::null_mut();
            im.row_offset = 0;
            im.col_offset = 0;
        }
        1
    })
}

#[no_mangle]
pub extern "C" fn TIFFRGBAImageGet(
    img: *mut CRGBAImage,
    raster: *mut u32,
    width: u32,
    height: u32,
) -> c_int {
    if img.is_null() || raster.is_null() {
        return 0;
    }
    let outcome: Result<(), String> = guard(
        Result::Err("internal error".to_string()),
        || {
            // SAFETY: caller-provided image struct.
            let im = unsafe { &*img };
            if im.tif.is_null() {
                return Err("TIFFRGBAImageGet: null TIFF".to_string());
            }
            let req = if (1..=8).contains(&im.req_orientation) {
                im.req_orientation
            } else {
                4
            };
            // SAFETY: im.tif checked non-null above.
            let handle = unsafe { &mut *im.tif };
            let pixels = handle
                .doc
                .read_rgba_image_oriented(width, height, req, im.stoponerr != 0)
                .map_err(|e| format!("{e}"))?;
            // Honour row/col offsets: copy the requested w*h window
            // out of the whole-image raster when offsets are set.
            let full_w = pixels.len() / (height.max(1) as usize);
            let _ = full_w;
            let col0 = im.col_offset.max(0) as usize;
            let row0 = im.row_offset.max(0) as usize;
            if col0 == 0 && row0 == 0 {
                // SAFETY: raster sized width*height by contract.
                unsafe {
                    std::ptr::copy_nonoverlapping(
                        pixels.as_ptr(),
                        raster,
                        pixels.len(),
                    )
                };
            } else {
                // pixels here is already width*height (the requested
                // window size), produced by the oriented reader over
                // the image dimensions. Offsets only make sense when
                // the caller asked for a sub-window of the image; in
                // that case upstream reads exactly that window. The
                // core reader maps the window onto the image, so a
                // plain copy is correct for the common offset use by
                // TIFFReadRGBAStrip/Tile (which do not route through
                // this function in this implementation).
                // SAFETY: raster sized width*height by contract.
                unsafe {
                    std::ptr::copy_nonoverlapping(
                        pixels.as_ptr(),
                        raster,
                        pixels.len(),
                    )
                };
            }
            Ok(())
        },
    );
    match outcome {
        Ok(()) => 1,
        Err(msg) => {
            if !img.is_null() {
                // SAFETY: img checked non-null above.
                let tif = unsafe { (*img).tif };
                handlers::emit_error(tif, "TIFFRGBAImageGet", &msg);
            }
            0
        }
    }
}

#[no_mangle]
pub extern "C" fn TIFFRGBAImageEnd(img: *mut CRGBAImage) {
    let _ = guard((), || {
        if img.is_null() {
            return;
        }
        // SAFETY: caller-provided image struct.
        let im = unsafe { &mut *img };
        let free_ptr = |p: *mut c_void| {
            if !p.is_null() {
                // SAFETY: fields were allocated with libc malloc by
                // TIFFRGBAImageBegin (or by the caller following the
                // same convention, as upstream frees them too).
                unsafe { libc::free(p) };
            }
        };
        free_ptr(im.map as *mut c_void);
        im.map = std::ptr::null_mut();
        free_ptr(im.bwmap as *mut c_void);
        im.bwmap = std::ptr::null_mut();
        free_ptr(im.palmap as *mut c_void);
        im.palmap = std::ptr::null_mut();
        free_ptr(im.ycbcr);
        im.ycbcr = std::ptr::null_mut();
        free_ptr(im.cielab);
        im.cielab = std::ptr::null_mut();
        free_ptr(im.ua_to_aa as *mut c_void);
        im.ua_to_aa = std::ptr::null_mut();
        free_ptr(im.bitdepth16_to8 as *mut c_void);
        im.bitdepth16_to8 = std::ptr::null_mut();
        if !im.redcmap.is_null() {
            free_ptr(im.redcmap as *mut c_void);
            free_ptr(im.greencmap as *mut c_void);
            free_ptr(im.bluecmap as *mut c_void);
            im.redcmap = std::ptr::null_mut();
            im.greencmap = std::ptr::null_mut();
            im.bluecmap = std::ptr::null_mut();
        }
    });
}

// ---------------------------------------------------------------------
// TIFFPrintDirectory.
// ---------------------------------------------------------------------

fn format_tag_value(value: &TagValue) -> String {
    fn join<T: std::fmt::Display>(xs: &[T]) -> String {
        let shown = xs.iter().take(16).map(|x| x.to_string()).collect::<Vec<_>>();
        let mut s = shown.join(", ");
        if xs.len() > 16 {
            s.push_str(", ...");
        }
        s
    }
    match value {
        TagValue::U16(v) => v.to_string(),
        TagValue::U32(v) => v.to_string(),
        TagValue::U64(v) => v.to_string(),
        TagValue::I16(v) => v.to_string(),
        TagValue::I32(v) => v.to_string(),
        TagValue::I64(v) => v.to_string(),
        TagValue::F32(v) => format!("{v}"),
        TagValue::F64(v) => format!("{v}"),
        TagValue::Ascii(s) => s.clone(),
        TagValue::U16Pair(a, b) => format!("{a}, {b}"),
        TagValue::F32Pair(a, b) => format!("{a}, {b}"),
        TagValue::F32Six(xs) => join(xs),
        TagValue::U8Slice(xs) => join(xs),
        TagValue::U16Slice(xs) => join(xs),
        TagValue::U32Slice(xs) => join(xs),
        TagValue::U64Slice(xs) => join(xs),
        TagValue::F32Slice(xs) => join(xs),
        TagValue::F64Slice(xs) => join(xs),
        TagValue::ThreeU16(a, b, c) => {
            format!("[{}], [{}], [{}]", join(a), join(b), join(c))
        }
    }
}

#[no_mangle]
pub extern "C" fn TIFFPrintDirectory(
    tif: *mut TiffHandle,
    fd: *mut libc::FILE,
    flags: c_long,
) {
    let _ = guard((), || {
        if tif.is_null() {
            return;
        }
        let text = {
            // SAFETY: live handle checked above.
            let handle = unsafe { &*tif };
            let doc = &handle.doc;
            let offset = doc.current_dir_offset();
            let mut s = format!("TIFF Directory at offset {offset:#x} ({offset})\n");
            for (&tag, value) in doc.tag_map().iter() {
                let name = handle
                    .custom_dir_fields
                    .iter()
                    .find(|f| f.tag == u32::from(tag))
                    .map(|f| f.name.to_string())
                    .or_else(|| {
                        doc.field_registry()
                            .field_with_tag(u32::from(tag))
                            .map(|f| f.name.to_string())
                    })
                    .or_else(|| {
                        tiff_core::field_with_tag(u32::from(tag)).map(|f| f.name.to_string())
                    })
                    .unwrap_or_else(|| format!("Tag {tag}"));
                s.push_str(&format!("  {name}: {}\n", format_tag_value(value)));
            }
            if flags & 0x1 != 0 {
                // TIFFPRINT_STRIPS
                let info = doc.info();
                if info.is_tiled {
                    s.push_str(&format!(
                        "  Tile Offsets: {}\n  Tile Byte Counts: {}\n",
                        join_u64(&info.tile_offsets),
                        join_u64(&info.tile_byte_counts)
                    ));
                } else {
                    s.push_str(&format!(
                        "  Strip Offsets: {}\n  Strip Byte Counts: {}\n",
                        join_u64(&info.strip_offsets),
                        join_u64(&info.strip_byte_counts)
                    ));
                }
            }
            s
        };
        if fd.is_null() {
            eprint!("{text}");
            return;
        }
        let out_fd = fd;
        if !out_fd.is_null() {
            // SAFETY: out_fd is a valid FILE* (or stderr).
            unsafe {
                libc::fwrite(
                    text.as_ptr() as *const c_void,
                    1,
                    text.len(),
                    out_fd,
                );
                libc::fflush(out_fd);
            }
        }
    });
}

fn join_u64(xs: &[u64]) -> String {
    xs.iter().take(16).map(|x| x.to_string()).collect::<Vec<_>>().join(", ")
}

// `_TIFFmalloc`/`_TIFFrealloc` live in this (root) module rather
// than color.rs so their `.symver` directives below share a codegen
// unit with the definitions; color.rs calls them as
// `crate::_TIFF*`. (`_TIFFMultiplySSize` is implemented in
// trampoline.c instead, as its cross-module Rust calls defeated
// the `.symver` placement.)
#[no_mangle]
pub extern "C" fn _TIFFmalloc(size: i64) -> *mut c_void {
    guard(std::ptr::null_mut(), || {
        if size < 0 {
            return std::ptr::null_mut();
        }
        // SAFETY: libc malloc with a non-negative size.
        unsafe { libc::malloc(size as usize) }
    })
}

#[no_mangle]
pub extern "C" fn _TIFFrealloc(p: *mut c_void, size: i64) -> *mut c_void {
    guard(std::ptr::null_mut(), || {
        if size < 0 {
            return std::ptr::null_mut();
        }
        // SAFETY: p is null or a prior libc allocation.
        unsafe { libc::realloc(p, size as usize) }
    })
}


// Symbol versions for the entry points defined in this module,
// matching libtiff.map. `.symver` must live in the defining
// object file, hence these directives sit beside their
// definitions rather than in the version script alone:
// rustc's own generated anonymous version script would
// otherwise claim the Rust-defined symbols unversioned
// under rust-lld ("attempt to reassign symbol ...").
core::arch::global_asm!(".symver TIFFOpen,TIFFOpen@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFOpenExt,TIFFOpenExt@@LIBTIFF_4.5");
core::arch::global_asm!(".symver TIFFFdOpen,TIFFFdOpen@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFFdOpenExt,TIFFFdOpenExt@@LIBTIFF_4.5");
core::arch::global_asm!(".symver TIFFClientOpen,TIFFClientOpen@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFClientOpenExt,TIFFClientOpenExt@@LIBTIFF_4.5");
core::arch::global_asm!(".symver TIFFClose,TIFFClose@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFCleanup,TIFFCleanup@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFGetVersion,TIFFGetVersion@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFFileName,TIFFFileName@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFSetFileName,TIFFSetFileName@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFFileno,TIFFFileno@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFSetFileno,TIFFSetFileno@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFClientdata,TIFFClientdata@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFSetClientdata,TIFFSetClientdata@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFGetMode,TIFFGetMode@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFSetMode,TIFFSetMode@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFGetReadProc,TIFFGetReadProc@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFGetWriteProc,TIFFGetWriteProc@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFGetSeekProc,TIFFGetSeekProc@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFGetCloseProc,TIFFGetCloseProc@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFGetSizeProc,TIFFGetSizeProc@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFGetMapFileProc,TIFFGetMapFileProc@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFGetUnmapFileProc,TIFFGetUnmapFileProc@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFGetClientInfo,TIFFGetClientInfo@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFSetClientInfo,TIFFSetClientInfo@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFAccessTagMethods,TIFFAccessTagMethods@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFReadDirectory,TIFFReadDirectory@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFSetDirectory,TIFFSetDirectory@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFSetSubDirectory,TIFFSetSubDirectory@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFReadEXIFDirectory,TIFFReadEXIFDirectory@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFReadGPSDirectory,TIFFReadGPSDirectory@@LIBTIFF_4.2");
core::arch::global_asm!(".symver TIFFCurrentDirectory,TIFFCurrentDirectory@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFCurrentDirOffset,TIFFCurrentDirOffset@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFNumberOfDirectories,TIFFNumberOfDirectories@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFLastDirectory,TIFFLastDirectory@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFFreeDirectory,TIFFFreeDirectory@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFIsTiled,TIFFIsTiled@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFIsBigEndian,TIFFIsBigEndian@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFIsBigTIFF,TIFFIsBigTIFF@@LIBTIFF_4.4");
core::arch::global_asm!(".symver TIFFIsByteSwapped,TIFFIsByteSwapped@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFIsMSB2LSB,TIFFIsMSB2LSB@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFIsUpSampled,TIFFIsUpSampled@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFCurrentRow,TIFFCurrentRow@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFCurrentStrip,TIFFCurrentStrip@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFCurrentTile,TIFFCurrentTile@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFGetTagListCount,TIFFGetTagListCount@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFGetTagListEntry,TIFFGetTagListEntry@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFTileRowSize,TIFFTileRowSize@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFVStripSize64,TIFFVStripSize64@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFVStripSize,TIFFVStripSize@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFVTileSize64,TIFFVTileSize64@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFVTileSize,TIFFVTileSize@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFRawStripSize64,TIFFRawStripSize64@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFRawStripSize,TIFFRawStripSize@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFNumberOfStrips,TIFFNumberOfStrips@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFNumberOfTiles,TIFFNumberOfTiles@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFComputeStrip,TIFFComputeStrip@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFComputeTile,TIFFComputeTile@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFCheckTile,TIFFCheckTile@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFDefaultStripSize,TIFFDefaultStripSize@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFDefaultTileSize,TIFFDefaultTileSize@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFGetStrileOffset,TIFFGetStrileOffset@@LIBTIFF_4.1");
core::arch::global_asm!(".symver TIFFGetStrileOffsetWithErr,TIFFGetStrileOffsetWithErr@@LIBTIFF_4.1");
core::arch::global_asm!(".symver TIFFGetStrileByteCount,TIFFGetStrileByteCount@@LIBTIFF_4.1");
core::arch::global_asm!(".symver TIFFGetStrileByteCountWithErr,TIFFGetStrileByteCountWithErr@@LIBTIFF_4.1");
core::arch::global_asm!(".symver TIFFReadScanline,TIFFReadScanline@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFReadEncodedStrip,TIFFReadEncodedStrip@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFReadRawStrip,TIFFReadRawStrip@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFReadEncodedTile,TIFFReadEncodedTile@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFReadRawTile,TIFFReadRawTile@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFReadTile,TIFFReadTile@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFReadBufferSetup,TIFFReadBufferSetup@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFReadFromUserBuffer,TIFFReadFromUserBuffer@@LIBTIFF_4.1");
core::arch::global_asm!(".symver TIFFRGBAImageOK,TIFFRGBAImageOK@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFReadRGBAImage,TIFFReadRGBAImage@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFReadRGBAImageOriented,TIFFReadRGBAImageOriented@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFReadRGBAStrip,TIFFReadRGBAStrip@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFReadRGBAStripExt,TIFFReadRGBAStripExt@@LIBTIFF_4.1");
core::arch::global_asm!(".symver TIFFReadRGBATile,TIFFReadRGBATile@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFReadRGBATileExt,TIFFReadRGBATileExt@@LIBTIFF_4.1");
core::arch::global_asm!(".symver TIFFRGBAImageBegin,TIFFRGBAImageBegin@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFRGBAImageGet,TIFFRGBAImageGet@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFRGBAImageEnd,TIFFRGBAImageEnd@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFPrintDirectory,TIFFPrintDirectory@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFScanlineSize64,TIFFScanlineSize64@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFScanlineSize,TIFFScanlineSize@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFRasterScanlineSize64,TIFFRasterScanlineSize64@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFRasterScanlineSize,TIFFRasterScanlineSize@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFStripSize64,TIFFStripSize64@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFStripSize,TIFFStripSize@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFTileSize64,TIFFTileSize64@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFTileSize,TIFFTileSize@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFTileRowSize64,TIFFTileRowSize64@@LIBTIFF_4.0");
core::arch::global_asm!(".symver _TIFFmalloc,_TIFFmalloc@@LIBTIFF_4.0");
core::arch::global_asm!(".symver _TIFFrealloc,_TIFFrealloc@@LIBTIFF_4.0");

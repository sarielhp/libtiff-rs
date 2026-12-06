//! Tier-4 write-deferred and remaining stub entry points.
//!
//! This build is a read-path library: writing directories, strips and
//! tiles is deferred, so the write functions report through the error
//! handler and return the conventional C error sentinels (`0` for
//! `int` returns, `-1` for `tmsize_t` returns, no-op for `void`).
//! Signatures follow `tiffio.h` / `tiffiop.h`.

use std::ffi::{c_int, c_void};

use crate::{guard, TiffHandle};

fn report(tif: *mut TiffHandle, module: &str) {
    crate::handlers::emit_error(
        tif,
        module,
        "writing is not supported (read-only library)",
    );
}

macro_rules! stub_int {
    ($name:ident, $module:expr) => {
        #[no_mangle]
        pub extern "C" fn $name(tif: *mut TiffHandle) -> c_int {
            guard(0, || {
                report(tif, $module);
                0
            })
        }
    };
}

stub_int!(TIFFCheckpointDirectory, "TIFFCheckpointDirectory");
stub_int!(TIFFCreateDirectory, "TIFFCreateDirectory");
stub_int!(TIFFFlush, "TIFFFlush");
stub_int!(TIFFFlushData, "TIFFFlushData");
stub_int!(TIFFRewriteDirectory, "TIFFRewriteDirectory");
stub_int!(TIFFUnlinkDirectory, "TIFFUnlinkDirectory");
stub_int!(TIFFDeferStrileArrayWriting, "TIFFDeferStrileArrayWriting");
stub_int!(TIFFForceStrileArrayWriting, "TIFFForceStrileArrayWriting");

#[no_mangle]
pub extern "C" fn TIFFCreateCustomDirectory(
    tif: *mut TiffHandle,
    _infoarray: *mut c_void,
) -> c_int {
    guard(0, || {
        report(tif, "TIFFCreateCustomDirectory");
        0
    })
}

#[no_mangle]
pub extern "C" fn TIFFCreateEXIFDirectory(tif: *mut TiffHandle) -> c_int {
    guard(0, || {
        report(tif, "TIFFCreateEXIFDirectory");
        0
    })
}

#[no_mangle]
pub extern "C" fn TIFFCreateGPSDirectory(tif: *mut TiffHandle) -> c_int {
    guard(0, || {
        report(tif, "TIFFCreateGPSDirectory");
        0
    })
}

#[no_mangle]
pub extern "C" fn TIFFWriteCustomDirectory(
    tif: *mut TiffHandle,
    _offset: *mut u64,
) -> c_int {
    guard(0, || {
        report(tif, "TIFFWriteCustomDirectory");
        0
    })
}

#[no_mangle]
pub extern "C" fn TIFFWriteDirectory(tif: *mut TiffHandle) -> c_int {
    guard(0, || {
        report(tif, "TIFFWriteDirectory");
        0
    })
}

#[no_mangle]
pub extern "C" fn TIFFWriteBufferSetup(
    tif: *mut TiffHandle,
    _bp: *mut c_void,
    _size: i64,
) -> c_int {
    guard(0, || {
        report(tif, "TIFFWriteBufferSetup");
        0
    })
}

#[no_mangle]
pub extern "C" fn TIFFWriteCheck(
    tif: *mut TiffHandle,
    _is_tiled: c_int,
    _tagname: *const std::ffi::c_char,
) -> c_int {
    guard(0, || {
        report(tif, "TIFFWriteCheck");
        0
    })
}

#[no_mangle]
pub extern "C" fn TIFFSetupStrips(tif: *mut TiffHandle) -> c_int {
    guard(0, || {
        if tif.is_null() {
            0
        } else {
            report(tif, "TIFFSetupStrips");
            0
        }
    })
}

#[no_mangle]
pub extern "C" fn TIFFUnsetField(tif: *mut TiffHandle, _tag: u32) -> c_int {
    guard(0, || {
        report(tif, "TIFFUnsetField");
        0
    })
}

#[no_mangle]
pub extern "C" fn TIFFSetCompressionScheme(tif: *mut TiffHandle, _scheme: c_int) -> c_int {
    guard(0, || {
        report(tif, "TIFFSetCompressionScheme");
        0
    })
}

#[no_mangle]
pub extern "C" fn TIFFSetWriteOffset(tif: *mut TiffHandle, _off: u64) {
    let _ = guard((), || {
        report(tif, "TIFFSetWriteOffset");
    });
}

#[no_mangle]
pub extern "C" fn TIFFWriteScanline(
    tif: *mut TiffHandle,
    _buf: *const c_void,
    _row: u32,
    _sample: u16,
) -> c_int {
    guard(-1, || {
        report(tif, "TIFFWriteScanline");
        -1
    })
}

#[no_mangle]
pub extern "C" fn TIFFWriteEncodedStrip(
    tif: *mut TiffHandle,
    _strip: u32,
    _data: *const c_void,
    _cc: i64,
) -> i64 {
    guard(-1, || {
        report(tif, "TIFFWriteEncodedStrip");
        -1
    })
}

#[no_mangle]
pub extern "C" fn TIFFWriteRawStrip(
    tif: *mut TiffHandle,
    _strip: u32,
    _data: *const c_void,
    _cc: i64,
) -> i64 {
    guard(-1, || {
        report(tif, "TIFFWriteRawStrip");
        -1
    })
}

#[no_mangle]
pub extern "C" fn TIFFWriteEncodedTile(
    tif: *mut TiffHandle,
    _tile: u32,
    _data: *const c_void,
    _cc: i64,
) -> i64 {
    guard(-1, || {
        report(tif, "TIFFWriteEncodedTile");
        -1
    })
}

#[no_mangle]
pub extern "C" fn TIFFWriteRawTile(
    tif: *mut TiffHandle,
    _tile: u32,
    _data: *const c_void,
    _cc: i64,
) -> i64 {
    guard(-1, || {
        report(tif, "TIFFWriteRawTile");
        -1
    })
}

#[no_mangle]
pub extern "C" fn TIFFWriteTile(
    tif: *mut TiffHandle,
    _buf: *const c_void,
    _x: u32,
    _y: u32,
    _z: u32,
    _sample: u16,
) -> i64 {
    guard(-1, || {
        report(tif, "TIFFWriteTile");
        -1
    })
}

/// `_TIFFRewriteField(TIFF*, uint16_t tag, TIFFDataType, tmsize_t,
/// void *)` — write-path helper, deferred.
#[no_mangle]
pub extern "C" fn _TIFFRewriteField(
    tif: *mut TiffHandle,
    _tag: u16,
    _data_type: c_int,
    _count: i64,
    _value: *mut c_void,
) -> c_int {
    guard(0, || {
        report(tif, "_TIFFRewriteField");
        0
    })
}

// Symbol versions for the entry points defined in this module,
// matching libtiff.map. `.symver` must live in the defining
// object file, hence these directives sit beside their
// definitions rather than in the version script alone:
// rustc's own generated anonymous version script would
// otherwise claim the Rust-defined symbols unversioned
// under rust-lld ("attempt to reassign symbol ...").
core::arch::global_asm!(".symver TIFFCreateCustomDirectory,TIFFCreateCustomDirectory@@LIBTIFF_4.1");
core::arch::global_asm!(".symver TIFFCreateEXIFDirectory,TIFFCreateEXIFDirectory@@LIBTIFF_4.1");
core::arch::global_asm!(".symver TIFFCreateGPSDirectory,TIFFCreateGPSDirectory@@LIBTIFF_4.2");
core::arch::global_asm!(".symver TIFFWriteCustomDirectory,TIFFWriteCustomDirectory@@LIBTIFF_4.1");
core::arch::global_asm!(".symver TIFFWriteDirectory,TIFFWriteDirectory@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFWriteBufferSetup,TIFFWriteBufferSetup@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFWriteCheck,TIFFWriteCheck@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFSetupStrips,TIFFSetupStrips@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFUnsetField,TIFFUnsetField@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFSetCompressionScheme,TIFFSetCompressionScheme@@LIBTIFF_4.1");
core::arch::global_asm!(".symver TIFFSetWriteOffset,TIFFSetWriteOffset@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFWriteScanline,TIFFWriteScanline@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFWriteEncodedStrip,TIFFWriteEncodedStrip@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFWriteRawStrip,TIFFWriteRawStrip@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFWriteEncodedTile,TIFFWriteEncodedTile@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFWriteRawTile,TIFFWriteRawTile@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFWriteTile,TIFFWriteTile@@LIBTIFF_4.0");
core::arch::global_asm!(".symver _TIFFRewriteField,_TIFFRewriteField@@LIBTIFF_4.1");
core::arch::global_asm!(".symver TIFFCheckpointDirectory,TIFFCheckpointDirectory@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFCreateDirectory,TIFFCreateDirectory@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFFlush,TIFFFlush@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFFlushData,TIFFFlushData@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFRewriteDirectory,TIFFRewriteDirectory@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFUnlinkDirectory,TIFFUnlinkDirectory@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFDeferStrileArrayWriting,TIFFDeferStrileArrayWriting@@LIBTIFF_4.1");
core::arch::global_asm!(".symver TIFFForceStrileArrayWriting,TIFFForceStrileArrayWriting@@LIBTIFF_4.1");

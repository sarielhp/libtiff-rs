//! Write-path FFI entry points (R4a sequential create/write + R4b
//! read-update stubs). Signatures follow `tiffio.h` / `tiffiop.h`.

use std::ffi::{c_char, c_int, c_void};

use tiff_core::TagValue;

use crate::field::{exif_fields_slice, gps_fields_slice, parse_field_array, CFieldArray};
use crate::{cstr_string, guard, TiffHandle};

fn emit_core_err(tif: *mut TiffHandle, module: &str, err: tiff_core::error::TiffCoreError) {
    crate::handlers::emit_error(tif, module, &format!("{err}"));
}

#[no_mangle]
pub extern "C" fn TIFFCheckpointDirectory(tif: *mut TiffHandle) -> c_int {
    guard(0, || {
        if tif.is_null() {
            return 0;
        }
        let doc = unsafe { &mut (*tif).doc };
        match doc.checkpoint_directory() {
            Ok(()) => 1,
            Err(e) => {
                emit_core_err(tif, "TIFFCheckpointDirectory", e);
                0
            }
        }
    })
}

/// Reset current directory fields (`0` on success, `-1` on error, per `tif_dir.c`).
#[no_mangle]
pub extern "C" fn TIFFCreateDirectory(tif: *mut TiffHandle) -> c_int {
    guard(-1, || {
        if tif.is_null() {
            return -1;
        }
        let handle = unsafe { &mut *tif };
        handle.on_directory_change();
        match handle.doc.create_directory() {
            Ok(()) => 0,
            Err(e) => {
                emit_core_err(tif, "TIFFCreateDirectory", e);
                -1
            }
        }
    })
}

#[no_mangle]
pub extern "C" fn TIFFRewriteDirectory(tif: *mut TiffHandle) -> c_int {
    guard(0, || {
        if tif.is_null() {
            return 0;
        }
        let doc = unsafe { &mut (*tif).doc };
        match doc.rewrite_directory() {
            Ok(()) => 1,
            Err(e) => {
                emit_core_err(tif, "TIFFRewriteDirectory", e);
                0
            }
        }
    })
}

#[no_mangle]
pub extern "C" fn TIFFUnlinkDirectory(tif: *mut TiffHandle, dirn: u32) -> c_int {
    guard(0, || {
        if tif.is_null() {
            return 0;
        }
        let handle = unsafe { &mut *tif };
        handle.on_directory_change();
        match handle.doc.unlink_directory(dirn) {
            Ok(()) => 1,
            Err(e) => {
                emit_core_err(tif, "TIFFUnlinkDirectory", e);
                0
            }
        }
    })
}

#[no_mangle]
pub extern "C" fn TIFFDeferStrileArrayWriting(tif: *mut TiffHandle) -> c_int {
    guard(0, || {
        if tif.is_null() {
            return 0;
        }
        let doc = unsafe { &mut (*tif).doc };
        match doc.defer_strile_array_writing() {
            Ok(()) => 1,
            Err(e) => {
                emit_core_err(tif, "TIFFDeferStrileArrayWriting", e);
                0
            }
        }
    })
}

#[no_mangle]
pub extern "C" fn TIFFForceStrileArrayWriting(tif: *mut TiffHandle) -> c_int {
    guard(0, || {
        if tif.is_null() {
            return 0;
        }
        let doc = unsafe { &mut (*tif).doc };
        match doc.force_strile_array_writing() {
            Ok(()) => 1,
            Err(e) => {
                emit_core_err(tif, "TIFFForceStrileArrayWriting", e);
                0
            }
        }
    })
}

#[no_mangle]
pub extern "C" fn TIFFFlush(tif: *mut TiffHandle) -> c_int {
    guard(0, || {
        if tif.is_null() {
            return 0;
        }
        let doc = unsafe { &mut (*tif).doc };
        match doc.flush() {
            Ok(()) => 1,
            Err(e) => {
                emit_core_err(tif, "TIFFFlush", e);
                0
            }
        }
    })
}

#[no_mangle]
pub extern "C" fn TIFFFlushData(tif: *mut TiffHandle) -> c_int {
    guard(0, || {
        if tif.is_null() {
            return 0;
        }
        let doc = unsafe { &mut (*tif).doc };
        match doc.flush_data() {
            Ok(()) => 1,
            Err(e) => {
                emit_core_err(tif, "TIFFFlushData", e);
                0
            }
        }
    })
}

#[no_mangle]
pub extern "C" fn TIFFCreateCustomDirectory(
    tif: *mut TiffHandle,
    infoarray: *const CFieldArray,
) -> c_int {
    guard(-1, || {
        if tif.is_null() {
            return -1;
        }
        let fields = parse_field_array(infoarray);
        let handle = unsafe { &mut *tif };
        handle.on_directory_change();
        handle.custom_dir_fields = fields.clone();
        match handle.doc.create_custom_directory(&fields) {
            Ok(()) => 0,
            Err(e) => {
                handle.custom_dir_fields.clear();
                emit_core_err(tif, "TIFFCreateCustomDirectory", e);
                -1
            }
        }
    })
}

#[no_mangle]
pub extern "C" fn TIFFCreateEXIFDirectory(tif: *mut TiffHandle) -> c_int {
    guard(-1, || {
        if tif.is_null() {
            return -1;
        }
        let fields = exif_fields_slice().to_vec();
        let handle = unsafe { &mut *tif };
        handle.on_directory_change();
        handle.custom_dir_fields = fields.clone();
        match handle.doc.create_custom_directory(&fields) {
            Ok(()) => 0,
            Err(e) => {
                handle.custom_dir_fields.clear();
                emit_core_err(tif, "TIFFCreateEXIFDirectory", e);
                -1
            }
        }
    })
}

#[no_mangle]
pub extern "C" fn TIFFCreateGPSDirectory(tif: *mut TiffHandle) -> c_int {
    guard(-1, || {
        if tif.is_null() {
            return -1;
        }
        let fields = gps_fields_slice().to_vec();
        let handle = unsafe { &mut *tif };
        handle.on_directory_change();
        handle.custom_dir_fields = fields.clone();
        match handle.doc.create_custom_directory(&fields) {
            Ok(()) => 0,
            Err(e) => {
                handle.custom_dir_fields.clear();
                emit_core_err(tif, "TIFFCreateGPSDirectory", e);
                -1
            }
        }
    })
}

#[no_mangle]
pub extern "C" fn TIFFWriteCustomDirectory(
    tif: *mut TiffHandle,
    offset: *mut u64,
) -> c_int {
    guard(0, || {
        if tif.is_null() || offset.is_null() {
            return 0;
        }
        let handle = unsafe { &mut *tif };
        match handle.doc.write_custom_directory() {
            Ok(off) => {
                unsafe { *offset = off };
                handle.on_directory_change();
                1
            }
            Err(e) => {
                emit_core_err(tif, "TIFFWriteCustomDirectory", e);
                0
            }
        }
    })
}

#[no_mangle]
pub extern "C" fn TIFFWriteDirectory(tif: *mut TiffHandle) -> c_int {
    guard(0, || {
        if tif.is_null() {
            return 0;
        }
        let doc = unsafe { &mut (*tif).doc };
        match doc.write_directory() {
            Ok(()) => 1,
            Err(e) => {
                emit_core_err(tif, "TIFFWriteDirectory", e);
                0
            }
        }
    })
}

#[no_mangle]
pub extern "C" fn TIFFWriteBufferSetup(
    tif: *mut TiffHandle,
    _bp: *mut c_void,
    _size: i64,
) -> c_int {
    guard(0, || {
        if tif.is_null() {
            return 0;
        }
        let doc = unsafe { &(*tif).doc };
        if !doc.is_write_mode() {
            crate::handlers::emit_error(
                tif,
                "TIFFWriteBufferSetup",
                "file not opened for writing",
            );
            return 0;
        }
        1
    })
}

#[no_mangle]
pub extern "C" fn TIFFWriteCheck(
    tif: *mut TiffHandle,
    is_tiled: c_int,
    tagname: *const c_char,
) -> c_int {
    guard(0, || {
        if tif.is_null() {
            return 0;
        }
        let module = cstr_string(tagname).unwrap_or_else(|| "TIFFWriteCheck".to_string());
        let doc = unsafe { &mut (*tif).doc };
        match doc.write_check(is_tiled, &module) {
            Ok(()) => 1,
            Err(e) => {
                emit_core_err(tif, &module, e);
                0
            }
        }
    })
}

#[no_mangle]
pub extern "C" fn TIFFSetupStrips(tif: *mut TiffHandle) -> c_int {
    guard(0, || {
        if tif.is_null() {
            return 0;
        }
        let doc = unsafe { &mut (*tif).doc };
        match doc.setup_strips() {
            Ok(()) => 1,
            Err(e) => {
                emit_core_err(tif, "TIFFSetupStrips", e);
                0
            }
        }
    })
}

#[no_mangle]
pub extern "C" fn TIFFUnsetField(tif: *mut TiffHandle, tag: u32) -> c_int {
    guard(0, || {
        if tif.is_null() {
            return 0;
        }
        let doc = unsafe { &mut (*tif).doc };
        match doc.unset_field(tag) {
            Ok(()) => 1,
            Err(e) => {
                emit_core_err(tif, "TIFFUnsetField", e);
                0
            }
        }
    })
}

#[no_mangle]
pub extern "C" fn TIFFSetCompressionScheme(tif: *mut TiffHandle, scheme: c_int) -> c_int {
    guard(0, || {
        if tif.is_null() || scheme < 0 || scheme > u16::MAX as c_int {
            return 0;
        }
        let doc = unsafe { &mut (*tif).doc };
        match doc.set_compression_scheme(scheme as u16) {
            Ok(()) => 1,
            Err(e) => {
                emit_core_err(tif, "TIFFSetCompressionScheme", e);
                0
            }
        }
    })
}

#[no_mangle]
pub extern "C" fn TIFFSetWriteOffset(tif: *mut TiffHandle, off: u64) {
    let _ = guard((), || {
        if !tif.is_null() {
            let doc = unsafe { &mut (*tif).doc };
            let _ = doc.set_write_offset(off);
        }
    });
}

#[no_mangle]
pub extern "C" fn TIFFWriteScanline(
    tif: *mut TiffHandle,
    buf: *const c_void,
    row: u32,
    sample: u16,
) -> c_int {
    guard(-1, || {
        if tif.is_null() || buf.is_null() {
            crate::handlers::emit_error(tif, "TIFFWriteScanline", "NULL buffer or handle");
            return -1;
        }
        let doc = unsafe { &mut (*tif).doc };
        let Ok(scanline) = usize::try_from(doc.scanline_size_64()) else {
            crate::handlers::emit_error(tif, "TIFFWriteScanline", "Scanline size overflow");
            return -1;
        };
        if scanline > isize::MAX as usize {
            crate::handlers::emit_error(tif, "TIFFWriteScanline", "Scanline size overflow");
            return -1;
        }
        let slice = if scanline == 0 {
            &[]
        } else {
            unsafe { std::slice::from_raw_parts(buf as *const u8, scanline) }
        };
        match doc.write_scanline(slice, row, sample) {
            Ok(()) => {
                unsafe { (*tif).cur_row = row };
                1
            }
            Err(e) => {
                emit_core_err(tif, "TIFFWriteScanline", e);
                -1
            }
        }
    })
}

#[no_mangle]
pub extern "C" fn TIFFWriteEncodedStrip(
    tif: *mut TiffHandle,
    strip: u32,
    data: *const c_void,
    cc: i64,
) -> i64 {
    guard(-1, || {
        if tif.is_null() || cc < 0 || (cc > 0 && data.is_null()) {
            crate::handlers::emit_error(
                tif,
                "TIFFWriteEncodedStrip",
                "Invalid buffer or byte count",
            );
            return -1;
        }
        let slice = if cc == 0 {
            &[]
        } else {
            unsafe { std::slice::from_raw_parts(data as *const u8, cc as usize) }
        };
        let doc = unsafe { &mut (*tif).doc };
        match doc.write_encoded_strip(strip, slice) {
            Ok(n) => {
                unsafe { (*tif).cur_strip = strip };
                n as i64
            }
            Err(e) => {
                emit_core_err(tif, "TIFFWriteEncodedStrip", e);
                -1
            }
        }
    })
}

#[no_mangle]
pub extern "C" fn TIFFWriteRawStrip(
    tif: *mut TiffHandle,
    strip: u32,
    data: *const c_void,
    cc: i64,
) -> i64 {
    guard(-1, || {
        if tif.is_null() || cc < 0 || (cc > 0 && data.is_null()) {
            crate::handlers::emit_error(
                tif,
                "TIFFWriteRawStrip",
                "Invalid buffer or byte count",
            );
            return -1;
        }
        let slice = if cc == 0 {
            &[]
        } else {
            unsafe { std::slice::from_raw_parts(data as *const u8, cc as usize) }
        };
        let doc = unsafe { &mut (*tif).doc };
        match doc.write_raw_strip(strip, slice) {
            Ok(n) => {
                unsafe { (*tif).cur_strip = strip };
                n as i64
            }
            Err(e) => {
                emit_core_err(tif, "TIFFWriteRawStrip", e);
                -1
            }
        }
    })
}

#[no_mangle]
pub extern "C" fn TIFFWriteEncodedTile(
    tif: *mut TiffHandle,
    tile: u32,
    data: *const c_void,
    cc: i64,
) -> i64 {
    guard(-1, || {
        if tif.is_null() || data.is_null() {
            crate::handlers::emit_error(
                tif,
                "TIFFWriteEncodedTile",
                "Invalid buffer or byte count",
            );
            return -1;
        }
        let doc = unsafe { &mut (*tif).doc };
        let tile_sz = i64::try_from(doc.tile_size()).unwrap_or(-1);
        if tile_sz <= 0 {
            crate::handlers::emit_error(tif, "TIFFWriteEncodedTile", "Zero tile size");
            return -1;
        }
        let eff_cc = if cc < 1 || cc > tile_sz { tile_sz } else { cc } as usize;
        let slice = unsafe { std::slice::from_raw_parts(data as *const u8, eff_cc) };
        match doc.write_encoded_tile(tile, slice) {
            Ok(n) => {
                unsafe { (*tif).cur_tile = tile };
                n as i64
            }
            Err(e) => {
                emit_core_err(tif, "TIFFWriteEncodedTile", e);
                -1
            }
        }
    })
}

#[no_mangle]
pub extern "C" fn TIFFWriteRawTile(
    tif: *mut TiffHandle,
    tile: u32,
    data: *const c_void,
    cc: i64,
) -> i64 {
    guard(-1, || {
        if tif.is_null() || cc < 0 || (cc > 0 && data.is_null()) {
            crate::handlers::emit_error(
                tif,
                "TIFFWriteRawTile",
                "Invalid buffer or byte count",
            );
            return -1;
        }
        let slice = if cc == 0 {
            &[]
        } else {
            unsafe { std::slice::from_raw_parts(data as *const u8, cc as usize) }
        };
        let doc = unsafe { &mut (*tif).doc };
        match doc.write_raw_tile(tile, slice) {
            Ok(n) => {
                unsafe { (*tif).cur_tile = tile };
                n as i64
            }
            Err(e) => {
                emit_core_err(tif, "TIFFWriteRawTile", e);
                -1
            }
        }
    })
}

#[no_mangle]
pub extern "C" fn TIFFWriteTile(
    tif: *mut TiffHandle,
    buf: *const c_void,
    x: u32,
    y: u32,
    z: u32,
    sample: u16,
) -> i64 {
    guard(-1, || {
        if tif.is_null() || buf.is_null() {
            crate::handlers::emit_error(tif, "TIFFWriteTile", "NULL buffer or handle");
            return -1;
        }
        let doc = unsafe { &mut (*tif).doc };
        let Ok(tile_bytes) = usize::try_from(doc.tile_size_64()) else {
            crate::handlers::emit_error(tif, "TIFFWriteTile", "Tile size overflow");
            return -1;
        };
        if tile_bytes > isize::MAX as usize {
            crate::handlers::emit_error(tif, "TIFFWriteTile", "Tile size overflow");
            return -1;
        }
        let slice = if tile_bytes == 0 {
            &[]
        } else {
            unsafe { std::slice::from_raw_parts(buf as *const u8, tile_bytes) }
        };
        match doc.write_tile(slice, x, y, z, sample) {
            Ok(n) => n as i64,
            Err(e) => {
                emit_core_err(tif, "TIFFWriteTile", e);
                -1
            }
        }
    })
}

/// `_TIFFRewriteField(TIFF*, uint16_t tag, TIFFDataType, tmsize_t, void *)`
#[no_mangle]
pub extern "C" fn _TIFFRewriteField(
    tif: *mut TiffHandle,
    tag: u16,
    data_type: c_int,
    count: i64,
    value: *mut c_void,
) -> c_int {
    guard(0, || {
        if tif.is_null() || count <= 0 || value.is_null() {
            crate::handlers::emit_error(tif, "_TIFFRewriteField", "Invalid arguments");
            return 0;
        }
        let n = count as usize;
        let tv = match data_type {
            1 | 7 => {
                let s = unsafe { std::slice::from_raw_parts(value as *const u8, n) };
                TagValue::U8Slice(s.to_vec())
            }
            2 => {
                let cstr = unsafe { std::ffi::CStr::from_ptr(value as *const std::ffi::c_char) };
                TagValue::Ascii(cstr.to_string_lossy().into_owned())
            }
            3 => {
                let s = unsafe { std::slice::from_raw_parts(value as *const u16, n) };
                if n == 1 { TagValue::U16(s[0]) } else { TagValue::U16Slice(s.to_vec()) }
            }
            4 | 13 => {
                let s = unsafe { std::slice::from_raw_parts(value as *const u32, n) };
                if n == 1 { TagValue::U32(s[0]) } else { TagValue::U32Slice(s.to_vec()) }
            }
            16 | 18 => {
                let s = unsafe { std::slice::from_raw_parts(value as *const u64, n) };
                TagValue::U64Slice(s.to_vec())
            }
            8 => {
                let s = unsafe { std::slice::from_raw_parts(value as *const i16, n) };
                if n == 1 {
                    TagValue::I16(s[0])
                } else {
                    TagValue::U16Slice(s.iter().map(|&x| x as u16).collect())
                }
            }
            9 => {
                let s = unsafe { std::slice::from_raw_parts(value as *const i32, n) };
                if n == 1 {
                    TagValue::I32(s[0])
                } else {
                    TagValue::U32Slice(s.iter().map(|&x| x as u32).collect())
                }
            }
            17 => {
                let s = unsafe { std::slice::from_raw_parts(value as *const i64, n) };
                if n == 1 {
                    TagValue::I64(s[0])
                } else {
                    TagValue::U64Slice(s.iter().map(|&x| x as u64).collect())
                }
            }
            11 => {
                let s = unsafe { std::slice::from_raw_parts(value as *const f32, n) };
                if n == 1 { TagValue::F32(s[0]) } else { TagValue::F32Slice(s.to_vec()) }
            }
            12 => {
                let s = unsafe { std::slice::from_raw_parts(value as *const f64, n) };
                if n == 1 { TagValue::F64(s[0]) } else { TagValue::F64Slice(s.to_vec()) }
            }
            other => {
                crate::handlers::emit_error(
                    tif,
                    "_TIFFRewriteField",
                    &format!("unsupported data type {other}"),
                );
                return 0;
            }
        };
        let doc = unsafe { &mut (*tif).doc };
        match doc.rewrite_field(u32::from(tag), tv) {
            Ok(()) => 1,
            Err(e) => {
                emit_core_err(tif, "_TIFFRewriteField", e);
                0
            }
        }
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

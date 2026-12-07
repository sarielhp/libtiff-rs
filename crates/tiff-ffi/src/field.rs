//! Field-info bindings: `TIFFFindField`, `TIFFFieldWithTag/Name`, the
//! `TIFFField*` accessors, `TIFFMergeFieldInfo`, `TIFFDataWidth`,
//! `TIFFReadCustomDirectory` field-array parsing, the exif/gps field
//! arrays, and the codec registry queries.

use std::ffi::{c_char, c_int, c_void};
use std::sync::Mutex;

use tiff_core::fields::{
    data_width, TiffDataType, TiffSetGetFieldType,
};
use tiff_core::FieldInfo;

use crate::handlers;
use crate::{cstr_string, guard, intern_cstring, TiffHandle};

/// `struct _TIFFField` (upstream `tif_dir.h` layout).
#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct CField {
    pub field_tag: u32,
    pub field_readcount: i16,
    pub field_writecount: i16,
    pub field_type: i32,
    pub field_anonymous: u32,
    pub set_get_field_type: i32,
    pub field_bit: u16,
    pub field_oktochange: u8,
    pub field_passcount: u8,
    pub field_name: *const c_char,
    pub field_subfields: *mut c_void,
}

/// Deprecated `TIFFFieldInfo` (public `tiffio.h` layout).
#[repr(C)]
#[derive(Clone, Copy)]
struct CFieldInfoDeprecated {
    field_tag: u32,
    field_readcount: i16,
    field_writecount: i16,
    field_type: i32,
    field_bit: u16,
    field_oktochange: u8,
    field_passcount: u8,
    field_name: *const c_char,
}

/// `struct _TIFFFieldArray` (upstream `tif_dir.h` layout).
#[repr(C)]
pub(crate) struct CFieldArray {
    pub array_type: i32,
    pub allocated_size: u32,
    pub count: u32,
    pub fields: *mut CField,
}

/// `struct TIFFCodec` (public `tiffio.h` layout).
#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct CCodec {
    pub name: *const c_char,
    pub scheme: u16,
    pub init: *mut c_void,
}

fn to_c_field(info: &FieldInfo) -> CField {
    CField {
        field_tag: info.tag,
        field_readcount: info.read_count as i16,
        field_writecount: info.write_count as i16,
        field_type: info.field_type.to_u16() as i32,
        // Fields reachable through the registry are real fields;
        // libtiff's anonymous flag is set only for the implicit
        // records it fabricates for unknown tags, which this
        // implementation never creates.
        field_anonymous: 0,
        set_get_field_type: info.setget.to_u16() as i32,
        field_bit: 0,
        field_oktochange: if info.ok_to_change { 1 } else { 0 },
        field_passcount: if info.pass_count { 1 } else { 0 },
        field_name: intern_cstring(info.name),
        field_subfields: std::ptr::null_mut(),
    }
}

/// Copy a `CField` into the handle arena and return its address.
fn arena_field(handle: &mut TiffHandle, info: &FieldInfo) -> *const CField {
    let cf = to_c_field(info);
    let bytes: &[u8] = unsafe {
        std::slice::from_raw_parts(
            &cf as *const CField as *const u8,
            std::mem::size_of::<CField>(),
        )
    };
    handle.arena_alloc(bytes, std::mem::align_of::<CField>()) as *const CField
}

fn leaked_field(info: &FieldInfo) -> *const CField {
    Box::leak(Box::new(to_c_field(info))) as *const CField
}

/// Look a field up in the order libtiff would: the current custom
/// directory's fields, then the document registry, then the standard
/// table.
pub(crate) fn lookup_field(handle: &TiffHandle, tag: u32) -> Option<FieldInfo> {
    if let Some(f) = handle.custom_dir_fields.iter().find(|f| f.tag == tag) {
        return Some(*f);
    }
    if let Some(f) = handle.doc.field_registry().field_with_tag(tag) {
        return Some(*f);
    }
    tiff_core::field_with_tag(tag).copied()
}

fn lookup_field_by_name(handle: &TiffHandle, name: &str) -> Option<FieldInfo> {
    if let Some(f) = handle.custom_dir_fields.iter().find(|f| f.name == name) {
        return Some(*f);
    }
    if let Some(f) = handle.doc.field_registry().field_with_name(name) {
        return Some(*f);
    }
    tiff_core::field_with_name(name).copied()
}

#[no_mangle]
pub extern "C" fn TIFFFindField(
    tif: *mut TiffHandle,
    tag: u32,
    data_type: i32,
) -> *const CField {
    guard(std::ptr::null(), || {
        let want = TiffDataType::from_u16(data_type as u16);
        let matches = |f: &FieldInfo| -> bool {
            f.tag == tag
                && match want {
                    None => data_type == 0,
                    Some(TiffDataType::Any) => true,
                    Some(dt) => f.field_type == dt,
                }
        };
        if tif.is_null() {
            return tiff_core::field_with_tag(tag)
                .filter(|f| matches(f))
                .map(leaked_field)
                .unwrap_or(std::ptr::null());
        }
        // SAFETY: live handle.
        let handle = unsafe { &mut *tif };
        let found = handle
            .custom_dir_fields
            .iter()
            .find(|f| matches(f))
            .copied()
            .or_else(|| {
                handle
                    .doc
                    .field_registry()
                    .iter()
                    .find(|f| matches(f))
                    .copied()
            })
            .or_else(|| tiff_core::field_with_tag(tag).filter(|f| matches(f)).copied());
        match found {
            Some(info) => arena_field(handle, &info),
            None => std::ptr::null(),
        }
    })
}

#[no_mangle]
pub extern "C" fn TIFFFieldWithTag(tif: *mut TiffHandle, tag: u32) -> *const CField {
    guard(std::ptr::null(), || {
        if tif.is_null() {
            return tiff_core::field_with_tag(tag)
                .map(leaked_field)
                .unwrap_or(std::ptr::null());
        }
        // SAFETY: live handle.
        let handle = unsafe { &mut *tif };
        match lookup_field(handle, tag) {
            Some(info) => arena_field(handle, &info),
            None => std::ptr::null(),
        }
    })
}

#[no_mangle]
pub extern "C" fn TIFFFieldWithName(
    tif: *mut TiffHandle,
    name: *const c_char,
) -> *const CField {
    guard(std::ptr::null(), || {
        let name_str = match cstr_string(name) {
            Some(s) => s,
            None => return std::ptr::null(),
        };
        if tif.is_null() {
            return tiff_core::field_with_name(&name_str)
                .map(leaked_field)
                .unwrap_or(std::ptr::null());
        }
        // SAFETY: live handle.
        let handle = unsafe { &mut *tif };
        match lookup_field_by_name(handle, &name_str) {
            Some(info) => arena_field(handle, &info),
            None => std::ptr::null(),
        }
    })
}

fn field_ref<'a>(field: *const CField) -> Option<&'a CField> {
    if field.is_null() {
        None
    } else {
        // SAFETY: caller passes a field pointer from a lookup above.
        Some(unsafe { &*field })
    }
}

#[no_mangle]
pub extern "C" fn TIFFFieldTag(field: *const CField) -> u32 {
    guard(0, || field_ref(field).map(|f| f.field_tag).unwrap_or(0))
}

#[no_mangle]
pub extern "C" fn TIFFFieldName(field: *const CField) -> *const c_char {
    guard(std::ptr::null(), || {
        field_ref(field)
            .map(|f| f.field_name)
            .unwrap_or(std::ptr::null())
    })
}

#[no_mangle]
pub extern "C" fn TIFFFieldDataType(field: *const CField) -> i32 {
    guard(0, || field_ref(field).map(|f| f.field_type).unwrap_or(0))
}

#[no_mangle]
pub extern "C" fn TIFFFieldPassCount(field: *const CField) -> c_int {
    guard(0, || {
        field_ref(field)
            .map(|f| if f.field_passcount != 0 { 1 } else { 0 })
            .unwrap_or(0)
    })
}

#[no_mangle]
pub extern "C" fn TIFFFieldReadCount(field: *const CField) -> c_int {
    guard(0, || {
        field_ref(field)
            .map(|f| f.field_readcount as c_int)
            .unwrap_or(0)
    })
}

#[no_mangle]
pub extern "C" fn TIFFFieldWriteCount(field: *const CField) -> c_int {
    guard(0, || {
        field_ref(field)
            .map(|f| f.field_writecount as c_int)
            .unwrap_or(0)
    })
}

#[no_mangle]
pub extern "C" fn TIFFFieldIsAnonymous(field: *const CField) -> c_int {
    guard(0, || {
        field_ref(field)
            .map(|f| if f.field_anonymous != 0 { 1 } else { 0 })
            .unwrap_or(0)
    })
}

#[no_mangle]
pub extern "C" fn TIFFFieldSetGetSize(field: *const CField) -> c_int {
    guard(0, || {
        let code = match field_ref(field) {
            Some(f) => f.set_get_field_type,
            None => return 0,
        };
        setget_size(code)
    })
}

/// `TIFFFieldSetGetSize` mapping over `TIFFSetGetFieldType` codes.
fn setget_size(code: i32) -> c_int {
    match code {
        // ASCII / Other / 8-bit forms.
        1 | 15 | 27 | 39 | 51 | 2 | 3 | 16 | 17 | 28 | 29 | 40 | 41 => 1,
        // 16-bit forms.
        4 | 5 | 18 | 19 | 30 | 31 | 42 | 43 => 2,
        // 32-bit forms (including UINT16_PAIR and INT).
        13 | 6 | 7 | 10 | 14 | 20 | 21 | 24 | 32 | 33 | 36 | 44 | 45 | 48 => 4,
        // 64-bit forms.
        8 | 9 | 11 | 12 | 22 | 23 | 25 | 26 | 34 | 35 | 37 | 38 | 46 | 47 | 49 | 50 => 8,
        _ => 0,
    }
}

#[no_mangle]
pub extern "C" fn TIFFFieldSetGetCountSize(field: *const CField) -> c_int {
    guard(0, || {
        let code = match field_ref(field) {
            Some(f) => f.set_get_field_type,
            None => return 0,
        };
        // C16_* = 27..=38 -> uint16_t count; C32_* = 39..=50 -> uint32_t.
        if (27..=38).contains(&code) {
            2
        } else if (39..=50).contains(&code) {
            4
        } else {
            0
        }
    })
}

#[no_mangle]
pub extern "C" fn TIFFDataWidth(data_type: i32) -> c_int {
    guard(0, || {
        if data_type < 0 {
            return 0;
        }
        match TiffDataType::from_u16(data_type as u16) {
            Some(dt) => data_width(dt) as c_int,
            None => 0,
        }
    })
}

/// Deduce a set/get kind for a deprecated `TIFFFieldInfo` entry
/// (which carries no setget kind), mirroring libtiff's derivation
/// from type, read count and pass-count.
fn deduce_setget(
    field_type: TiffDataType,
    read_count: i32,
    pass_count: bool,
) -> TiffSetGetFieldType {
    use TiffDataType as D;
    use TiffSetGetFieldType as S;
    let scalar = match field_type {
        D::Byte | D::Undefined => S::Uint8,
        D::Sbyte => S::Sint8,
        D::Ascii => S::Ascii,
        D::Short => S::Uint16,
        D::Sshort => S::Sint16,
        D::Long | D::Ifd => S::Uint32,
        D::Slong => S::Sint32,
        D::Rational => S::Float,
        D::Srational => S::Double,
        D::Float => S::Float,
        D::Double => S::Double,
        D::Long8 => S::Uint64,
        D::Slong8 => S::Sint64,
        D::Ifd8 => S::Ifd8,
        D::Any => S::Undefined,
    };
    if pass_count {
        let c32 = read_count == -3;
        return match (scalar, c32) {
            (S::Ascii, false) => S::C16Ascii,
            (S::Ascii, true) => S::C32Ascii,
            (S::Uint8, false) => S::C16Uint8,
            (S::Uint8, true) => S::C32Uint8,
            (S::Sint8, false) => S::C16Sint8,
            (S::Sint8, true) => S::C32Sint8,
            (S::Uint16, false) => S::C16Uint16,
            (S::Uint16, true) => S::C32Uint16,
            (S::Sint16, false) => S::C16Sint16,
            (S::Sint16, true) => S::C32Sint16,
            (S::Uint32, false) => S::C16Uint32,
            (S::Uint32, true) => S::C32Uint32,
            (S::Sint32, false) => S::C16Sint32,
            (S::Sint32, true) => S::C32Sint32,
            (S::Uint64, false) => S::C16Uint64,
            (S::Uint64, true) => S::C32Uint64,
            (S::Sint64, false) => S::C16Sint64,
            (S::Sint64, true) => S::C32Sint64,
            (S::Float, false) => S::C16Float,
            (S::Float, true) => S::C32Float,
            (S::Double, false) => S::C16Double,
            (S::Double, true) => S::C32Double,
            (S::Ifd8, false) => S::C16Ifd8,
            (S::Ifd8, true) => S::C32Ifd8,
            _ => scalar,
        };
    }
    if read_count == 2 && field_type == D::Short {
        return S::Uint16Pair;
    }
    if read_count > 1 || read_count == -1 || read_count == -2 || read_count == -3 {
        return match scalar {
            S::Ascii => S::C0Ascii,
            S::Uint8 => S::C0Uint8,
            S::Sint8 => S::C0Sint8,
            S::Uint16 => S::C0Uint16,
            S::Sint16 => S::C0Sint16,
            S::Uint32 => S::C0Uint32,
            S::Sint32 => S::C0Sint32,
            S::Uint64 => S::C0Uint64,
            S::Sint64 => S::C0Sint64,
            S::Float => S::C0Float,
            S::Double => S::C0Double,
            S::Ifd8 => S::C0Ifd8,
            other => other,
        };
    }
    scalar
}

fn cfield_to_info(cf: &CField) -> FieldInfo {
    let name: &'static str = if cf.field_name.is_null() {
        ""
    } else {
        let s = cstr_string(cf.field_name).unwrap_or_default();
        Box::leak(s.into_boxed_str())
    };
    FieldInfo {
        tag: cf.field_tag,
        read_count: cf.field_readcount as i32,
        write_count: cf.field_writecount as i32,
        field_type: TiffDataType::from_u16(cf.field_type as u16)
            .unwrap_or(TiffDataType::Any),
        setget: TiffSetGetFieldType::from_u16(cf.set_get_field_type as u16)
            .unwrap_or(TiffSetGetFieldType::Undefined),
        pass_count: cf.field_passcount != 0,
        ok_to_change: cf.field_oktochange != 0,
        name,
    }
}

/// Parse a `TIFFFieldArray` at `ptr` into core field infos.
pub(crate) fn parse_field_array(ptr: *const CFieldArray) -> Vec<FieldInfo> {
    if ptr.is_null() {
        return Vec::new();
    }
    // SAFETY: caller passes a valid TIFFFieldArray.
    let arr = unsafe { &*ptr };
    if arr.fields.is_null() || arr.count == 0 {
        return Vec::new();
    }
    // SAFETY: fields/count describe the caller's array.
    let slice = unsafe { std::slice::from_raw_parts(arr.fields, arr.count as usize) };
    slice.iter().map(cfield_to_info).collect()
}

#[no_mangle]
pub extern "C" fn TIFFReadCustomDirectory(
    tif: *mut TiffHandle,
    offset: u64,
    infoarray: *const CFieldArray,
) -> c_int {
    if tif.is_null() {
        return 0;
    }
    let fields = parse_field_array(infoarray);
    let outcome: Result<(), String> = guard(
        Result::Err("internal error".to_string()),
        || {
            // SAFETY: live handle checked above.
            let handle = unsafe { &mut *tif };
            handle.on_directory_change();
            handle.custom_dir_fields = fields.clone();
            match handle.doc.read_custom_directory(offset, &fields) {
                Ok(()) => Ok(()),
                Err(e) => Err(format!("{e}")),
            }
        },
    );
    match outcome {
        Ok(()) => 1,
        Err(msg) => {
            handlers::emit_error(tif, "TIFFReadCustomDirectory", &msg);
            // The custom snapshot was not loaded; drop the fields.
            // SAFETY: live handle.
            unsafe {
                (*tif).custom_dir_fields.clear();
            }
            0
        }
    }
}

/// Build a leaked `TIFFFieldArray` over `fields` (for the exif/gps
/// field tables).
fn leaked_field_array(array_type: i32, fields: &[FieldInfo]) -> *const CFieldArray {
    let mut owned: Vec<CField> = fields.iter().map(to_c_field).collect();
    let count = owned.len() as u32;
    let ptr = owned.as_mut_ptr();
    std::mem::forget(owned);
    Box::leak(Box::new(CFieldArray {
        array_type,
        allocated_size: 0,
        count,
        fields: ptr,
    })) as *const CFieldArray
}

pub(crate) fn exif_fields_slice() -> &'static [FieldInfo] {
    let all = tiff_core::standard_fields();
    let start = all
        .iter()
        .position(|f| f.tag == 33434 && f.name == "ExposureTime")
        .unwrap_or(all.len());
    let end = all[start..]
        .iter()
        .position(|f| f.tag == 0 && f.name == "VersionID")
        .map(|i| start + i)
        .unwrap_or(all.len());
    &all[start..end]
}

pub(crate) fn gps_fields_slice() -> &'static [FieldInfo] {
    let all = tiff_core::standard_fields();
    let start = all
        .iter()
        .position(|f| f.tag == 0 && f.name == "VersionID")
        .unwrap_or(all.len());
    let end = all[start..]
        .iter()
        .position(|f| f.tag == 317 && f.name == "Predictor")
        .map(|i| start + i)
        .unwrap_or(all.len());
    &all[start..end]
}

/// `tfiatExif` = 1, `tfiatGps` = 2 in upstream's TIFFFieldArrayType.
#[no_mangle]
pub extern "C" fn _TIFFGetExifFields() -> *const CFieldArray {
    guard(std::ptr::null(), || {
        static CACHE: Mutex<Option<usize>> = Mutex::new(None);
        let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(addr) = *cache {
            return addr as *const CFieldArray;
        }
        let arr = leaked_field_array(1, exif_fields_slice());
        *cache = Some(arr as usize);
        arr
    })
}

#[no_mangle]
pub extern "C" fn _TIFFGetGpsFields() -> *const CFieldArray {
    guard(std::ptr::null(), || {
        static CACHE: Mutex<Option<usize>> = Mutex::new(None);
        let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(addr) = *cache {
            return addr as *const CFieldArray;
        }
        let arr = leaked_field_array(2, gps_fields_slice());
        *cache = Some(arr as usize);
        arr
    })
}

#[no_mangle]
pub extern "C" fn TIFFMergeFieldInfo(
    tif: *mut TiffHandle,
    fields: *const CFieldInfoDeprecated,
    nfields: u32,
) -> c_int {
    guard(-1, || {
        if tif.is_null() || (fields.is_null() && nfields > 0) {
            return -1;
        }
        if nfields == 0 {
            return 0;
        }
        // SAFETY: caller passes nfields entries.
        let slice = unsafe { std::slice::from_raw_parts(fields, nfields as usize) };
        let mut infos: Vec<FieldInfo> = Vec::with_capacity(slice.len());
        for entry in slice {
            let name: &'static str = if entry.field_name.is_null() {
                ""
            } else {
                let s = cstr_string(entry.field_name).unwrap_or_default();
                Box::leak(s.into_boxed_str())
            };
            let field_type = TiffDataType::from_u16(entry.field_type as u16)
                .unwrap_or(TiffDataType::Any);
            let pass_count = entry.field_passcount != 0;
            if entry.field_bit == 0 {
                infos.push(FieldInfo {
                    tag: entry.field_tag,
                    read_count: 0,
                    write_count: 0,
                    field_type,
                    setget: TiffSetGetFieldType::Undefined,
                    pass_count,
                    ok_to_change: entry.field_oktochange != 0,
                    name,
                });
            } else {
                infos.push(FieldInfo {
                    tag: entry.field_tag,
                    read_count: entry.field_readcount as i32,
                    write_count: entry.field_writecount as i32,
                    field_type,
                    setget: deduce_setget(
                        field_type,
                        entry.field_readcount as i32,
                        pass_count,
                    ),
                    pass_count,
                    ok_to_change: entry.field_oktochange != 0,
                    name,
                });
            }
        }
        // SAFETY: live handle checked above.
        let handle = unsafe { &mut *tif };
        handle.doc.merge_field_info(&infos);
        0
    })
}

// ---------------------------------------------------------------------
// Codecs.
// ---------------------------------------------------------------------

unsafe extern "C" fn codec_init_configured(
    _tif: *mut TiffHandle,
    _scheme: c_int,
) -> c_int {
    1
}

unsafe extern "C" fn codec_init_not_configured(
    _tif: *mut TiffHandle,
    _scheme: c_int,
) -> c_int {
    1
}

struct RegisteredCodec {
    codec: usize,
    scheme: u16,
}

static REGISTERED_CODECS: Mutex<Vec<RegisteredCodec>> = Mutex::new(Vec::new());

fn builtin_codec_ptr(scheme: u16) -> Option<*const CCodec> {
    let info = tiff_core::codec_query::codec_info(scheme)?;
    static CACHE: Mutex<Option<std::collections::HashMap<u16, usize>>> =
        Mutex::new(None);
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    let map = cache.get_or_insert_with(std::collections::HashMap::new);
    if let Some(&addr) = map.get(&scheme) {
        return Some(addr as *const CCodec);
    }
    let configured = tiff_core::is_codec_configured(scheme);
    let init = if configured {
        codec_init_configured as *const std::ffi::c_void as *mut c_void
    } else {
        codec_init_not_configured as *const std::ffi::c_void as *mut c_void
    };
    let codec = Box::leak(Box::new(CCodec {
        name: intern_cstring(info.name),
        scheme,
        init,
    }));
    map.insert(scheme, codec as *const CCodec as usize);
    Some(codec as *const CCodec)
}

#[no_mangle]
pub extern "C" fn TIFFFindCODEC(scheme: u16) -> *const CCodec {
    guard(std::ptr::null(), || {
        if let Ok(list) = REGISTERED_CODECS.lock() {
            if let Some(rc) = list.iter().find(|r| r.scheme == scheme) {
                return rc.codec as *const CCodec;
            }
        }
        builtin_codec_ptr(scheme).unwrap_or(std::ptr::null())
    })
}

#[no_mangle]
pub extern "C" fn TIFFIsCODECConfigured(scheme: u16) -> c_int {
    guard(0, || {
        if tiff_core::is_codec_configured(scheme) {
            return 1;
        }
        if let Ok(list) = REGISTERED_CODECS.lock() {
            if list.iter().any(|r| r.scheme == scheme) {
                return 1;
            }
        }
        0
    })
}

#[no_mangle]
pub extern "C" fn TIFFGetConfiguredCODECs() -> *mut CCodec {
    guard(std::ptr::null_mut(), || {
        let mut codecs: Vec<CCodec> = Vec::new();
        if let Ok(list) = REGISTERED_CODECS.lock() {
            for rc in list.iter() {
                // SAFETY: leaked registered codec records.
                codecs.push(unsafe { *(rc.codec as *const CCodec) });
            }
        }
        for info in tiff_core::configured_codecs() {
            if let Some(p) = builtin_codec_ptr(info.scheme) {
                // SAFETY: leaked builtin codec records.
                codecs.push(unsafe { *p });
            }
        }
        // Terminating record with a NULL name, as upstream does.
        codecs.push(CCodec {
            name: std::ptr::null(),
            scheme: 0,
            init: std::ptr::null_mut(),
        });
        let byte_len = codecs.len() * std::mem::size_of::<CCodec>();
        let ptr = unsafe { libc::malloc(byte_len.max(1)) } as *mut CCodec;
        if ptr.is_null() {
            return std::ptr::null_mut();
        }
        // SAFETY: fresh allocation sized for the records.
        unsafe {
            std::ptr::copy_nonoverlapping(codecs.as_ptr(), ptr, codecs.len());
        }
        ptr
    })
}

#[no_mangle]
pub extern "C" fn TIFFRegisterCODEC(
    scheme: u16,
    name: *const c_char,
    init: *mut c_void,
) -> *mut CCodec {
    guard(std::ptr::null_mut(), || {
        let name_str = cstr_string(name).unwrap_or_default();
        let codec = Box::leak(Box::new(CCodec {
            name: intern_cstring(&name_str),
            scheme,
            init,
        }));
        if let Ok(mut list) = REGISTERED_CODECS.lock() {
            list.push(RegisteredCodec {
                codec: codec as *const CCodec as usize,
                scheme,
            });
        }
        codec as *mut CCodec
    })
}

#[no_mangle]
pub extern "C" fn TIFFUnRegisterCODEC(codec: *mut CCodec) {
    let _ = guard((), || {
        if codec.is_null() {
            return;
        }
        let scheme = unsafe { (*codec).scheme };
        let mut removed = false;
        if let Ok(mut list) = REGISTERED_CODECS.lock() {
            if let Some(pos) = list
                .iter()
                .position(|r| r.codec == codec as *const CCodec as usize)
            {
                list.remove(pos);
                removed = true;
            }
        }
        if !removed {
            let name = if unsafe { (*codec).name }.is_null() {
                String::new()
            } else {
                // SAFETY: codec name is NUL-terminated.
                cstr_string(unsafe { (*codec).name }).unwrap_or_default()
            };
            handlers::emit_error(
                std::ptr::null_mut(),
                "TIFFUnRegisterCODEC",
                &format!(
                    "Cannot remove compression scheme {name} ({scheme}); not registered"
                ),
            );
        }
    });
}

#[no_mangle]
pub extern "C" fn TIFFGetMaxCompressionRatio(tif: *mut TiffHandle) -> u64 {
    guard(0, || {
        if tif.is_null() {
            return 0;
        }
        // SAFETY: live handle.
        let handle = unsafe { &*tif };
        let info = handle.doc.info();
        match info.compression {
            1 => 1,
            2 | 3 | 32771 => 250,
            4 => u64::from(if info.is_tiled { info.tile_width } else { info.width }),
            5 => 1400,
            7 => {
                if info.photometric == Some(6) && info.planar_config == 1 && info.samples_per_pixel == 3 {
                    if info.bits_per_sample.first().copied() == Some(12) { 768 } else { 512 }
                } else {
                    0
                }
            }
            8 | 32946 => 1032,
            32773 => 64,
            32909 => 1032 * 4,
            34925 => 7000,
            50001 => if info.samples_per_pixel == 4 { 104_194 } else { 78_146 },
            _ => 0,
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
core::arch::global_asm!(".symver TIFFFindField,TIFFFindField@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFFieldWithTag,TIFFFieldWithTag@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFFieldWithName,TIFFFieldWithName@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFFieldTag,TIFFFieldTag@@LIBTIFF_4.1");
core::arch::global_asm!(".symver TIFFFieldName,TIFFFieldName@@LIBTIFF_4.1");
core::arch::global_asm!(".symver TIFFFieldDataType,TIFFFieldDataType@@LIBTIFF_4.1");
core::arch::global_asm!(".symver TIFFFieldPassCount,TIFFFieldPassCount@@LIBTIFF_4.1");
core::arch::global_asm!(".symver TIFFFieldReadCount,TIFFFieldReadCount@@LIBTIFF_4.1");
core::arch::global_asm!(".symver TIFFFieldWriteCount,TIFFFieldWriteCount@@LIBTIFF_4.1");
core::arch::global_asm!(".symver TIFFFieldIsAnonymous,TIFFFieldIsAnonymous@@LIBTIFF_4.4");
core::arch::global_asm!(".symver TIFFFieldSetGetSize,TIFFFieldSetGetSize@@LIBTIFF_4.4");
core::arch::global_asm!(".symver TIFFFieldSetGetCountSize,TIFFFieldSetGetCountSize@@LIBTIFF_4.4");
core::arch::global_asm!(".symver TIFFDataWidth,TIFFDataWidth@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFReadCustomDirectory,TIFFReadCustomDirectory@@LIBTIFF_4.0");
core::arch::global_asm!(".symver _TIFFGetExifFields,_TIFFGetExifFields@@LIBTIFF_4.2");
core::arch::global_asm!(".symver _TIFFGetGpsFields,_TIFFGetGpsFields@@LIBTIFF_4.2");
core::arch::global_asm!(".symver TIFFMergeFieldInfo,TIFFMergeFieldInfo@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFFindCODEC,TIFFFindCODEC@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFIsCODECConfigured,TIFFIsCODECConfigured@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFGetConfiguredCODECs,TIFFGetConfiguredCODECs@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFRegisterCODEC,TIFFRegisterCODEC@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFUnRegisterCODEC,TIFFUnRegisterCODEC@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFGetMaxCompressionRatio,TIFFGetMaxCompressionRatio@@LIBTIFF_4.7.2");

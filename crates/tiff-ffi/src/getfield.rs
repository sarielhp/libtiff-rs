//! `TIFFGetField` value/shape resolution.
//!
//! The C trampoline owns the `va_list`; this module decides, for a
//! tag, which value to return and how the caller expects to receive
//! it (its out-parameter *shape*), allocates any array/string payload
//! in the handle's per-directory arena, and reports scalar bits or
//! arena pointers back in a `GetFieldResult`. The trampoline then
//! pops the exact typed out-pointers and populates them.
//!
//! Shape selection mirrors upstream `_TIFFVGetField` (`tif_dir.c`):
//! the hand-written switch for the well-known tags first (scalar
//! `uint16_t*`/`uint32_t*`, the two-pop `uint16_t` pairs, pass-count
//! `ExtraSamples`/`SubIFD`, `const char**` `InkNames`, the
//! `const float**` `ReferenceBlackWhite`, and the three-pop
//! `ColorMap`/`TransferFunction`), then the generic custom-field
//! rules (pass-count => count pointer + array pointer; ASCII, variable
//! or multi-count => array pointer; otherwise a scalar typed by the
//! field's set/get kind).

use std::ffi::{c_int, c_void};

use tiff_core::fields::{TiffDataType, TiffSetGetFieldType};
use tiff_core::tags::TagValue;
use tiff_core::FieldInfo;

use crate::field::lookup_field;
use crate::{guard, TiffHandle};

#[repr(C)]
pub struct GetFieldResult {
    pub shape: i32,
    pub count: u32,
    pub scalar: u64,
    pub scalar2: u64,
    pub ptr: *const c_void,
    pub ptr2: *const c_void,
    pub ptr3: *const c_void,
}

impl GetFieldResult {
    fn none() -> Self {
        Self {
            shape: SHAPE_NONE,
            count: 0,
            scalar: 0,
            scalar2: 0,
            ptr: std::ptr::null(),
            ptr2: std::ptr::null(),
            ptr3: std::ptr::null(),
        }
    }
    fn scalar(shape: i32, v: u64) -> Self {
        Self {
            shape,
            scalar: v,
            ..Self::none()
        }
    }
}

// Shape codes shared with crates/trampoline.c.
pub(crate) const SHAPE_NONE: i32 = 0;
const SHAPE_U8: i32 = 1;
const SHAPE_I8: i32 = 2;
const SHAPE_U16: i32 = 3;
const SHAPE_I16: i32 = 4;
const SHAPE_U32: i32 = 5;
const SHAPE_I32: i32 = 6;
const SHAPE_U64: i32 = 7;
const SHAPE_I64: i32 = 8;
const SHAPE_F32: i32 = 9;
const SHAPE_F64: i32 = 10;
const SHAPE_ASCII_PTR: i32 = 11;
const SHAPE_U16_PAIR: i32 = 12;
const SHAPE_F32_PTR: i32 = 13;
const SHAPE_U8_PTR: i32 = 14;
const SHAPE_U16_PTR: i32 = 15;
const SHAPE_U32_PTR: i32 = 16;
const SHAPE_U64_PTR: i32 = 17;
const SHAPE_I16_PTR: i32 = 18;
const SHAPE_I32_PTR: i32 = 19;
const SHAPE_I64_PTR: i32 = 20;
const SHAPE_F64_PTR: i32 = 21;
const SHAPE_THREE_U16: i32 = 22;
const SHAPE_C16_U8: i32 = 23;
const SHAPE_C32_U8: i32 = 24;
const SHAPE_C16_U16: i32 = 25;
const SHAPE_C32_U16: i32 = 26;
const SHAPE_C16_U32: i32 = 27;
const SHAPE_C32_U32: i32 = 28;
const SHAPE_C16_U64: i32 = 29;
const SHAPE_C32_U64: i32 = 30;
const SHAPE_C16_F32: i32 = 31;
const SHAPE_C32_F32: i32 = 32;
const SHAPE_C16_F64: i32 = 33;
const SHAPE_C32_F64: i32 = 34;
const SHAPE_C16_ASCII: i32 = 35;
const SHAPE_C32_ASCII: i32 = 36;
const SHAPE_C16_I16: i32 = 37;
const SHAPE_C32_I16: i32 = 38;
const SHAPE_C16_I32: i32 = 39;
const SHAPE_C32_I32: i32 = 40;
const SHAPE_C16_I64: i32 = 41;
const SHAPE_C32_I64: i32 = 42;

const TAG_JPEGCOLORMODE: u32 = 65538;

fn to_i64(v: &TagValue) -> i64 {
    match v {
        TagValue::U16(x) => i64::from(*x),
        TagValue::U32(x) => i64::from(*x),
        TagValue::U64(x) => *x as i64,
        TagValue::I16(x) => i64::from(*x),
        TagValue::I32(x) => i64::from(*x),
        TagValue::I64(x) => *x,
        TagValue::F32(x) => *x as i64,
        TagValue::F64(x) => *x as i64,
        TagValue::U16Pair(a, _) => i64::from(*a),
        TagValue::F32Pair(a, _) => *a as i64,
        TagValue::F32Six(xs) => xs[0] as i64,
        TagValue::U8Slice(xs) => xs.first().copied().map(i64::from).unwrap_or(0),
        TagValue::U16Slice(xs) => xs.first().copied().map(i64::from).unwrap_or(0),
        TagValue::U32Slice(xs) => xs.first().copied().map(i64::from).unwrap_or(0),
        TagValue::U64Slice(xs) => xs.first().copied().map(|x| x as i64).unwrap_or(0),
        TagValue::F32Slice(xs) => xs.first().copied().map(|x| x as i64).unwrap_or(0),
        TagValue::F64Slice(xs) => xs.first().copied().map(|x| x as i64).unwrap_or(0),
        TagValue::Ascii(_) => 0,
        TagValue::ThreeU16(a, _, _) => a.first().copied().map(i64::from).unwrap_or(0),
    }
}

fn to_f64(v: &TagValue) -> f64 {
    match v {
        TagValue::F32(x) => f64::from(*x),
        TagValue::F64(x) => *x,
        TagValue::F32Pair(a, _) => f64::from(*a),
        TagValue::F32Six(xs) => f64::from(xs[0]),
        TagValue::F32Slice(xs) => xs.first().copied().map(f64::from).unwrap_or(0.0),
        TagValue::F64Slice(xs) => xs.first().copied().unwrap_or(0.0),
        TagValue::U16(_) | TagValue::U32(_) | TagValue::U64(_) | TagValue::I16(_)
        | TagValue::I32(_) | TagValue::I64(_) => to_i64(v) as f64,
        _ => 0.0,
    }
}

fn pair_values(v: &TagValue) -> (u16, u16) {
    match v {
        TagValue::U16Pair(a, b) => (*a, *b),
        TagValue::U16Slice(xs) => (
            xs.first().copied().unwrap_or(0),
            xs.get(1).copied().unwrap_or(0),
        ),
        TagValue::U32Slice(xs) => (
            u16::try_from(xs.first().copied().unwrap_or(0)).unwrap_or(0),
            u16::try_from(xs.get(1).copied().unwrap_or(0)).unwrap_or(0),
        ),
        TagValue::U8Slice(xs) => (
            u16::from(xs.first().copied().unwrap_or(0)),
            u16::from(xs.get(1).copied().unwrap_or(0)),
        ),
        _ => {
            let a = v.as_u16().unwrap_or(0);
            (a, 0)
        }
    }
}

fn element_count(v: &TagValue) -> usize {
    match v {
        TagValue::U8Slice(xs) => xs.len(),
        TagValue::U16Slice(xs) => xs.len(),
        TagValue::U32Slice(xs) => xs.len(),
        TagValue::U64Slice(xs) => xs.len(),
        TagValue::F32Slice(xs) => xs.len(),
        TagValue::F64Slice(xs) => xs.len(),
        TagValue::U16Pair(_, _) | TagValue::F32Pair(_, _) => 2,
        TagValue::F32Six(_) => 6,
        TagValue::Ascii(s) => s.len(),
        TagValue::ThreeU16(a, _, _) => a.len(),
        _ => 1,
    }
}

/// Extract the numeric elements of a value as `i64`s where a field
/// type dictates an integer element representation.
fn int_elements(v: &TagValue) -> Vec<i64> {
    match v {
        TagValue::U8Slice(xs) => xs.iter().map(|x| i64::from(*x)).collect(),
        TagValue::U16Slice(xs) => xs.iter().map(|x| i64::from(*x)).collect(),
        TagValue::U32Slice(xs) => xs.iter().map(|x| i64::from(*x)).collect(),
        TagValue::U64Slice(xs) => xs.iter().map(|x| *x as i64).collect(),
        TagValue::F32Slice(xs) => xs.iter().map(|x| *x as i64).collect(),
        TagValue::F64Slice(xs) => xs.iter().map(|x| *x as i64).collect(),
        TagValue::U16Pair(a, b) => vec![i64::from(*a), i64::from(*b)],
        TagValue::F32Pair(a, b) => vec![*a as i64, *b as i64],
        TagValue::F32Six(xs) => xs.iter().map(|x| *x as i64).collect(),
        _ => vec![to_i64(v)],
    }
}

fn float_elements(v: &TagValue) -> Vec<f64> {
    match v {
        TagValue::F32Slice(xs) => xs.iter().map(|x| f64::from(*x)).collect(),
        TagValue::F64Slice(xs) => xs.clone(),
        TagValue::F32Pair(a, b) => vec![f64::from(*a), f64::from(*b)],
        TagValue::F32Six(xs) => xs.iter().map(|x| f64::from(*x)).collect(),
        _ => vec![to_f64(v)],
    }
}

/// Arena bytes for an array value under element type `field_type`.
fn array_bytes(field_type: TiffDataType, v: &TagValue) -> Vec<u8> {
    use TiffDataType as D;
    let mut out = Vec::new();
    match field_type {
        D::Byte | D::Sbyte | D::Undefined | D::Ascii => {
            for x in int_elements(v) {
                out.push(x as u8);
            }
        }
        D::Short => {
            for x in int_elements(v) {
                out.extend_from_slice(&(x as u16).to_ne_bytes());
            }
        }
        D::Sshort => {
            for x in int_elements(v) {
                out.extend_from_slice(&(x as i16).to_ne_bytes());
            }
        }
        D::Long | D::Ifd => {
            for x in int_elements(v) {
                out.extend_from_slice(&(x as u32).to_ne_bytes());
            }
        }
        D::Slong => {
            for x in int_elements(v) {
                out.extend_from_slice(&(x as i32).to_ne_bytes());
            }
        }
        D::Long8 | D::Ifd8 => {
            for x in int_elements(v) {
                out.extend_from_slice(&(x as u64).to_ne_bytes());
            }
        }
        D::Slong8 => {
            for x in int_elements(v) {
                out.extend_from_slice(&x.to_ne_bytes());
            }
        }
        D::Float => {
            for x in float_elements(v) {
                out.extend_from_slice(&(x as f32).to_ne_bytes());
            }
        }
        D::Double => {
            for x in float_elements(v) {
                out.extend_from_slice(&x.to_ne_bytes());
            }
        }
        D::Rational | D::Srational => {
            // RATIONAL arrays surface as floats (setget decides the
            // width); default to f32 elements, matching C0_FLOAT.
            for x in float_elements(v) {
                out.extend_from_slice(&(x as f32).to_ne_bytes());
            }
        }
        D::Any => {
            out.extend_from_slice(&v_bytes(v));
        }
    }
    out
}

fn v_bytes(v: &TagValue) -> Vec<u8> {
    match v {
        TagValue::U8Slice(xs) => xs.clone(),
        TagValue::U16Slice(xs) => xs
            .iter()
            .flat_map(|x| x.to_ne_bytes())
            .collect(),
        TagValue::U32Slice(xs) => xs
            .iter()
            .flat_map(|x| x.to_ne_bytes())
            .collect(),
        TagValue::U64Slice(xs) => xs
            .iter()
            .flat_map(|x| x.to_ne_bytes())
            .collect(),
        TagValue::F32Slice(xs) => xs
            .iter()
            .flat_map(|x| x.to_ne_bytes())
            .collect(),
        TagValue::F64Slice(xs) => xs
            .iter()
            .flat_map(|x| x.to_ne_bytes())
            .collect(),
        TagValue::Ascii(s) => {
            let mut b = s.as_bytes().to_vec();
            b.push(0);
            b
        }
        other => vec![to_i64(other) as u8],
    }
}

fn alloc_array(handle: &mut TiffHandle, field_type: TiffDataType, v: &TagValue) -> *const c_void {
    let bytes = array_bytes(field_type, v);
    let align = field_type.width().max(1) as usize;
    handle.arena_alloc(&bytes, align)
}

fn alloc_ascii(handle: &mut TiffHandle, s: &str) -> *const c_void {
    let mut bytes = s.as_bytes().to_vec();
    bytes.push(0);
    handle.arena_alloc(&bytes, 1)
}

fn alloc_three_u16(
    handle: &mut TiffHandle,
    planes: &[Vec<u16>],
) -> (*const c_void, *const c_void, *const c_void) {
    let mut ptrs = [std::ptr::null::<c_void>(); 3];
    for (i, plane) in planes.iter().take(3).enumerate() {
        if plane.is_empty() {
            continue;
        }
        let bytes: Vec<u8> = plane.iter().flat_map(|x| x.to_ne_bytes()).collect();
        ptrs[i] = handle.arena_alloc(&bytes, 2);
    }
    (ptrs[0], ptrs[1], ptrs[2])
}

/// Shape for a pass-count (C16/C32) array under element `field_type`.
fn passcount_shape(field_type: TiffDataType, c32: bool) -> i32 {
    use TiffDataType as D;
    match (field_type, c32) {
        (D::Byte | D::Undefined | D::Sbyte, false) => SHAPE_C16_U8,
        (D::Byte | D::Undefined | D::Sbyte, true) => SHAPE_C32_U8,
        (D::Short, false) => SHAPE_C16_U16,
        (D::Short, true) => SHAPE_C32_U16,
        (D::Sshort, false) => SHAPE_C16_I16,
        (D::Sshort, true) => SHAPE_C32_I16,
        (D::Long | D::Ifd, false) => SHAPE_C16_U32,
        (D::Long | D::Ifd, true) => SHAPE_C32_U32,
        (D::Slong, false) => SHAPE_C16_I32,
        (D::Slong, true) => SHAPE_C32_I32,
        (D::Long8 | D::Ifd8, false) => SHAPE_C16_U64,
        (D::Long8 | D::Ifd8, true) => SHAPE_C32_U64,
        (D::Slong8, false) => SHAPE_C16_I64,
        (D::Slong8, true) => SHAPE_C32_I64,
        (D::Float | D::Rational, false) => SHAPE_C16_F32,
        (D::Float | D::Rational, true) => SHAPE_C32_F32,
        (D::Double | D::Srational, false) => SHAPE_C16_F64,
        (D::Double | D::Srational, true) => SHAPE_C32_F64,
        (D::Ascii, false) => SHAPE_C16_ASCII,
        (D::Ascii, true) => SHAPE_C32_ASCII,
        (_, false) => SHAPE_C16_U8,
        (_, true) => SHAPE_C32_U8,
    }
}

fn array_ptr_shape(field_type: TiffDataType) -> i32 {
    use TiffDataType as D;
    match field_type {
        D::Byte | D::Undefined | D::Sbyte => SHAPE_U8_PTR,
        D::Short => SHAPE_U16_PTR,
        D::Sshort => SHAPE_I16_PTR,
        D::Long | D::Ifd => SHAPE_U32_PTR,
        D::Slong => SHAPE_I32_PTR,
        D::Long8 | D::Ifd8 => SHAPE_U64_PTR,
        D::Slong8 => SHAPE_I64_PTR,
        D::Float | D::Rational => SHAPE_F32_PTR,
        D::Double | D::Srational => SHAPE_F64_PTR,
        D::Ascii => SHAPE_ASCII_PTR,
        D::Any => SHAPE_U8_PTR,
    }
}

fn scalar_for_setget(setget: TiffSetGetFieldType, v: &TagValue) -> GetFieldResult {
    use TiffSetGetFieldType as S;
    match setget {
        S::Uint8 => GetFieldResult::scalar(SHAPE_U8, to_i64(v) as u64),
        S::Sint8 => GetFieldResult::scalar(SHAPE_I8, to_i64(v) as u64),
        S::Uint16 => GetFieldResult::scalar(SHAPE_U16, to_i64(v) as u64),
        S::Sint16 => GetFieldResult::scalar(SHAPE_I16, to_i64(v) as u64),
        S::Uint32 => GetFieldResult::scalar(SHAPE_U32, to_i64(v) as u64),
        S::Sint32 | S::Int => GetFieldResult::scalar(SHAPE_I32, to_i64(v) as u64),
        S::Uint64 | S::Ifd8 => GetFieldResult::scalar(SHAPE_U64, to_i64(v) as u64),
        S::Sint64 => GetFieldResult::scalar(SHAPE_I64, to_i64(v) as u64),
        S::Float => GetFieldResult::scalar(SHAPE_F32, u64::from((to_f64(v) as f32).to_bits())),
        S::Double => GetFieldResult::scalar(SHAPE_F64, to_f64(v).to_bits()),
        S::Uint16Pair => {
            let (a, b) = pair_values(v);
            let mut r = GetFieldResult::scalar(SHAPE_U16_PAIR, u64::from(a));
            r.scalar2 = u64::from(b);
            r
        }
        _ => GetFieldResult::scalar(SHAPE_U16, to_i64(v) as u64),
    }
}

fn resolve(
    handle: &mut TiffHandle,
    tag: u32,
    field: &FieldInfo,
    value: &TagValue,
) -> GetFieldResult {
    let custom_override = handle.custom_dir_fields.iter().any(|f| f.tag == tag);
    // ---- upstream _TIFFVGetField switch (well-known tags) ----
    if !custom_override {
        match tag {
        // Three-pop plane arrays.
        320 | 301 => {
            let planes: Vec<Vec<u16>> = match value {
                TagValue::ThreeU16(a, b, c) => vec![a.clone(), b.clone(), c.clone()],
                TagValue::U16Slice(xs) => vec![xs.clone(), Vec::new(), Vec::new()],
                _ => vec![Vec::new(), Vec::new(), Vec::new()],
            };
            let (p1, p2, p3) = alloc_three_u16(handle, &planes);
            let mut r = GetFieldResult::none();
            r.shape = SHAPE_THREE_U16;
            r.ptr = p1;
            r.ptr2 = p2;
            r.ptr3 = p3;
            r.count = planes.first().map(|p| p.len() as u32).unwrap_or(0);
            return r;
        }
        // const float** (six rationals).
        532 => {
            let bytes: Vec<u8> = match value {
                TagValue::F32Six(xs) => xs.iter().flat_map(|x| x.to_ne_bytes()).collect(),
                _ => float_elements(value)
                    .iter()
                    .take(6)
                    .flat_map(|x| (*x as f32).to_ne_bytes())
                    .collect(),
            };
            let ptr = handle.arena_alloc(&bytes, 4);
            let mut r = GetFieldResult::none();
            r.shape = SHAPE_F32_PTR;
            r.ptr = ptr;
            r.count = 6;
            return r;
        }
        // uint64_t** strile arrays.
        273 | 279 | 324 | 325 => {
            let elems: Vec<u64> = int_elements(value).iter().map(|x| *x as u64).collect();
            if elems.is_empty() {
                return GetFieldResult::none();
            }
            let bytes: Vec<u8> = elems.iter().flat_map(|x| x.to_ne_bytes()).collect();
            let ptr = handle.arena_alloc(&bytes, 8);
            let mut r = GetFieldResult::none();
            r.shape = SHAPE_U64_PTR;
            r.ptr = ptr;
            r.count = elems.len() as u32;
            return r;
        }
        // Pass-count ExtraSamples: uint16_t* count, const uint16_t**.
        338 => {
            let elems: Vec<u16> = int_elements(value)
                .iter()
                .map(|x| *x as u16)
                .collect();
            let bytes: Vec<u8> = elems.iter().flat_map(|x| x.to_ne_bytes()).collect();
            let ptr = if elems.is_empty() {
                std::ptr::null()
            } else {
                handle.arena_alloc(&bytes, 2)
            };
            let mut r = GetFieldResult::none();
            r.shape = SHAPE_C16_U16;
            r.ptr = ptr;
            r.count = elems.len() as u32;
            return r;
        }
        // Pass-count SubIFD: uint16_t* count, const uint64_t**.
        330 => {
            let elems: Vec<u64> = int_elements(value).iter().map(|x| *x as u64).collect();
            let ptr = if elems.is_empty() {
                std::ptr::null()
            } else {
                let bytes: Vec<u8> = elems.iter().flat_map(|x| x.to_ne_bytes()).collect();
                handle.arena_alloc(&bytes, 8)
            };
            let mut r = GetFieldResult::none();
            r.shape = SHAPE_C16_U64;
            r.ptr = ptr;
            r.count = elems.len() as u32;
            return r;
        }
        // const char** only (no count in the switch case).
        333 => {
            let s = match value {
                TagValue::Ascii(s) => s.clone(),
                _ => String::new(),
            };
            let mut r = GetFieldResult::none();
            r.shape = SHAPE_ASCII_PTR;
            r.ptr = alloc_ascii(handle, &s);
            r.count = s.len() as u32;
            return r;
        }
        // Two-pop uint16 pairs.
        297 | 321 | 530 => {
            let (a, b) = pair_values(value);
            let mut r = GetFieldResult::scalar(SHAPE_U16_PAIR, u64::from(a));
            r.scalar2 = u64::from(b);
            r.count = 2;
            return r;
        }
        // SMin/SMaxSampleValue: double*.
        340 | 341 => {
            return GetFieldResult::scalar(SHAPE_F64, to_f64(value).to_bits());
        }
        // Scalar uint16_t* tags.
        258 | 259 | 262 | 263 | 266 | 274 | 277 | 280 | 281 | 284 | 296 | 317 | 332
        | 334 | 339 | 531 | 32995 | 32996 => {
            return GetFieldResult::scalar(SHAPE_U16, to_i64(value) as u64);
        }
        // Scalar uint32_t* tags.
        254 | 256 | 257 | 278 | 322 | 323 | 32997 | 32998 => {
            return GetFieldResult::scalar(SHAPE_U32, to_i64(value) as u64);
        }
        // Scalar float* tags.
        282 | 283 | 286 | 287 => {
            return GetFieldResult::scalar(
                SHAPE_F32,
                u64::from((to_f64(value) as f32).to_bits()),
            );
        }
        _ => {}
        }
    }

    // ---- generic custom-field rules ----
    if field.pass_count {
        let c32 = field.read_count == -3;
        let mut r = GetFieldResult::none();
        r.shape = passcount_shape(field.field_type, c32);
        r.count = element_count(value) as u32;
        r.ptr = if field.field_type == TiffDataType::Ascii {
            match value {
                TagValue::Ascii(s) => alloc_ascii(handle, s),
                _ => std::ptr::null(),
            }
        } else {
            alloc_array(handle, field.field_type, value)
        };
        return r;
    }
    if !custom_override && tag == 336 {
        // DotRange's evil exception in upstream: two uint16_t*.
        let (a, b) = pair_values(value);
        let mut r = GetFieldResult::scalar(SHAPE_U16_PAIR, u64::from(a));
        r.scalar2 = u64::from(b);
        r.count = 2;
        return r;
    }
    if let TagValue::Ascii(s) = value {
        let mut r = GetFieldResult::none();
        r.shape = SHAPE_ASCII_PTR;
        r.ptr = alloc_ascii(handle, s);
        r.count = s.len() as u32;
        return r;
    }
    let variable = field.read_count == -1 || field.read_count == -3;
    if variable || element_count(value) > 1 {
        // C0 arrays (floats for WhitePoint & friends are f32**).
        let elem_type = if field.field_type == TiffDataType::Ascii {
            TiffDataType::Ascii
        } else if matches!(field.setget, TiffSetGetFieldType::C0Double) {
            TiffDataType::Double
        } else if matches!(field.setget, TiffSetGetFieldType::C0Float) {
            TiffDataType::Float
        } else if field.field_type == TiffDataType::Rational {
            TiffDataType::Float
        } else if field.field_type == TiffDataType::Srational {
            TiffDataType::Double
        } else {
            field.field_type
        };
        let mut r = GetFieldResult::none();
        r.shape = array_ptr_shape(elem_type);
        r.count = element_count(value) as u32;
        r.ptr = alloc_array(handle, elem_type, value);
        return r;
    }
    scalar_for_setget(field.setget, value)
}

/// Rust helper called by the C trampoline for TIFFGetField[Defaulted].
#[no_mangle]
pub extern "C" fn tiff_ffi_get_field(
    tif: *mut TiffHandle,
    tag: u32,
    defaulted: c_int,
    out: *mut GetFieldResult,
) {
    let _ = guard((), || {
        if out.is_null() {
            return;
        }
        // SAFETY: caller (trampoline) passes a valid out struct.
        unsafe { *out = GetFieldResult::none() };
        if tif.is_null() {
            return;
        }
        // SAFETY: live handle checked above.
        let handle = unsafe { &mut *tif };
        if tag == TAG_JPEGCOLORMODE {
            let r = GetFieldResult::scalar(
                SHAPE_I32,
                handle.jpeg_color_mode as i64 as u64,
            );
            // SAFETY: out pointer checked above.
            unsafe { *out = r };
            return;
        }
        let value_opt = if defaulted != 0 {
            handle.doc.get_field_defaulted(tag)
        } else {
            handle.doc.get_field(tag)
        };
        let value = match value_opt {
            Some(v) => v,
            None => {
                // `_TIFFFillStriles` semantics: the strile offset /
                // byte-count arrays are unified, so asking for the
                // strip arrays of a tiled image (or vice versa)
                // yields the other array rather than nothing.
                let info = handle.doc.info();
                let fallback: &[u64] = match tag {
                    273 => {
                        if info.is_tiled {
                            &info.tile_offsets
                        } else {
                            &info.strip_offsets
                        }
                    }
                    279 => {
                        if info.is_tiled {
                            &info.tile_byte_counts
                        } else {
                            &info.strip_byte_counts
                        }
                    }
                    324 => {
                        if info.is_tiled {
                            &info.tile_offsets
                        } else {
                            &info.strip_offsets
                        }
                    }
                    325 => {
                        if info.is_tiled {
                            &info.tile_byte_counts
                        } else {
                            &info.strip_byte_counts
                        }
                    }
                    _ => &[],
                };
                if fallback.is_empty() {
                    return;
                }
                TagValue::U64Slice(fallback.to_vec())
            }
        };
        let field = match lookup_field(handle, tag) {
            Some(f) => f,
            None => return,
        };
        if field.setget == TiffSetGetFieldType::Undefined
            && field.read_count == 0
            && field.write_count == 0
        {
            return;
        }
        let result = resolve(handle, tag, &field, &value);
        // SAFETY: out pointer checked above.
        unsafe { *out = result };
    });
}

/// Rust helper called by the C trampoline for the tracked
/// TIFFTAG_JPEGCOLORMODE set.
#[no_mangle]
pub extern "C" fn tiff_ffi_set_jpeg_color_mode(tif: *mut TiffHandle, value: c_int) -> c_int {
    guard(0, || {
        if tif.is_null() {
            return 0;
        }
        // SAFETY: live handle.
        unsafe {
            (*tif).jpeg_color_mode = value;
            (*tif).doc.set_jpeg_color_mode(value as i32);
        }
        1
    })
}

// Set-field argument shapes shared with crates/trampoline.c.
const SET_UNKNOWN: i32 = 0;
const SET_U8: i32 = 1;
const SET_I8: i32 = 2;
const SET_U16: i32 = 3;
const SET_I16: i32 = 4;
const SET_U32: i32 = 5;
const SET_I32: i32 = 6;
const SET_U64: i32 = 7;
const SET_I64: i32 = 8;
const SET_F32: i32 = 9;
const SET_F64: i32 = 10;
const SET_ASCII: i32 = 11;
const SET_U16_PAIR: i32 = 12;
const SET_COLORMAP: i32 = 13;
const SET_TRANSFERFUNC: i32 = 14;
const SET_C0_PTR: i32 = 15;
const SET_C16_PTR: i32 = 16;
const SET_C32_PTR: i32 = 17;

#[repr(C)]
pub struct SetFieldMeta {
    pub kind: i32,
    pub elem_type: i32,
    pub fixed_count: u32,
}

#[repr(C)]
pub struct SetFieldInput {
    pub uval: u64,
    pub ival: i64,
    pub fval: f64,
    pub count: u32,
    pub ptr1: *const c_void,
    pub ptr2: *const c_void,
    pub ptr3: *const c_void,
}

fn c_set_elem_type(field: &FieldInfo) -> TiffDataType {
    use TiffDataType as D;
    use TiffSetGetFieldType as S;
    match field.setget {
        S::C0Ascii | S::C16Ascii | S::C32Ascii | S::Ascii => D::Ascii,
        S::C0Uint8 | S::C16Uint8 | S::C32Uint8 | S::Uint8 => D::Byte,
        S::C0Sint8 | S::C16Sint8 | S::C32Sint8 | S::Sint8 => D::Sbyte,
        S::C0Uint16 | S::C16Uint16 | S::C32Uint16 | S::Uint16 => D::Short,
        S::C0Sint16 | S::C16Sint16 | S::C32Sint16 | S::Sint16 => D::Sshort,
        S::C0Uint32 | S::C16Uint32 | S::C32Uint32 | S::Uint32 => D::Long,
        S::C0Sint32 | S::C16Sint32 | S::C32Sint32 | S::Sint32 | S::Int => D::Slong,
        S::C0Uint64 | S::C16Uint64 | S::C32Uint64 | S::Uint64 => D::Long8,
        S::C0Sint64 | S::C16Sint64 | S::C32Sint64 | S::Sint64 => D::Slong8,
        S::C0Ifd8 | S::C16Ifd8 | S::C32Ifd8 | S::Ifd8 => D::Ifd8,
        S::C0Float | S::C16Float | S::C32Float | S::Float => D::Float,
        S::C0Double | S::C16Double | S::C32Double | S::Double => D::Double,
        _ => match field.field_type {
            D::Rational => D::Float,
            D::Srational => D::Double,
            other => other,
        },
    }
}

/// Inspect `TIFFVSetField` argument layout for `tag` on `tif`.
#[no_mangle]
pub extern "C" fn tiff_ffi_set_field_meta(
    tif: *mut TiffHandle,
    tag: u32,
    out: *mut SetFieldMeta,
) {
    let _ = guard((), || {
        if out.is_null() {
            return;
        }
        unsafe {
            *out = SetFieldMeta {
                kind: SET_UNKNOWN,
                elem_type: 0,
                fixed_count: 0,
            };
        }
        if tif.is_null() {
            return;
        }
        let handle = unsafe { &*tif };

        // Pseudo-tags (JPEGQUALITY, JPEGCOLORMODE, ZIPQUALITY, LERC_*, etc.).
        if tag == 65567 {
            unsafe { (*out).kind = SET_F64 };
            return;
        }
        if (65537..=65599).contains(&tag) {
            unsafe { (*out).kind = SET_I32 };
            return;
        }

        let custom_override = handle.custom_dir_fields.iter().any(|f| f.tag == tag);
        let meta = match if custom_override { u32::MAX } else { tag } {
            // ColorMap: three planes of (1 << BitsPerSample).
            320 => {
                let n = 1u32 << handle.doc.info().bits_per_sample_scalar().min(16);
                SetFieldMeta {
                    kind: SET_COLORMAP,
                    elem_type: 3,
                    fixed_count: n,
                }
            }
            // TransferFunction: 1 or 3 planes of (1 << BitsPerSample).
            301 => {
                let n = 1u32 << handle.doc.info().bits_per_sample_scalar().min(16);
                let planes = if handle.doc.info().color_channels() > 1 {
                    3
                } else {
                    1
                };
                SetFieldMeta {
                    kind: SET_TRANSFERFUNC,
                    elem_type: planes,
                    fixed_count: n,
                }
            }
            // Two-scalar uint16 pairs.
            297 | 321 | 336 | 530 => SetFieldMeta {
                kind: SET_U16_PAIR,
                elem_type: 0,
                fixed_count: 2,
            },
            // SMin/SMaxSampleValue take a scalar double.
            340 | 341 => SetFieldMeta {
                kind: SET_F64,
                elem_type: 0,
                fixed_count: 1,
            },
            _ => {
                let Some(field) = lookup_field(handle, tag) else {
                    return;
                };
                use TiffSetGetFieldType as S;
                let elem = c_set_elem_type(&field);
                if field.pass_count {
                    let c32 = field.write_count == -3
                        || matches!(
                            field.setget,
                            S::C32Ascii
                                | S::C32Uint8
                                | S::C32Sint8
                                | S::C32Uint16
                                | S::C32Sint16
                                | S::C32Uint32
                                | S::C32Sint32
                                | S::C32Uint64
                                | S::C32Sint64
                                | S::C32Float
                                | S::C32Double
                                | S::C32Ifd8
                        );
                    SetFieldMeta {
                        kind: if c32 { SET_C32_PTR } else { SET_C16_PTR },
                        elem_type: elem.to_u16() as i32,
                        fixed_count: 0,
                    }
                } else if field.field_type == TiffDataType::Ascii
                    || matches!(field.setget, S::Ascii | S::C0Ascii)
                {
                    SetFieldMeta {
                        kind: SET_ASCII,
                        elem_type: TiffDataType::Ascii.to_u16() as i32,
                        fixed_count: 1,
                    }
                } else if matches!(field.setget, S::Uint16Pair) {
                    SetFieldMeta {
                        kind: SET_U16_PAIR,
                        elem_type: 0,
                        fixed_count: 2,
                    }
                } else if matches!(
                    field.setget,
                    S::C0Uint8
                        | S::C0Sint8
                        | S::C0Uint16
                        | S::C0Sint16
                        | S::C0Uint32
                        | S::C0Sint32
                        | S::C0Uint64
                        | S::C0Sint64
                        | S::C0Float
                        | S::C0Double
                        | S::C0Ifd8
                ) || field.write_count > 1
                {
                    SetFieldMeta {
                        kind: SET_C0_PTR,
                        elem_type: elem.to_u16() as i32,
                        fixed_count: field.write_count.max(1) as u32,
                    }
                } else {
                    let kind = match field.setget {
                        S::Uint8 => SET_U8,
                        S::Sint8 => SET_I8,
                        S::Uint16 => SET_U16,
                        S::Sint16 => SET_I16,
                        S::Uint32 => SET_U32,
                        S::Sint32 | S::Int => SET_I32,
                        S::Uint64 | S::Ifd8 => SET_U64,
                        S::Sint64 => SET_I64,
                        S::Float => SET_F32,
                        S::Double => SET_F64,
                        _ => match field.field_type {
                            TiffDataType::Byte | TiffDataType::Undefined => SET_U8,
                            TiffDataType::Sbyte => SET_I8,
                            TiffDataType::Short => SET_U16,
                            TiffDataType::Sshort => SET_I16,
                            TiffDataType::Long | TiffDataType::Ifd => SET_U32,
                            TiffDataType::Slong => SET_I32,
                            TiffDataType::Long8 | TiffDataType::Ifd8 => SET_U64,
                            TiffDataType::Slong8 => SET_I64,
                            TiffDataType::Float | TiffDataType::Rational => SET_F32,
                            TiffDataType::Double | TiffDataType::Srational => SET_F64,
                            _ => SET_U32,
                        },
                    };
                    SetFieldMeta {
                        kind,
                        elem_type: elem.to_u16() as i32,
                        fixed_count: 1,
                    }
                }
            }
        };
        unsafe { *out = meta };
    });
}

fn slice_from_raw_opt<'a, T>(ptr: *const c_void, count: usize) -> &'a [T] {
    if ptr.is_null() || count == 0 {
        &[]
    } else {
        // SAFETY: C caller guarantees valid pointer to `count` elements of `T`.
        unsafe { std::slice::from_raw_parts(ptr as *const T, count) }
    }
}

fn build_tag_value_from_input(
    tag: u32,
    meta: &SetFieldMeta,
    input: &SetFieldInput,
) -> Option<TagValue> {
    match meta.kind {
        SET_U8 => Some(TagValue::U16(input.uval as u8 as u16)),
        SET_I8 => Some(TagValue::I16(input.ival as i8 as i16)),
        SET_U16 => Some(TagValue::U16(input.uval as u16)),
        SET_I16 => Some(TagValue::I16(input.ival as i16)),
        SET_U32 => Some(TagValue::U32(input.uval as u32)),
        SET_I32 => Some(TagValue::I32(input.ival as i32)),
        SET_U64 => Some(TagValue::U64(input.uval)),
        SET_I64 => Some(TagValue::I64(input.ival)),
        SET_F32 => Some(TagValue::F32(input.fval as f32)),
        SET_F64 => Some(TagValue::F64(input.fval)),
        SET_ASCII => {
            if input.ptr1.is_null() {
                None
            } else {
                let s = unsafe { std::ffi::CStr::from_ptr(input.ptr1 as *const std::ffi::c_char) };
                Some(TagValue::Ascii(s.to_string_lossy().into_owned()))
            }
        }
        SET_U16_PAIR => Some(TagValue::U16Pair(input.uval as u16, input.ival as u16)),
        SET_COLORMAP => {
            if input.ptr1.is_null() || input.ptr2.is_null() || input.ptr3.is_null() {
                return None;
            }
            let n = meta.fixed_count as usize;
            let p0 = slice_from_raw_opt::<u16>(input.ptr1, n).to_vec();
            let p1 = slice_from_raw_opt::<u16>(input.ptr2, n).to_vec();
            let p2 = slice_from_raw_opt::<u16>(input.ptr3, n).to_vec();
            Some(TagValue::ThreeU16(p0, p1, p2))
        }
        SET_TRANSFERFUNC => {
            if input.ptr1.is_null() {
                return None;
            }
            let n = meta.fixed_count as usize;
            let p0 = slice_from_raw_opt::<u16>(input.ptr1, n).to_vec();
            let (p1, p2) = if meta.elem_type > 1 {
                if input.ptr2.is_null() || input.ptr3.is_null() {
                    return None;
                }
                (
                    slice_from_raw_opt::<u16>(input.ptr2, n).to_vec(),
                    slice_from_raw_opt::<u16>(input.ptr3, n).to_vec(),
                )
            } else {
                (Vec::new(), Vec::new())
            };
            Some(TagValue::ThreeU16(p0, p1, p2))
        }
        SET_C0_PTR | SET_C16_PTR | SET_C32_PTR => {
            let n = input.count as usize;
            if n > 0 && input.ptr1.is_null() {
                return None;
            }
            let elem = TiffDataType::from_u16(meta.elem_type as u16).unwrap_or(TiffDataType::Byte);
            use TiffDataType as D;
            match elem {
                D::Ascii => {
                    if input.ptr1.is_null() {
                        None
                    } else if n > 0 {
                        let mut bytes = slice_from_raw_opt::<u8>(input.ptr1, n).to_vec();
                        if bytes.last() == Some(&0) {
                            bytes.pop();
                        }
                        Some(TagValue::Ascii(String::from_utf8_lossy(&bytes).into_owned()))
                    } else {
                        let s = unsafe {
                            std::ffi::CStr::from_ptr(input.ptr1 as *const std::ffi::c_char)
                        };
                        Some(TagValue::Ascii(s.to_string_lossy().into_owned()))
                    }
                }
                D::Byte | D::Sbyte | D::Undefined => {
                    Some(TagValue::U8Slice(slice_from_raw_opt::<u8>(input.ptr1, n).to_vec()))
                }
                D::Short => {
                    Some(TagValue::U16Slice(slice_from_raw_opt::<u16>(input.ptr1, n).to_vec()))
                }
                D::Sshort => Some(TagValue::U16Slice(
                    slice_from_raw_opt::<i16>(input.ptr1, n)
                        .iter()
                        .map(|&x| x as u16)
                        .collect(),
                )),
                D::Long | D::Ifd => {
                    Some(TagValue::U32Slice(slice_from_raw_opt::<u32>(input.ptr1, n).to_vec()))
                }
                D::Slong => Some(TagValue::U32Slice(
                    slice_from_raw_opt::<i32>(input.ptr1, n)
                        .iter()
                        .map(|&x| x as u32)
                        .collect(),
                )),
                D::Long8 | D::Ifd8 => {
                    Some(TagValue::U64Slice(slice_from_raw_opt::<u64>(input.ptr1, n).to_vec()))
                }
                D::Slong8 => Some(TagValue::U64Slice(
                    slice_from_raw_opt::<i64>(input.ptr1, n)
                        .iter()
                        .map(|&x| x as u64)
                        .collect(),
                )),
                D::Float | D::Rational => {
                    let xs = slice_from_raw_opt::<f32>(input.ptr1, n).to_vec();
                    if tag == 318 && xs.len() >= 2 {
                        Some(TagValue::F32Pair(xs[0], xs[1]))
                    } else if tag == 532 && xs.len() >= 6 {
                        Some(TagValue::F32Six([xs[0], xs[1], xs[2], xs[3], xs[4], xs[5]]))
                    } else {
                        Some(TagValue::F32Slice(xs))
                    }
                }
                D::Double | D::Srational => {
                    Some(TagValue::F64Slice(slice_from_raw_opt::<f64>(input.ptr1, n).to_vec()))
                }
                D::Any => Some(TagValue::U8Slice(slice_from_raw_opt::<u8>(input.ptr1, n).to_vec())),
            }
        }
        _ => None,
    }
}

/// Apply a parsed `TIFFVSetField` argument bundle on `tif`.
#[no_mangle]
pub extern "C" fn tiff_ffi_set_field_value(
    tif: *mut TiffHandle,
    tag: u32,
    meta: *const SetFieldMeta,
    input: *const SetFieldInput,
) -> c_int {
    guard(0, || {
        if tif.is_null() || meta.is_null() || input.is_null() {
            return 0;
        }
        let handle = unsafe { &mut *tif };
        let meta_ref = unsafe { &*meta };
        let input_ref = unsafe { &*input };
        let Some(val) = build_tag_value_from_input(tag, meta_ref, input_ref) else {
            crate::handlers::emit_error(
                tif,
                "TIFFSetField",
                &format!("tag {tag}: unknown or invalid field value"),
            );
            return 0;
        };
        if tag == 65538 {
            let mode = input_ref.ival as c_int;
            handle.jpeg_color_mode = mode;
            handle.doc.set_jpeg_color_mode(mode as i32);
            return 1;
        }
        if tag == 333 {
            if input_ref.ptr1.is_null() || input_ref.count == 0 {
                crate::handlers::emit_error(
                    tif,
                    "TIFFSetField",
                    "Invalid InkNames value; no null at given buffer end location",
                );
                return 0;
            }
            let raw = slice_from_raw_opt::<u8>(input_ref.ptr1, input_ref.count as usize);
            if raw.last() != Some(&0) {
                crate::handlers::emit_error(
                    tif,
                    "TIFFSetField",
                    &format!(
                        "Invalid InkNames value; no null at given buffer end location {}",
                        input_ref.count
                    ),
                );
                return 0;
            }
            let n_inks = raw.iter().filter(|&&b| b == 0).count().min(usize::from(u16::MAX)) as u16;
            if n_inks == 0 {
                return 0;
            }
            let _ = handle.doc.set_field(334, TagValue::U16(n_inks));
        }
        match handle.doc.set_field(tag, val) {
            Ok(()) => {
                // C TIFFTAG_MATTEING=1 implies ExtraSamples=[ASSOCALPHA] if unset.
                if tag == 32995 && input_ref.uval != 0 && !handle.doc.has_tag(338) {
                    let _ = handle.doc.set_field(338, TagValue::U16Slice(vec![1]));
                }
                1
            }
            Err(e) => {
                crate::handlers::emit_error(tif, "TIFFSetField", &format!("{e}"));
                0
            }
        }
    })
}

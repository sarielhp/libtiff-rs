//! Colour conversion (`TIFFYCbCr*`, `TIFFCIELab*`, `TIFFXYZToRGB`),
//! byte swabbing, bit reversal, allocation wrappers using the libc
//! allocator, and the checked-arithmetic helpers exported in the
//! `LIBTIFF_4.1`/`4.7.2` symbol versions. Formulas mirror upstream
//! `tif_color.c` / `tif_aux.c` / `tif_swab.c`.

use std::ffi::{c_char, c_int, c_void};

use crate::handlers;
use crate::{guard, TiffHandle};

/// `struct TIFFDisplay` (see `tiffio.h`).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct CDisplay {
    pub d_mat: [[f32; 3]; 3],
    pub d_ycr: f32,
    pub d_ycg: f32,
    pub d_ycb: f32,
    pub d_vrwr: u32,
    pub d_vrwg: u32,
    pub d_vrwb: u32,
    pub d_y0r: f32,
    pub d_y0g: f32,
    pub d_y0b: f32,
    pub d_gamma_r: f32,
    pub d_gamma_g: f32,
    pub d_gamma_b: f32,
}

/// `struct TIFFYCbCrToRGB` (see `tiffio.h`).
#[repr(C)]
pub struct CYCbCrToRGB {
    pub clamptab: *mut u8,
    pub cr_r_tab: *mut c_int,
    pub cb_b_tab: *mut c_int,
    pub cr_g_tab: *mut i32,
    pub cb_g_tab: *mut i32,
    pub y_tab: *mut i32,
}

/// `struct TIFFCIELabToRGB` (see `tiffio.h`).
#[repr(C)]
pub struct CCIELabToRGB {
    pub range: c_int,
    pub rstep: f32,
    pub gstep: f32,
    pub bstep: f32,
    pub x0: f32,
    pub y0: f32,
    pub z0: f32,
    pub display: CDisplay,
    pub yr2r: [f32; 1501],
    pub yg2g: [f32; 1501],
    pub yb2b: [f32; 1501],
}

fn code2v(c: i32, rb: f32, rw: f32, cr: f32) -> f32 {
    let denom = if rw != rb { rw - rb } else { 1.0f32 };
    ((c - rb as i32) as f32 * cr) / denom
}

fn clampw(v: f32, lo: f32, hi: f32) -> f32 {
    if v < lo {
        lo
    } else if v > hi {
        hi
    } else {
        v
    }
}

fn fix(x: f32) -> i32 {
    (f64::from(x) * 65536.0 + 0.5) as i32
}

#[no_mangle]
pub extern "C" fn TIFFYCbCrToRGBInit(
    ycbcr: *mut CYCbCrToRGB,
    luma: *mut f32,
    ref_black_white: *mut f32,
) -> c_int {
    guard(0, || {
        if ycbcr.is_null() {
            return 0;
        }
        let default_luma = [0.299f32, 0.587, 0.114];
        let default_rbw = [0.0f32, 255.0, 128.0, 255.0, 128.0, 255.0];
        let luma_ref: &[f32] = if luma.is_null() {
            &default_luma
        } else {
            // SAFETY: caller passes 3 floats by API contract.
            unsafe { std::slice::from_raw_parts(luma, 3) }
        };
        let rbw: &[f32] = if ref_black_white.is_null() {
            &default_rbw
        } else {
            // SAFETY: caller passes 6 floats by API contract.
            unsafe { std::slice::from_raw_parts(ref_black_white, 6) }
        };
        let (luma_red, luma_green, luma_blue) = (luma_ref[0], luma_ref[1], luma_ref[2]);
        // Table layout inside the caller-allocated buffer, exactly
        // as upstream lays it out after the struct.
        let base = ycbcr as *mut u8;
        let roundup = (std::mem::size_of::<CYCbCrToRGB>() + 7) & !7usize;
        let clamptab_start = unsafe { base.add(roundup) };
        // SAFETY: the caller allocated the documented buffer size.
        unsafe {
            std::ptr::write_bytes(clamptab_start, 0, 256);
        }
        let clamptab = unsafe { clamptab_start.add(256) };
        for i in 0..256 {
            // SAFETY: documented buffer.
            unsafe { *clamptab.add(i) = i as u8 };
        }
        // SAFETY: documented buffer.
        unsafe {
            std::ptr::write_bytes(clamptab.add(256), 255, 2 * 256);
        }
        let cr_r = unsafe { clamptab.add(3 * 256) } as *mut c_int;
        let cb_b = unsafe { cr_r.add(256) };
        let cr_g = unsafe { cb_b.add(256) } as *mut i32;
        let cb_g = unsafe { cr_g.add(256) };
        let y_tab = unsafe { cb_g.add(256) };
        // SAFETY: ycbcr is a live, caller-provided state struct.
        unsafe {
            let st = &mut *ycbcr;
            st.clamptab = clamptab;
            st.cr_r_tab = cr_r;
            st.cb_b_tab = cb_b;
            st.cr_g_tab = cr_g;
            st.cb_g_tab = cb_g;
            st.y_tab = y_tab;
        }
        let f1 = 2.0 - 2.0 * luma_red;
        let d1 = fix(clampw(f1, 0.0, 2.0));
        let f2 = luma_red * f1 / luma_green;
        let d2 = -fix(clampw(f2, 0.0, 2.0));
        let f3 = 2.0 - 2.0 * luma_blue;
        let d3 = fix(clampw(f3, 0.0, 2.0));
        let f4 = luma_blue * f3 / luma_green;
        let d4 = -fix(clampw(f4, 0.0, 2.0));
        for i in 0..256i32 {
            let x = i - 128;
            let cr = clampw(code2v(x, rbw[4] - 128.0, rbw[5] - 128.0, 127.0), -4096.0, 4096.0)
                as i32;
            let cb = clampw(code2v(x, rbw[2] - 128.0, rbw[3] - 128.0, 127.0), -4096.0, 4096.0)
                as i32;
            let idx = i as usize;
            // SAFETY: table pointers computed into documented buffer.
            unsafe {
                *cr_r.add(idx) = (d1 * cr + 32768) >> 16;
                *cb_b.add(idx) = (d3 * cb + 32768) >> 16;
                *cr_g.add(idx) = d2 * cr;
                *cb_g.add(idx) = d4 * cb + 32768;
                *y_tab.add(idx) = clampw(
                    code2v(x + 128, rbw[0], rbw[1], 255.0),
                    -4096.0,
                    4096.0,
                ) as i32;
            }
        }
        0
    })
}

#[no_mangle]
pub extern "C" fn TIFFYCbCrtoRGB(
    ycbcr: *mut CYCbCrToRGB,
    y: u32,
    cb: i32,
    cr: i32,
    r: *mut u32,
    g: *mut u32,
    b: *mut u32,
) {
    let _ = guard((), || {
        if ycbcr.is_null() || r.is_null() || g.is_null() || b.is_null() {
            return;
        }
        // SAFETY: caller-provided state and out-pointers.
        let st = unsafe { &*ycbcr };
        if st.y_tab.is_null()
            || st.cr_r_tab.is_null()
            || st.cb_b_tab.is_null()
            || st.cr_g_tab.is_null()
            || st.cb_g_tab.is_null()
        {
            // SAFETY: out-pointers checked above.
            unsafe {
                *r = 0;
                *g = 0;
                *b = 0;
            }
            return;
        }
        let y = y.min(255) as usize;
        let cb = cb.clamp(0, 255) as usize;
        let cr = cr.clamp(0, 255) as usize;
        let clamp255 = |v: i32| -> u32 { v.clamp(0, 255) as u32 };
        // SAFETY: tables hold 256 entries after Init.
        unsafe {
            let ri = *st.y_tab.add(y) + *st.cr_r_tab.add(cr);
            *r = clamp255(ri);
            let gi = *st.y_tab.add(y)
                + ((*st.cb_g_tab.add(cb) + *st.cr_g_tab.add(cr)) >> 16);
            *g = clamp255(gi);
            let bi = *st.y_tab.add(y) + *st.cb_b_tab.add(cb);
            *b = clamp255(bi);
        }
    });
}

#[no_mangle]
pub extern "C" fn TIFFCIELabToRGBInit(
    cielab: *mut CCIELabToRGB,
    display: *const CDisplay,
    ref_white: *mut f32,
) -> c_int {
    guard(0, || {
        if cielab.is_null() {
            return 0;
        }
        let default_display = CDisplay {
            d_mat: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            d_ycr: 255.0,
            d_ycg: 255.0,
            d_ycb: 255.0,
            d_vrwr: 255,
            d_vrwg: 255,
            d_vrwb: 255,
            d_y0r: 0.0,
            d_y0g: 0.0,
            d_y0b: 0.0,
            d_gamma_r: 1.0,
            d_gamma_g: 1.0,
            d_gamma_b: 1.0,
        };
        let disp: &CDisplay = if display.is_null() {
            &default_display
        } else {
            // SAFETY: caller-provided display struct.
            unsafe { &*display }
        };
        let default_white = [95.047f32, 100.0, 108.8827];
        let white: &[f32] = if ref_white.is_null() {
            &default_white
        } else {
            // SAFETY: caller passes 3 floats by API contract.
            unsafe { std::slice::from_raw_parts(ref_white, 3) }
        };
        // SAFETY: live caller-provided state struct.
        let st = unsafe { &mut *cielab };
        st.range = 1500;
        st.display = *disp;
        let gamma_pow = |gamma: f32, v_max: u32, table: &mut [f32; 1501]| {
            let df_gamma = if gamma == 0.0 {
                1.0
            } else {
                1.0 / f64::from(gamma)
            };
            for (i, slot) in table.iter_mut().enumerate() {
                *slot = v_max as f32
                    * ((i as f64 / 1500.0).powf(df_gamma) as f32);
            }
        };
        // Upstream uses the YCR/Y0R pair for all three steps (a
        // long-standing quirk preserved here for compatibility).
        let step = (disp.d_ycr - disp.d_y0r) / 1500.0;
        st.rstep = step;
        gamma_pow(disp.d_gamma_r, disp.d_vrwr, &mut st.yr2r);
        st.gstep = step;
        gamma_pow(disp.d_gamma_g, disp.d_vrwg, &mut st.yg2g);
        st.bstep = step;
        gamma_pow(disp.d_gamma_b, disp.d_vrwb, &mut st.yb2b);
        st.x0 = white[0];
        st.y0 = white[1];
        st.z0 = white[2];
        0
    })
}

#[no_mangle]
pub extern "C" fn TIFFCIELabToXYZ(
    cielab: *mut CCIELabToRGB,
    l: u32,
    a: i32,
    b: i32,
    x: *mut f32,
    y: *mut f32,
    z: *mut f32,
) {
    let _ = guard((), || {
        if cielab.is_null() || x.is_null() || y.is_null() || z.is_null() {
            return;
        }
        // SAFETY: caller-provided state and out-pointers.
        let st = unsafe { &*cielab };
        let l16 = l.saturating_mul(257);
        let a16 = a.saturating_mul(256);
        let b16 = b.saturating_mul(256);
        let lum = l16 as f32 * 100.0f32 / 65535.0f32;
        let (yy, cby) = if lum < 8.856f32 {
            let yy = (lum * st.y0) / 903.292f32;
            let cby = 7.787f32 * (yy / st.y0) + 16.0f32 / 116.0f32;
            (yy, cby)
        } else {
            let cby = (lum + 16.0f32) / 116.0f32;
            (st.y0 * cby * cby * cby, cby)
        };
        let tmp_x = a16 as f32 / 256.0f32 / 500.0f32 + cby;
        let xx = if tmp_x < 0.2069f32 {
            st.x0 * (tmp_x - 0.13793f32) / 7.787f32
        } else {
            st.x0 * tmp_x * tmp_x * tmp_x
        };
        let tmp_z = cby - b16 as f32 / 256.0f32 / 200.0f32;
        let zz = if tmp_z < 0.2069f32 {
            st.z0 * (tmp_z - 0.13793f32) / 7.787f32
        } else {
            st.z0 * tmp_z * tmp_z * tmp_z
        };
        // SAFETY: out-pointers checked above.
        unsafe {
            *x = xx;
            *y = yy;
            *z = zz;
        }
    });
}

fn rint_ul(v: f32) -> u32 {
    if v > 0.0 {
        (v + 0.5f32) as u32
    } else if v < 0.0 {
        // C's (uint32_t) cast of a negative float is out of range;
        // table values are non-negative in practice, and the
        // mirrored table lookup can only produce >= 0 here.
        0
    } else {
        0
    }
}

#[no_mangle]
pub extern "C" fn TIFFXYZToRGB(
    cielab: *mut CCIELabToRGB,
    x: f32,
    y: f32,
    z: f32,
    r: *mut u32,
    g: *mut u32,
    b: *mut u32,
) {
    let _ = guard((), || {
        if cielab.is_null() || r.is_null() || g.is_null() || b.is_null() {
            return;
        }
        // SAFETY: caller-provided state and out-pointers.
        let st = unsafe { &*cielab };
        let m = &st.display.d_mat;
        let yr = (m[0][0] * x + m[0][1] * y + m[0][2] * z)
            .max(st.display.d_y0r)
            .min(st.display.d_ycr);
        let yg = (m[1][0] * x + m[1][1] * y + m[1][2] * z)
            .max(st.display.d_y0g)
            .min(st.display.d_ycg);
        let yb = (m[2][0] * x + m[2][1] * y + m[2][2] * z)
            .max(st.display.d_y0b)
            .min(st.display.d_ycb);
        let idx = |v: f32, y0: f32, step: f32| -> usize {
            if step == 0.0 {
                return 0;
            }
            let f = (v - y0) / step;
            if !(f > 0.0) {
                0
            } else if f >= 1500.0 {
                1500
            } else {
                f as usize
            }
        };
        let ir = idx(yr, st.display.d_y0r, st.rstep);
        let ig = idx(yg, st.display.d_y0g, st.gstep);
        let ib = idx(yb, st.display.d_y0b, st.bstep);
        // SAFETY: out-pointers checked above.
        unsafe {
            *r = rint_ul(st.yr2r[ir]).min(st.display.d_vrwr);
            *g = rint_ul(st.yg2g[ig]).min(st.display.d_vrwg);
            *b = rint_ul(st.yb2b[ib]).min(st.display.d_vrwb);
        }
    });
}

// ---------------------------------------------------------------------
// Swab / bit reversal.
// ---------------------------------------------------------------------

#[no_mangle]
pub extern "C" fn TIFFSwabShort(p: *mut u16) {
    let _ = guard((), || {
        if !p.is_null() {
            // SAFETY: caller passes a valid u16.
            unsafe { *p = (*p).swap_bytes() };
        }
    });
}

#[no_mangle]
pub extern "C" fn TIFFSwabLong(p: *mut u32) {
    let _ = guard((), || {
        if !p.is_null() {
            // SAFETY: caller passes a valid u32.
            unsafe { *p = (*p).swap_bytes() };
        }
    });
}

#[no_mangle]
pub extern "C" fn TIFFSwabLong8(p: *mut u64) {
    let _ = guard((), || {
        if !p.is_null() {
            // SAFETY: caller passes a valid u64.
            unsafe { *p = (*p).swap_bytes() };
        }
    });
}

#[no_mangle]
pub extern "C" fn TIFFSwabFloat(p: *mut f32) {
    let _ = guard((), || {
        if !p.is_null() {
            // SAFETY: caller passes a valid f32.
            unsafe { *p = f32::from_bits((*p).to_bits().swap_bytes()) };
        }
    });
}

#[no_mangle]
pub extern "C" fn TIFFSwabDouble(p: *mut f64) {
    let _ = guard((), || {
        if !p.is_null() {
            // SAFETY: caller passes a valid f64.
            unsafe { *p = f64::from_bits((*p).to_bits().swap_bytes()) };
        }
    });
}

fn swab_array<T: Copy>(p: *mut T, n: i64, swap: impl Fn(T) -> T) {
    let _ = guard((), || {
        if p.is_null() || n <= 0 {
            return;
        }
        let Ok(cnt) = usize::try_from(n) else {
            return;
        };
        if cnt
            .checked_mul(std::mem::size_of::<T>())
            .is_none_or(|bytes| bytes > isize::MAX as usize)
        {
            return;
        }
        // SAFETY: caller passes `cnt` elements and byte length fits within `isize::MAX`.
        let slice = unsafe { std::slice::from_raw_parts_mut(p, cnt) };
        for slot in slice.iter_mut() {
            *slot = swap(*slot);
        }
    });
}

#[no_mangle]
pub extern "C" fn TIFFSwabArrayOfShort(p: *mut u16, n: i64) {
    swab_array(p, n, |v| v.swap_bytes());
}

#[no_mangle]
pub extern "C" fn TIFFSwabArrayOfLong(p: *mut u32, n: i64) {
    swab_array(p, n, |v| v.swap_bytes());
}

#[no_mangle]
pub extern "C" fn TIFFSwabArrayOfLong8(p: *mut u64, n: i64) {
    swab_array(p, n, |v| v.swap_bytes());
}

#[no_mangle]
pub extern "C" fn TIFFSwabArrayOfFloat(p: *mut f32, n: i64) {
    swab_array(p, n, |v| f32::from_bits(v.to_bits().swap_bytes()));
}

#[no_mangle]
pub extern "C" fn TIFFSwabArrayOfDouble(p: *mut f64, n: i64) {
    swab_array(p, n, |v| f64::from_bits(v.to_bits().swap_bytes()));
}

#[no_mangle]
pub extern "C" fn TIFFSwabArrayOfTriples(p: *mut u8, n: i64) {
    let _ = guard((), || {
        if p.is_null() || n <= 0 {
            return;
        }
        let Some(total_bytes) = usize::try_from(n).ok().and_then(|c| c.checked_mul(3)) else {
            return;
        };
        if total_bytes > isize::MAX as usize {
            return;
        }
        // SAFETY: caller passes n triples (`total_bytes <= isize::MAX`).
        let slice = unsafe { std::slice::from_raw_parts_mut(p, total_bytes) };
        for triple in slice.chunks_exact_mut(3) {
            triple.swap(0, 2);
        }
    });
}

const REV_TABLE: [u8; 256] = build_rev_table();
const NOREV_TABLE: [u8; 256] = {
    let mut t = [0u8; 256];
    let mut i = 0usize;
    while i < 256 {
        t[i] = i as u8;
        i += 1;
    }
    t
};

const fn build_rev_table() -> [u8; 256] {
    let mut t = [0u8; 256];
    let mut i = 0usize;
    while i < 256 {
        let mut v = i as u8;
        let mut r: u8 = 0;
        let mut k = 0;
        while k < 8 {
            r = (r << 1) | (v & 1);
            v >>= 1;
            k += 1;
        }
        t[i] = r;
        i += 1;
    }
    t
}

#[no_mangle]
pub extern "C" fn TIFFGetBitRevTable(reversed: c_int) -> *const u8 {
    guard(std::ptr::null(), || {
        if reversed != 0 {
            REV_TABLE.as_ptr()
        } else {
            NOREV_TABLE.as_ptr()
        }
    })
}

#[no_mangle]
pub extern "C" fn TIFFReverseBits(p: *mut u8, n: i64) {
    let _ = guard((), || {
        if p.is_null() || n <= 0 {
            return;
        }
        // SAFETY: caller passes n bytes.
        let slice = unsafe { std::slice::from_raw_parts_mut(p, n as usize) };
        for b in slice.iter_mut() {
            *b = REV_TABLE[*b as usize];
        }
    });
}

// ---------------------------------------------------------------------
// Allocation wrappers (libc allocator, so _TIFFfree/malloc are
// inter-compatible with client and arena allocations).
// ---------------------------------------------------------------------

#[no_mangle]
pub extern "C" fn _TIFFcalloc(nmemb: i64, size: i64) -> *mut c_void {
    guard(std::ptr::null_mut(), || {
        if nmemb < 0 || size < 0 {
            return std::ptr::null_mut();
        }
        // SAFETY: libc calloc.
        unsafe { libc::calloc(nmemb as usize, size as usize) }
    })
}

#[no_mangle]
pub extern "C" fn _TIFFfree(p: *mut c_void) {
    let _ = guard((), || {
        if !p.is_null() {
            // SAFETY: p is null or a prior libc allocation.
            unsafe { libc::free(p) };
        }
    });
}

#[no_mangle]
pub extern "C" fn _TIFFmemset(p: *mut c_void, value: c_int, count: i64) {
    let _ = guard((), || {
        if !p.is_null() && count > 0 {
            // SAFETY: caller-provided buffer of count bytes.
            unsafe { libc::memset(p, value, count as usize) };
        }
    });
}

#[no_mangle]
pub extern "C" fn _TIFFmemcpy(dst: *mut c_void, src: *const c_void, count: i64) {
    let _ = guard((), || {
        if !dst.is_null() && !src.is_null() && count > 0 {
            // SAFETY: caller-provided buffers of count bytes.
            unsafe { libc::memcpy(dst, src, count as usize) };
        }
    });
}

#[no_mangle]
pub extern "C" fn _TIFFmemcmp(a: *const c_void, b: *const c_void, count: i64) -> c_int {
    guard(0, || {
        if count <= 0 {
            return 0;
        }
        if a.is_null() || b.is_null() {
            return -1;
        }
        // SAFETY: caller-provided buffers of count bytes.
        unsafe { libc::memcmp(a, b, count as usize) }
    })
}

// ---------------------------------------------------------------------
// Checked arithmetic helpers.
// ---------------------------------------------------------------------

pub(crate) fn where_str(where_: *const c_char) -> String {
    if where_.is_null() {
        "(null)".to_string()
    } else {
        crate::cstr_string(where_).unwrap_or_default()
    }
}

pub(crate) fn overflow_error(tif: *mut TiffHandle, where_: *const c_char, kind: &str) {
    let w = where_str(where_);
    handlers::emit_error(tif, &w, &format!("{kind} in {w}"));
}

#[no_mangle]
pub extern "C" fn _TIFFMultiply32(
    tif: *mut TiffHandle,
    first: u32,
    second: u32,
    where_: *const c_char,
) -> u32 {
    guard(0, || match first.checked_mul(second) {
        Some(v) => v,
        None => {
            overflow_error(tif, where_, "Integer overflow");
            0
        }
    })
}

#[no_mangle]
pub extern "C" fn _TIFFMultiply64(
    tif: *mut TiffHandle,
    first: u64,
    second: u64,
    where_: *const c_char,
) -> u64 {
    guard(0, || match first.checked_mul(second) {
        Some(v) => v,
        None => {
            overflow_error(tif, where_, "Integer overflow");
            0
        }
    })
}

#[no_mangle]
pub extern "C" fn _TIFFAdd64(
    tif: *mut TiffHandle,
    first: u64,
    second: u64,
    where_: *const c_char,
) -> u64 {
    guard(0, || match first.checked_add(second) {
        Some(v) => v,
        None => {
            if !tif.is_null() && !where_.is_null() {
                overflow_error(tif, where_, "Integer overflow");
            }
            0
        }
    })
}

pub(crate) const TMSIZE_MAX: i64 = i64::MAX / 2;

#[no_mangle]
pub extern "C" fn _TIFFAddSSize(
    tif: *mut TiffHandle,
    first: i64,
    second: i64,
    where_: *const c_char,
) -> i64 {
    guard(0, || {
        if first < 0 || second < 0 {
            if !tif.is_null() && !where_.is_null() {
                let w = where_str(where_);
                handlers::emit_error(
                    tif,
                    &w,
                    &format!("Invalid argument to _TIFFAddSSize() in {w}"),
                );
            }
            return 0;
        }
        match first.checked_add(second) {
            Some(v) if v <= TMSIZE_MAX => v,
            _ => {
                if !tif.is_null() && !where_.is_null() {
                    overflow_error(tif, where_, "Integer overflow");
                }
                0
            }
        }
    })
}

#[no_mangle]
pub extern "C" fn _TIFFCastUInt64ToSSize(
    tif: *mut TiffHandle,
    val: u64,
    module: *const c_char,
) -> i64 {
    guard(0, || {
        if val > TMSIZE_MAX as u64 {
            if !tif.is_null() && !module.is_null() {
                let m = where_str(module);
                handlers::emit_error(tif, &m, "Integer overflow");
            }
            return 0;
        }
        val as i64
    })
}

#[no_mangle]
pub extern "C" fn _TIFFCastUInt64ToUInt32(
    tif: *mut TiffHandle,
    val: u64,
    module: *const c_char,
) -> u32 {
    guard(0, || {
        if val > u32::MAX as u64 {
            if !tif.is_null() && !module.is_null() {
                let m = where_str(module);
                handlers::emit_error(tif, &m, "Integer overflow");
            }
            return 0;
        }
        val as u32
    })
}

#[no_mangle]
pub extern "C" fn _TIFFComputeRowSize64(
    tif: *mut TiffHandle,
    width: u32,
    spp: u16,
    bps: u16,
    where_: *const c_char,
) -> u64 {
    guard(0, || {
        let samples = match (width as u64).checked_mul(spp as u64) {
            Some(v) => v,
            None => {
                overflow_error(tif, where_, "Integer overflow");
                return 0;
            }
        };
        if samples == 0 {
            return 0;
        }
        let bits = match samples.checked_mul(bps as u64) {
            Some(v) => v,
            None => {
                overflow_error(tif, where_, "Integer overflow");
                return 0;
            }
        };
        if bits == 0 {
            return 0;
        }
        bits.div_ceil(8)
    })
}

#[no_mangle]
pub extern "C" fn _TIFFComputeRowOffset(
    tif: *mut TiffHandle,
    rowstride: i64,
    row: u32,
    where_: *const c_char,
) -> i64 {
    guard(0, || {
        if row == 0 {
            return 0;
        }
        unsafe { crate::_TIFFMultiplySSize(tif, rowstride, row as i64, where_) }
    })
}

#[no_mangle]
pub extern "C" fn _TIFFComputeBitOffset(
    tif: *mut TiffHandle,
    col: u32,
    spp: u16,
    bps: u16,
    where_: *const c_char,
) -> u64 {
    guard(0, || {
        let samples = match (col as u64).checked_mul(spp as u64) {
            Some(v) => v,
            None => {
                overflow_error(tif, where_, "Integer overflow");
                return 0;
            }
        };
        if samples == 0 && col != 0 {
            return 0;
        }
        match samples.checked_mul(bps as u64) {
            Some(v) => v,
            None => {
                overflow_error(tif, where_, "Integer overflow");
                0
            }
        }
    })
}

#[no_mangle]
pub extern "C" fn _TIFFClampDoubleToUInt32(v: f64) -> u32 {
    guard(0, || {
        if v <= 0.0 {
            0
        } else if v.is_nan() || v >= u32::MAX as f64 {
            u32::MAX
        } else {
            v as u32
        }
    })
}

#[no_mangle]
pub extern "C" fn _TIFFCheckMalloc(
    tif: *mut TiffHandle,
    nmemb: i64,
    elem_size: i64,
    what: *const c_char,
) -> *mut c_void {
    guard(std::ptr::null_mut(), || {
        let total = unsafe { crate::_TIFFMultiplySSize(tif, nmemb, elem_size, std::ptr::null()) };
        if total == 0 {
            return std::ptr::null_mut();
        }
        let p = crate::_TIFFmalloc(total);
        if p.is_null() {
            let w = where_str(what);
            handlers::emit_error(
                tif,
                &w,
                &format!(
                    "Failed to allocate memory for {w} ({nmemb} elements of {elem_size} bytes each)"
                ),
            );
        }
        p
    })
}

#[no_mangle]
pub extern "C" fn _TIFFCheckRealloc(
    tif: *mut TiffHandle,
    buffer: *mut c_void,
    nmemb: i64,
    elem_size: i64,
    what: *const c_char,
) -> *mut c_void {
    guard(std::ptr::null_mut(), || {
        let total = unsafe { crate::_TIFFMultiplySSize(tif, nmemb, elem_size, std::ptr::null()) };
        if total == 0 {
            return std::ptr::null_mut();
        }
        let p = crate::_TIFFrealloc(buffer, total);
        if p.is_null() {
            let w = where_str(what);
            handlers::emit_error(
                tif,
                &w,
                &format!(
                    "Failed to allocate memory for {w} ({nmemb} elements of {elem_size} bytes each)"
                ),
            );
        }
        p
    })
}

// Symbol versions for the entry points defined in this module,
// matching libtiff.map. `.symver` must live in the defining
// object file, hence these directives sit beside their
// definitions rather than in the version script alone:
// rustc's own generated anonymous version script would
// otherwise claim the Rust-defined symbols unversioned
// under rust-lld ("attempt to reassign symbol ...").
core::arch::global_asm!(".symver TIFFYCbCrToRGBInit,TIFFYCbCrToRGBInit@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFYCbCrtoRGB,TIFFYCbCrtoRGB@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFCIELabToRGBInit,TIFFCIELabToRGBInit@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFCIELabToXYZ,TIFFCIELabToXYZ@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFXYZToRGB,TIFFXYZToRGB@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFSwabShort,TIFFSwabShort@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFSwabLong,TIFFSwabLong@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFSwabLong8,TIFFSwabLong8@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFSwabFloat,TIFFSwabFloat@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFSwabDouble,TIFFSwabDouble@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFSwabArrayOfShort,TIFFSwabArrayOfShort@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFSwabArrayOfLong,TIFFSwabArrayOfLong@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFSwabArrayOfLong8,TIFFSwabArrayOfLong8@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFSwabArrayOfFloat,TIFFSwabArrayOfFloat@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFSwabArrayOfDouble,TIFFSwabArrayOfDouble@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFSwabArrayOfTriples,TIFFSwabArrayOfTriples@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFGetBitRevTable,TIFFGetBitRevTable@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFReverseBits,TIFFReverseBits@@LIBTIFF_4.0");
core::arch::global_asm!(".symver _TIFFfree,_TIFFfree@@LIBTIFF_4.0");
core::arch::global_asm!(".symver _TIFFmemset,_TIFFmemset@@LIBTIFF_4.0");
core::arch::global_asm!(".symver _TIFFmemcpy,_TIFFmemcpy@@LIBTIFF_4.0");
core::arch::global_asm!(".symver _TIFFmemcmp,_TIFFmemcmp@@LIBTIFF_4.0");
core::arch::global_asm!(".symver _TIFFMultiply32,_TIFFMultiply32@@LIBTIFF_4.1");
core::arch::global_asm!(".symver _TIFFMultiply64,_TIFFMultiply64@@LIBTIFF_4.1");
core::arch::global_asm!(".symver _TIFFAdd64,_TIFFAdd64@@LIBTIFF_4.7.2");
core::arch::global_asm!(".symver _TIFFAddSSize,_TIFFAddSSize@@LIBTIFF_4.7.2");
core::arch::global_asm!(".symver _TIFFCastUInt64ToSSize,_TIFFCastUInt64ToSSize@@LIBTIFF_4.7.2");
core::arch::global_asm!(".symver _TIFFCastUInt64ToUInt32,_TIFFCastUInt64ToUInt32@@LIBTIFF_4.7.2");
core::arch::global_asm!(".symver _TIFFComputeRowSize64,_TIFFComputeRowSize64@@LIBTIFF_4.7.2");
core::arch::global_asm!(".symver _TIFFComputeRowOffset,_TIFFComputeRowOffset@@LIBTIFF_4.7.2");
core::arch::global_asm!(".symver _TIFFComputeBitOffset,_TIFFComputeBitOffset@@LIBTIFF_4.7.2");
core::arch::global_asm!(".symver _TIFFClampDoubleToUInt32,_TIFFClampDoubleToUInt32@@LIBTIFF_4.5");
core::arch::global_asm!(".symver _TIFFCheckMalloc,_TIFFCheckMalloc@@LIBTIFF_4.1");
core::arch::global_asm!(".symver _TIFFCheckRealloc,_TIFFCheckRealloc@@LIBTIFF_4.1");

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ycbcr_and_cielab_color_conversion_roundtrips() {
        let roundup = (std::mem::size_of::<CYCbCrToRGB>() + 7) & !7usize;
        let bytes = roundup + 1024 + 5 * 256 * std::mem::size_of::<i32>();
        let mut backing = vec![0u8; bytes + 16];
        let ptr = backing.as_mut_ptr() as *mut CYCbCrToRGB;
        assert_eq!(TIFFYCbCrToRGBInit(ptr, std::ptr::null_mut(), std::ptr::null_mut()), 0);
        let (mut r, mut g, mut b) = (0u32, 0u32, 0u32);
        TIFFYCbCrtoRGB(ptr, 235, 128, 128, &mut r, &mut g, &mut b);
        assert!((230..=240).contains(&r));
        assert!((230..=240).contains(&g));
        assert!((230..=240).contains(&b));
        TIFFYCbCrtoRGB(ptr, 0, 128, 128, &mut r, &mut g, &mut b);
        assert_eq!((r, g, b), (0, 0, 0));

        let mut cielab = std::mem::MaybeUninit::<CCIELabToRGB>::zeroed();
        assert_eq!(
            TIFFCIELabToRGBInit(cielab.as_mut_ptr(), std::ptr::null(), std::ptr::null_mut()),
            0
        );
        let (mut x, mut y, mut z) = (0.0f32, 0.0f32, 0.0f32);
        TIFFCIELabToXYZ(cielab.as_mut_ptr(), 255, 0, 0, &mut x, &mut y, &mut z);
        assert!(y > 90.0 && x > 90.0 && z > 100.0);
        TIFFXYZToRGB(cielab.as_mut_ptr(), x, y, z, &mut r, &mut g, &mut b);
        assert!((90..=105).contains(&r) && (95..=105).contains(&g) && (105..=115).contains(&b));
        TIFFCIELabToXYZ(cielab.as_mut_ptr(), 1, -100, 100, &mut x, &mut y, &mut z);
        assert!(y < 2.0);
        TIFFXYZToRGB(cielab.as_mut_ptr(), 300.0, 300.0, 300.0, &mut r, &mut g, &mut b);
        assert_eq!((r, g, b), (255, 255, 255));
    }

    #[test]
    fn swab_bitrev_alloc_and_checked_math_helpers() {
        let mut s = 0x1234u16;
        TIFFSwabShort(&mut s);
        assert_eq!(s, 0x3412);
        let mut l = 0x1234_5678u32;
        TIFFSwabLong(&mut l);
        assert_eq!(l, 0x7856_3412);
        let mut l8 = 0x0102_0304_0506_0708u64;
        TIFFSwabLong8(&mut l8);
        assert_eq!(l8, 0x0807_0605_0403_0201);
        let mut fl = 1.5f32;
        TIFFSwabFloat(&mut fl);
        TIFFSwabFloat(&mut fl);
        assert_eq!(fl, 1.5f32);
        let mut db = -2.25f64;
        TIFFSwabDouble(&mut db);
        TIFFSwabDouble(&mut db);
        assert_eq!(db, -2.25f64);

        let mut shorts = [0x0102u16, 0x0304];
        TIFFSwabArrayOfShort(shorts.as_mut_ptr(), 2);
        assert_eq!(shorts, [0x0201, 0x0403]);
        let mut longs = [0x0102_0304u32, 0x0506_0708];
        TIFFSwabArrayOfLong(longs.as_mut_ptr(), 2);
        assert_eq!(longs, [0x0403_0201, 0x0807_0605]);
        let mut triples = [1u8, 2, 3, 4, 5, 6];
        TIFFSwabArrayOfTriples(triples.as_mut_ptr(), 2);
        assert_eq!(triples, [3, 2, 1, 6, 5, 4]);

        let rev = TIFFGetBitRevTable(1);
        let id = TIFFGetBitRevTable(0);
        // SAFETY: both tables are static 256-byte LUTs.
        unsafe {
            assert_eq!(*rev.add(0b1011_0000), 0b0000_1101);
            assert_eq!(*id.add(0xAB), 0xAB);
        }
        let mut bits = [0b1000_0000u8, 0b1111_0000];
        TIFFReverseBits(bits.as_mut_ptr(), 2);
        assert_eq!(bits, [0b0000_0001, 0b0000_1111]);

        let buf = _TIFFCheckMalloc(std::ptr::null_mut(), 4, 8, std::ptr::null());
        assert!(!buf.is_null());
        _TIFFmemset(buf, 0x2A, 32);
        let buf2 = _TIFFcalloc(4, 8);
        assert!(!buf2.is_null());
        assert_ne!(_TIFFmemcmp(buf, buf2, 32), 0);
        _TIFFmemcpy(buf2, buf, 32);
        assert_eq!(_TIFFmemcmp(buf, buf2, 32), 0);
        let grown = _TIFFCheckRealloc(std::ptr::null_mut(), buf, 8, 8, std::ptr::null());
        assert!(!grown.is_null());
        _TIFFfree(grown);
        _TIFFfree(buf2);

        assert_eq!(_TIFFAdd64(std::ptr::null_mut(), 10, 20, std::ptr::null()), 30);
        assert_eq!(_TIFFAdd64(std::ptr::null_mut(), u64::MAX, 1, std::ptr::null()), 0);
        assert_eq!(_TIFFAddSSize(std::ptr::null_mut(), -1, 5, std::ptr::null()), 0);
        assert_eq!(_TIFFCastUInt64ToSSize(std::ptr::null_mut(), u64::MAX, std::ptr::null()), 0);
        assert_eq!(_TIFFCastUInt64ToUInt32(std::ptr::null_mut(), u64::MAX, std::ptr::null()), 0);
        assert_eq!(_TIFFComputeRowSize64(std::ptr::null_mut(), 17, 1, 1, std::ptr::null()), 3);
        assert_eq!(_TIFFComputeRowOffset(std::ptr::null_mut(), 64, 5, std::ptr::null()), 320);
        assert_eq!(_TIFFComputeBitOffset(std::ptr::null_mut(), 5, 3, 8, std::ptr::null()), 120);
        assert_eq!(_TIFFClampDoubleToUInt32(f64::NAN), u32::MAX);
        assert_eq!(_TIFFClampDoubleToUInt32(-5.0), 0);
        assert_eq!(_TIFFClampDoubleToUInt32(1e20), u32::MAX);
        assert_eq!(_TIFFClampDoubleToUInt32(42.7), 42);
    }
}

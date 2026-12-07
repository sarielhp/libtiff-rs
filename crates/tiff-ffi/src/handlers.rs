//! Error/warning handler registries bridging Rust and the C trampoline.
//!
//! libtiff has three handler flavours:
//! * plain `TIFFErrorHandler(module, fmt, ap)` (global),
//! * `TIFFErrorHandlerExt(handle, module, fmt, ap)` (global), and
//! * `TIFFErrorHandlerExtR(tif, user_data, module, fmt, ap)` (per-TIFF,
//!   supplied through `TIFFOpenOptions`).
//!
//! The plain handlers are initialised to the trampoline's default
//! stderr handlers (matching upstream, where the plain slot starts out
//! holding the default handler, so `TIFFSetErrorHandler` returns a
//! non-null previous value). Rust-side diagnostics with an already
//! formatted message go through `emit_*`, which calls the C helpers
//! `tiff_ffi_invoke_extr_raw` (one `"%s"` va_list in C) for the ExtR
//! part and `tiff_ffi_invoke_handler` for the plain + Ext parts.

use std::ffi::{c_char, c_int, c_void};
use std::sync::{Mutex, Once};

use crate::guard;

pub(crate) type PlainHandler = Option<
    unsafe extern "C" fn(*const c_char, *const c_char, *mut c_void),
>;
pub(crate) type ExtHandler = Option<
    unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char, *mut c_void),
>;
pub(crate) type ExtRHandler = Option<
    unsafe extern "C" fn(
        *mut crate::TiffHandle,
        *mut c_void,
        *const c_char,
        *const c_char,
        *mut c_void,
    ) -> c_int,
>;

extern "C" {
    fn tiff_ffi_default_error_handler(
        module: *const c_char,
        fmt: *const c_char,
        ap: *mut c_void,
    );
    fn tiff_ffi_default_warning_handler(
        module: *const c_char,
        fmt: *const c_char,
        ap: *mut c_void,
    );
    fn tiff_ffi_invoke_handler(
        tif: *mut crate::TiffHandle,
        is_error: c_int,
        module: *const c_char,
        message: *const c_char,
    ) -> c_int;
    fn tiff_ffi_invoke_extr_raw(
        handler: *mut c_void,
        user_data: *mut c_void,
        tif: *mut crate::TiffHandle,
        module: *const c_char,
        message: *const c_char,
    ) -> c_int;
}

fn default_error_handler_addr() -> usize {
    tiff_ffi_default_error_handler as *const std::ffi::c_void as usize
}

fn default_warning_handler_addr() -> usize {
    tiff_ffi_default_warning_handler as *const std::ffi::c_void as usize
}

#[derive(Clone, Copy)]
struct GlobalHandlers {
    error_plain: usize,
    error_ext: usize,
    warning_plain: usize,
    warning_ext: usize,
}

static GLOBAL_HANDLERS: Mutex<GlobalHandlers> = Mutex::new(GlobalHandlers {
    error_plain: 0,
    error_ext: 0,
    warning_plain: 0,
    warning_ext: 0,
});

static HANDLERS_INIT: Once = Once::new();

fn ensure_initialised() {
    HANDLERS_INIT.call_once(|| {
        let mut g = GLOBAL_HANDLERS.lock().unwrap_or_else(|e| e.into_inner());
        if g.error_plain == 0 {
            g.error_plain = default_error_handler_addr();
        }
        if g.warning_plain == 0 {
            g.warning_plain = default_warning_handler_addr();
        }
    });
}

fn plain_as_handler(addr: usize) -> PlainHandler {
    if addr == 0 {
        None
    } else {
        Some(unsafe {
            std::mem::transmute::<usize, unsafe extern "C" fn(*const c_char, *const c_char, *mut c_void)>(
                addr,
            )
        })
    }
}

fn ext_as_handler(addr: usize) -> ExtHandler {
    if addr == 0 {
        None
    } else {
        Some(unsafe {
            std::mem::transmute::<
                usize,
                unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char, *mut c_void),
            >(addr)
        })
    }
}

fn handler_addr_plain(h: PlainHandler) -> usize {
    match h {
        None => 0,
        Some(f) => f as *const std::ffi::c_void as usize,
    }
}

fn handler_addr_ext(h: ExtHandler) -> usize {
    match h {
        None => 0,
        Some(f) => f as *const std::ffi::c_void as usize,
    }
}

/// C trampoline accessor: current plain handler address (0 = none).
#[no_mangle]
pub extern "C" fn tiff_ffi_handler_plain(is_error: c_int) -> *mut c_void {
    guard(std::ptr::null_mut::<c_void>(), || {
        ensure_initialised();
        let g = GLOBAL_HANDLERS.lock().unwrap_or_else(|e| e.into_inner());
        let addr = if is_error != 0 {
            g.error_plain
        } else {
            g.warning_plain
        };
        addr as *mut c_void
    })
}

/// C trampoline accessor: current Ext handler address (0 = none).
#[no_mangle]
pub extern "C" fn tiff_ffi_handler_ext(is_error: c_int) -> *mut c_void {
    guard(std::ptr::null_mut::<c_void>(), || {
        ensure_initialised();
        let g = GLOBAL_HANDLERS.lock().unwrap_or_else(|e| e.into_inner());
        let addr = if is_error != 0 {
            g.error_ext
        } else {
            g.warning_ext
        };
        addr as *mut c_void
    })
}

/// C trampoline accessor: per-TIFF ExtR handler for `tif`, writing the
/// registered user-data pointer through `user_data` when non-null.
#[no_mangle]
pub extern "C" fn tiff_ffi_handler_extr(
    tif: *mut crate::TiffHandle,
    is_error: c_int,
    user_data: *mut *mut c_void,
) -> *mut c_void {
    guard(std::ptr::null_mut::<c_void>(), || {
        if tif.is_null() {
            return std::ptr::null_mut();
        }
        // SAFETY: `tif` is a live handle owned by the caller.
        let handle = unsafe { &*tif };
        let entry = if is_error != 0 {
            handle.extr_error
        } else {
            handle.extr_warning
        };
        match entry {
            Some((handler, data)) => {
                if !user_data.is_null() {
                    // SAFETY: caller passes a valid out-pointer.
                    unsafe { *user_data = data as *mut c_void };
                }
                handler as *mut c_void
            }
            None => std::ptr::null_mut(),
        }
    })
}

fn emit(
    tif: *mut crate::TiffHandle,
    extr: Option<(usize, usize)>,
    is_error: bool,
    module: &str,
    message: &str,
) {
    let module_c = std::ffi::CString::new(module).unwrap_or_default();
    let message_c = match std::ffi::CString::new(message) {
        Ok(c) => c,
        Err(_) => std::ffi::CString::new(
            String::from_utf8_lossy(message.as_bytes()).into_owned(),
        )
        .unwrap_or_default(),
    };
    if let Some((handler, data)) = extr {
        if handler != 0 {
            // SAFETY: handler/user_data come from this handle's
            // registration (OpenOptions) and are C function pointers.
            let handled = unsafe {
                tiff_ffi_invoke_extr_raw(
                    handler as *mut c_void,
                    data as *mut c_void,
                    tif,
                    module_c.as_ptr(),
                    message_c.as_ptr(),
                )
            };
            if handled != 0 {
                return;
            }
        }
    }
    // SAFETY: plain/Ext handlers are C functions taking va_list; the
    // trampoline builds a proper "%s" va_list for them.
    unsafe {
        tiff_ffi_invoke_handler(
            tif,
            if is_error { 1 } else { 0 },
            module_c.as_ptr(),
            message_c.as_ptr(),
        );
    }
}

/// Emit an error diagnostic for `tif` (ExtR from the handle, if any,
/// plus the plain and Ext global handlers), guarding against panics
/// in the closure machinery by catching at this layer too.
pub(crate) fn emit_error(tif: *mut crate::TiffHandle, module: &str, message: &str) {
    let extr = if tif.is_null() {
        None
    } else {
        // SAFETY: live handle.
        unsafe { (*tif).extr_error }
    };
    let _ = guard((), || emit(tif, extr, true, module, message));
}

/// Emit a warning diagnostic for `tif`.
#[allow(dead_code)]
pub(crate) fn emit_warning(tif: *mut crate::TiffHandle, module: &str, message: &str) {
    let extr = if tif.is_null() {
        None
    } else {
        // SAFETY: live handle.
        unsafe { (*tif).extr_warning }
    };
    let _ = guard((), || emit(tif, extr, false, module, message));
}

/// Emit with an explicit ExtR registration (open-time, before any
/// handle exists, or from a core `OpenOptions` callback).
pub(crate) fn emit_with_extr(
    tif: *mut crate::TiffHandle,
    extr: Option<(usize, usize)>,
    is_error: bool,
    module: &str,
    message: &str,
) {
    let _ = guard((), || emit(tif, extr, is_error, module, message));
}

// ---------------------------------------------------------------------
// TIFFSetErrorHandler / TIFFSetWarningHandler family.
// ---------------------------------------------------------------------

#[no_mangle]
pub extern "C" fn TIFFSetErrorHandler(handler: PlainHandler) -> PlainHandler {
    guard(None, || {
        ensure_initialised();
        let mut g = GLOBAL_HANDLERS.lock().unwrap_or_else(|e| e.into_inner());
        let prev = g.error_plain;
        g.error_plain = handler_addr_plain(handler);
        plain_as_handler(prev)
    })
}

#[no_mangle]
pub extern "C" fn TIFFSetErrorHandlerExt(handler: ExtHandler) -> ExtHandler {
    guard(None, || {
        ensure_initialised();
        let mut g = GLOBAL_HANDLERS.lock().unwrap_or_else(|e| e.into_inner());
        let prev = g.error_ext;
        g.error_ext = handler_addr_ext(handler);
        ext_as_handler(prev)
    })
}

#[no_mangle]
pub extern "C" fn TIFFSetWarningHandler(handler: PlainHandler) -> PlainHandler {
    guard(None, || {
        ensure_initialised();
        let mut g = GLOBAL_HANDLERS.lock().unwrap_or_else(|e| e.into_inner());
        let prev = g.warning_plain;
        g.warning_plain = handler_addr_plain(handler);
        plain_as_handler(prev)
    })
}

#[no_mangle]
pub extern "C" fn TIFFSetWarningHandlerExt(handler: ExtHandler) -> ExtHandler {
    guard(None, || {
        ensure_initialised();
        let mut g = GLOBAL_HANDLERS.lock().unwrap_or_else(|e| e.into_inner());
        let prev = g.warning_ext;
        g.warning_ext = handler_addr_ext(handler);
        ext_as_handler(prev)
    })
}

// ---------------------------------------------------------------------
// TIFFOpenOptions.
// ---------------------------------------------------------------------

/// Mirror of libtiff's opaque `TIFFOpenOptions` allocation.
pub(crate) struct OpenOptionsBox {
    pub(crate) max_single_mem_alloc: Option<i64>,
    pub(crate) max_cumulated_mem_alloc: Option<i64>,
    pub(crate) warn_about_unknown_tags: Option<bool>,
    pub(crate) error_extr: Option<(usize, usize)>,
    pub(crate) warning_extr: Option<(usize, usize)>,
}

impl OpenOptionsBox {
    fn new() -> Self {
        Self {
            max_single_mem_alloc: None,
            max_cumulated_mem_alloc: None,
            warn_about_unknown_tags: None,
            error_extr: None,
            warning_extr: None,
        }
    }
}

#[no_mangle]
pub extern "C" fn TIFFOpenOptionsAlloc() -> *mut OpenOptionsBox {
    guard(std::ptr::null_mut(), || {
        Box::into_raw(Box::new(OpenOptionsBox::new()))
    })
}

#[no_mangle]
pub extern "C" fn TIFFOpenOptionsFree(opts: *mut OpenOptionsBox) {
    let _ = guard((), || {
        if !opts.is_null() {
            drop(unsafe { Box::from_raw(opts) });
        }
    });
}

#[no_mangle]
pub extern "C" fn TIFFOpenOptionsSetMaxSingleMemAlloc(opts: *mut OpenOptionsBox, v: i64) {
    let _ = guard((), || {
        if !opts.is_null() {
            // SAFETY: live options allocation.
            unsafe { (*opts).max_single_mem_alloc = Some(v) };
        }
    });
}

#[no_mangle]
pub extern "C" fn TIFFOpenOptionsSetMaxCumulatedMemAlloc(opts: *mut OpenOptionsBox, v: i64) {
    let _ = guard((), || {
        if !opts.is_null() {
            // SAFETY: live options allocation.
            unsafe { (*opts).max_cumulated_mem_alloc = Some(v) };
        }
    });
}

#[no_mangle]
pub extern "C" fn TIFFOpenOptionsSetWarnAboutUnknownTags(
    opts: *mut OpenOptionsBox,
    v: c_int,
) {
    let _ = guard((), || {
        if !opts.is_null() {
            // SAFETY: live options allocation.
            unsafe { (*opts).warn_about_unknown_tags = Some(v != 0) };
        }
    });
}

#[no_mangle]
pub extern "C" fn TIFFOpenOptionsSetErrorHandlerExtR(
    opts: *mut OpenOptionsBox,
    handler: ExtRHandler,
    user_data: *mut c_void,
) {
    let _ = guard((), || {
        if !opts.is_null() {
            let entry = handler.map(|f| {
                (
                    f as *const std::ffi::c_void as usize,
                    user_data as usize,
                )
            });
            // SAFETY: live options allocation.
            unsafe { (*opts).error_extr = entry };
        }
    });
}

#[no_mangle]
pub extern "C" fn TIFFOpenOptionsSetWarningHandlerExtR(
    opts: *mut OpenOptionsBox,
    handler: ExtRHandler,
    user_data: *mut c_void,
) {
    let _ = guard((), || {
        if !opts.is_null() {
            let entry = handler.map(|f| {
                (
                    f as *const std::ffi::c_void as usize,
                    user_data as usize,
                )
            });
            // SAFETY: live options allocation.
            unsafe { (*opts).warning_extr = entry };
        }
    });
}

/// The global tag extender (`TIFFSetTagExtender`), a C `TIFFExtendProc`.
static TAG_EXTENDER: Mutex<Option<usize>> = Mutex::new(None);

pub(crate) fn global_tag_extender() -> Option<usize> {
    TAG_EXTENDER.lock().map(|g| *g).unwrap_or(None)
}

/// `TIFFSetTagExtender`: install the extender, return the previous one.
#[no_mangle]
pub extern "C" fn TIFFSetTagExtender(
    proc_: Option<unsafe extern "C" fn(*mut crate::TiffHandle)>,
) -> Option<unsafe extern "C" fn(*mut crate::TiffHandle)> {
    guard(None, || {
        let mut g = TAG_EXTENDER.lock().unwrap_or_else(|e| e.into_inner());
        let prev = *g;
        *g = proc_.map(|f| f as *const std::ffi::c_void as usize);
        prev.map(|addr| unsafe {
            std::mem::transmute::<usize, unsafe extern "C" fn(*mut crate::TiffHandle)>(
                addr,
            )
        })
    })
}

// Symbol versions for the entry points defined in this module,
// matching libtiff.map. `.symver` must live in the defining
// object file, hence these directives sit beside their
// definitions rather than in the version script alone:
// rustc's own generated anonymous version script would
// otherwise claim the Rust-defined symbols unversioned
// under rust-lld ("attempt to reassign symbol ...").
core::arch::global_asm!(".symver TIFFSetErrorHandler,TIFFSetErrorHandler@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFSetErrorHandlerExt,TIFFSetErrorHandlerExt@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFSetWarningHandler,TIFFSetWarningHandler@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFSetWarningHandlerExt,TIFFSetWarningHandlerExt@@LIBTIFF_4.0");
core::arch::global_asm!(".symver TIFFOpenOptionsAlloc,TIFFOpenOptionsAlloc@@LIBTIFF_4.5");
core::arch::global_asm!(".symver TIFFOpenOptionsFree,TIFFOpenOptionsFree@@LIBTIFF_4.5");
core::arch::global_asm!(".symver TIFFOpenOptionsSetMaxSingleMemAlloc,TIFFOpenOptionsSetMaxSingleMemAlloc@@LIBTIFF_4.5");
core::arch::global_asm!(".symver TIFFOpenOptionsSetMaxCumulatedMemAlloc,TIFFOpenOptionsSetMaxCumulatedMemAlloc@@LIBTIFF_4.6.1");
core::arch::global_asm!(".symver TIFFOpenOptionsSetWarnAboutUnknownTags,TIFFOpenOptionsSetWarnAboutUnknownTags@@LIBTIFF_4.7.1");
core::arch::global_asm!(".symver TIFFOpenOptionsSetErrorHandlerExtR,TIFFOpenOptionsSetErrorHandlerExtR@@LIBTIFF_4.5");
core::arch::global_asm!(".symver TIFFOpenOptionsSetWarningHandlerExtR,TIFFOpenOptionsSetWarningHandlerExtR@@LIBTIFF_4.5");
core::arch::global_asm!(".symver TIFFSetTagExtender,TIFFSetTagExtender@@LIBTIFF_4.0");

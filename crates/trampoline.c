/*
 * C varargs trampoline for the Rust libtiff FFI layer.
 *
 * Rust cannot portably receive C variadic arguments (in particular
 * `va_list`, whose representation is target-specific), so every variadic
 * public entry point lives here:
 *
 *  - TIFFGetField / TIFFGetFieldDefaulted / TIFFVGetField /
 *    TIFFVGetFieldDefaulted: ask the Rust helper
 *    `tiff_ffi_get_field` for the value and its out-parameter *shape*,
 *    then pop the exact typed out-pointers from the `va_list` and
 *    populate them.
 *  - TIFFSetField / TIFFVSetField: read-only stub (returns 0, reporting
 *    via the error handler), except TIFFTAG_JPEGCOLORMODE which is
 *    tracked in the Rust handle.
 *  - TIFFError[.Ext][ExtR] / TIFFWarning[.Ext][ExtR]: forward the
 *    caller's `va_list` (via `va_copy`, so every registered handler
 *    sees a fresh list) to the ExtR (per-TIFF), plain and Ext handlers
 *    registered in Rust, falling back to the default stderr handlers.
 *
 * Rust code that has an already-formatted message calls
 * `tiff_ffi_invoke_handler` / `tiff_ffi_invoke_extr_raw` below, which
 * construct a one-argument (`"%s"`) `va_list` safely in C and pass it
 * to the registered `va_list` handlers.
 */
#include "tiffio.h"

#include <stdarg.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

/* ------------------------------------------------------------------ */
/* Rust-side helpers (defined in the Rust FFI crate; hidden from the  */
/* dynamic symbol table by libtiff.map's `local: *;`).                */
/* ------------------------------------------------------------------ */

typedef struct TiffGetFieldResult
{
    int32_t shape;
    uint32_t count;
    uint64_t scalar;
    uint64_t scalar2;
    const void *ptr;
    const void *ptr2;
    const void *ptr3;
} TiffGetFieldResult;

typedef struct TiffSetFieldMeta
{
    int32_t kind;
    int32_t elem_type;
    uint32_t fixed_count;
} TiffSetFieldMeta;

typedef struct TiffSetFieldInput
{
    uint64_t uval;
    int64_t ival;
    double fval;
    uint32_t count;
    const void *ptr1;
    const void *ptr2;
    const void *ptr3;
} TiffSetFieldInput;

extern void tiff_ffi_get_field(TIFF *tif, uint32_t tag, int defaulted,
                               TiffGetFieldResult *out);
extern int tiff_ffi_set_jpeg_color_mode(TIFF *tif, int value);
extern void tiff_ffi_set_field_meta(TIFF *tif, uint32_t tag,
                                    TiffSetFieldMeta *out);
extern int tiff_ffi_set_field_value(TIFF *tif, uint32_t tag,
                                    const TiffSetFieldMeta *meta,
                                    const TiffSetFieldInput *input);
extern void *tiff_ffi_handler_plain(int is_error);
extern void *tiff_ffi_handler_ext(int is_error);
extern void *tiff_ffi_handler_extr(TIFF *tif, int is_error, void **user_data);

typedef void (*TIFFPlainHandler)(const char *, const char *, va_list);
typedef void (*TIFFExtHandler)(void *, const char *, const char *, va_list);
typedef int (*TIFFExtRHandler)(TIFF *, void *, const char *, const char *,
                               va_list);

/* Default handlers (also used as the initial Rust global handlers). */
void tiff_ffi_default_error_handler(const char *module, const char *fmt,
                                    va_list ap)
{
    fprintf(stderr, "%s: ", module != NULL ? module : "(null)");
    if (fmt != NULL)
        vfprintf(stderr, fmt, ap);
    fputc('\n', stderr);
}

void tiff_ffi_default_warning_handler(const char *module, const char *fmt,
                                      va_list ap)
{
    fprintf(stderr, "%s: ", module != NULL ? module : "(null)");
    if (fmt != NULL)
        vfprintf(stderr, fmt, ap);
    fputc('\n', stderr);
}

/* ------------------------------------------------------------------ */
/* Invoking registered va_list handlers with a formatted message.     */
/* ------------------------------------------------------------------ */

/* Variadic bridges: a fixed-argument function cannot va_start, so
 * the "%s" va_list is built inside these variadic wrappers. */
static int tiff_call_extr_var(TIFFExtRHandler h, TIFF *tif, void *user_data,
                              const char *module, const char *fmt, ...)
{
    va_list ap;
    int result;
    va_start(ap, fmt);
    result = h(tif, user_data, module, fmt, ap);
    va_end(ap);
    return result;
}

static void tiff_call_plain_var(TIFFPlainHandler h, const char *module,
                                const char *fmt, ...)
{
    va_list ap;
    va_start(ap, fmt);
    h(module, fmt, ap);
    va_end(ap);
}

static void tiff_call_ext_var(TIFFExtHandler h, void *handle,
                              const char *module, const char *fmt, ...)
{
    va_list ap;
    va_start(ap, fmt);
    h(handle, module, fmt, ap);
    va_end(ap);
}

/* Invoke the ExtR handler with a "%s" va_list. Returns its result. */
int tiff_ffi_invoke_extr_raw(void *handler, void *user_data, TIFF *tif,
                             const char *module, const char *message)
{
    TIFFExtRHandler h = (TIFFExtRHandler)handler;
    if (h == NULL)
        return 0;
    return tiff_call_extr_var(h, tif, user_data, module, "%s", message);
}

/*
 * Invoke the plain + Ext handlers (and, when neither is registered,
 * print to stderr like the default handlers). The per-TIFF ExtR
 * handler is *not* invoked here; Rust calls tiff_ffi_invoke_extr_raw
 * for that part so ordering / stop semantics stay in one place.
 * Returns 1 if any handler was invoked.
 */
int tiff_ffi_invoke_handler(TIFF *tif, int is_error, const char *module,
                            const char *message)
{
    TIFFPlainHandler plain = (TIFFPlainHandler)tiff_ffi_handler_plain(is_error);
    TIFFExtHandler ext = (TIFFExtHandler)tiff_ffi_handler_ext(is_error);
    int invoked = 0;
    if (plain != NULL)
    {
        tiff_call_plain_var(plain, module, "%s", message);
        invoked = 1;
    }
    if (ext != NULL)
    {
        void *handle = tif != NULL ? TIFFClientdata(tif) : NULL;
        tiff_call_ext_var(ext, handle, module, "%s", message);
        invoked = 1;
    }
    if (!invoked)
    {
        fprintf(stderr, "%s: %s\n", module != NULL ? module : "(null)",
                message != NULL ? message : "(null)");
    }
    return invoked;
}

/* Forward a caller's va_list to ExtR (if any), plain and Ext handlers. */
static void tiff_forward_handler(TIFF *tif, void *handle, int is_error,
                                 const char *module, const char *fmt,
                                 va_list ap)
{
    int invoked = 0;
    va_list aq;

    if (tif != NULL)
    {
        void *user_data = NULL;
        TIFFExtRHandler extr = (TIFFExtRHandler)tiff_ffi_handler_extr(
            tif, is_error, &user_data);
        if (extr != NULL)
        {
            va_copy(aq, ap);
            int handled = extr(tif, user_data, module, fmt, aq);
            va_end(aq);
            if (handled != 0)
            {
                return;
            }
        }
    }
    {
        TIFFPlainHandler plain =
            (TIFFPlainHandler)tiff_ffi_handler_plain(is_error);
        if (plain != NULL)
        {
            va_copy(aq, ap);
            plain(module, fmt, aq);
            va_end(aq);
            invoked = 1;
        }
    }
    {
        TIFFExtHandler ext = (TIFFExtHandler)tiff_ffi_handler_ext(is_error);
        if (ext != NULL)
        {
            va_copy(aq, ap);
            ext(handle, module, fmt, aq);
            va_end(aq);
            invoked = 1;
        }
    }
    if (!invoked)
    {
        fprintf(stderr, "%s: ", module != NULL ? module : "(null)");
        if (fmt != NULL)
            vfprintf(stderr, fmt, ap);
        fputc('\n', stderr);
    }
}

void TIFFError(const char *module, const char *fmt, ...)
{
    va_list ap;
    va_start(ap, fmt);
    tiff_forward_handler(NULL, NULL, 1, module, fmt, ap);
    va_end(ap);
}

void TIFFErrorExt(thandle_t handle, const char *module, const char *fmt, ...)
{
    va_list ap;
    va_start(ap, fmt);
    tiff_forward_handler(NULL, handle, 1, module, fmt, ap);
    va_end(ap);
}

void TIFFErrorExtR(TIFF *tif, const char *module, const char *fmt, ...)
{
    va_list ap;
    va_start(ap, fmt);
    tiff_forward_handler(tif, tif != NULL ? TIFFClientdata(tif) : NULL, 1,
                         module, fmt, ap);
    va_end(ap);
}

void TIFFWarning(const char *module, const char *fmt, ...)
{
    va_list ap;
    va_start(ap, fmt);
    tiff_forward_handler(NULL, NULL, 0, module, fmt, ap);
    va_end(ap);
}

void TIFFWarningExt(thandle_t handle, const char *module, const char *fmt, ...)
{
    va_list ap;
    va_start(ap, fmt);
    tiff_forward_handler(NULL, handle, 0, module, fmt, ap);
    va_end(ap);
}

void TIFFWarningExtR(TIFF *tif, const char *module, const char *fmt, ...)
{
    va_list ap;
    va_start(ap, fmt);
    tiff_forward_handler(tif, tif != NULL ? TIFFClientdata(tif) : NULL, 0,
                         module, fmt, ap);
    va_end(ap);
}

/* ------------------------------------------------------------------ */
/* TIFFGetField family.                                               */
/* ------------------------------------------------------------------ */

/* Out-parameter shapes, mirroring the Rust helper's encoding. */
enum {
    SHAPE_NONE = 0,
    SHAPE_U8 = 1,
    SHAPE_I8 = 2,
    SHAPE_U16 = 3,
    SHAPE_I16 = 4,
    SHAPE_U32 = 5,
    SHAPE_I32 = 6,
    SHAPE_U64 = 7,
    SHAPE_I64 = 8,
    SHAPE_F32 = 9,
    SHAPE_F64 = 10,
    SHAPE_ASCII_PTR = 11,   /* const char ** */
    SHAPE_U16_PAIR = 12,    /* uint16_t *, uint16_t * */
    SHAPE_F32_PTR = 13,     /* const float ** (F32Pair/F32Six/F32Slice) */
    SHAPE_U8_PTR = 14,      /* const uint8_t ** */
    SHAPE_U16_PTR = 15,     /* const uint16_t ** */
    SHAPE_U32_PTR = 16,     /* const uint32_t ** */
    SHAPE_U64_PTR = 17,     /* const uint64_t ** */
    SHAPE_I16_PTR = 18,     /* const int16_t ** */
    SHAPE_I32_PTR = 19,     /* const int32_t ** */
    SHAPE_I64_PTR = 20,     /* const int64_t ** */
    SHAPE_F64_PTR = 21,     /* const double ** */
    SHAPE_THREE_U16 = 22,   /* 3x const uint16_t ** */
    /* Pass-count pairs: typed count pointer, then typed array pointer. */
    SHAPE_C16_U8 = 23,
    SHAPE_C32_U8 = 24,
    SHAPE_C16_U16 = 25,
    SHAPE_C32_U16 = 26,
    SHAPE_C16_U32 = 27,
    SHAPE_C32_U32 = 28,
    SHAPE_C16_U64 = 29,
    SHAPE_C32_U64 = 30,
    SHAPE_C16_F32 = 31,
    SHAPE_C32_F32 = 32,
    SHAPE_C16_F64 = 33,
    SHAPE_C32_F64 = 34,
    SHAPE_C16_ASCII = 35,
    SHAPE_C32_ASCII = 36,
    SHAPE_C16_I16 = 37,
    SHAPE_C32_I16 = 38,
    SHAPE_C16_I32 = 39,
    SHAPE_C32_I32 = 40,
    SHAPE_C16_I64 = 41,
    SHAPE_C32_I64 = 42
};

static int tiff_vget_field_impl(TIFF *tif, uint32_t tag, int defaulted,
                                va_list ap)
{
    TiffGetFieldResult res;
    memset(&res, 0, sizeof(res));
    tiff_ffi_get_field(tif, tag, defaulted, &res);

    switch (res.shape)
    {
    case SHAPE_NONE:
        return 0;
    case SHAPE_U8:
        *va_arg(ap, uint8_t *) = (uint8_t)res.scalar;
        return 1;
    case SHAPE_I8:
        *va_arg(ap, int8_t *) = (int8_t)res.scalar;
        return 1;
    case SHAPE_U16:
        *va_arg(ap, uint16_t *) = (uint16_t)res.scalar;
        return 1;
    case SHAPE_I16:
        *va_arg(ap, int16_t *) = (int16_t)res.scalar;
        return 1;
    case SHAPE_U32:
        *va_arg(ap, uint32_t *) = (uint32_t)res.scalar;
        return 1;
    case SHAPE_I32:
        *va_arg(ap, int32_t *) = (int32_t)res.scalar;
        return 1;
    case SHAPE_U64:
        *va_arg(ap, uint64_t *) = (uint64_t)res.scalar;
        return 1;
    case SHAPE_I64:
        *va_arg(ap, int64_t *) = (int64_t)res.scalar;
        return 1;
    case SHAPE_F32: {
        float v;
        uint32_t bits = (uint32_t)res.scalar;
        memcpy(&v, &bits, sizeof(v));
        *va_arg(ap, float *) = v;
        return 1;
    }
    case SHAPE_F64: {
        double v;
        uint64_t bits = (uint64_t)res.scalar;
        memcpy(&v, &bits, sizeof(v));
        *va_arg(ap, double *) = v;
        return 1;
    }
    case SHAPE_ASCII_PTR:
        *va_arg(ap, const char **) = (const char *)res.ptr;
        return 1;
    case SHAPE_U16_PAIR: {
        uint16_t *first = va_arg(ap, uint16_t *);
        uint16_t *second = va_arg(ap, uint16_t *);
        if (first != NULL)
            *first = (uint16_t)res.scalar;
        if (second != NULL)
            *second = (uint16_t)res.scalar2;
        return 1;
    }
    case SHAPE_F32_PTR:
        *va_arg(ap, const float **) = (const float *)res.ptr;
        return 1;
    case SHAPE_U8_PTR:
        *va_arg(ap, const uint8_t **) = (const uint8_t *)res.ptr;
        return 1;
    case SHAPE_U16_PTR:
        *va_arg(ap, const uint16_t **) = (const uint16_t *)res.ptr;
        return 1;
    case SHAPE_U32_PTR:
        *va_arg(ap, const uint32_t **) = (const uint32_t *)res.ptr;
        return 1;
    case SHAPE_U64_PTR:
        *va_arg(ap, const uint64_t **) = (const uint64_t *)res.ptr;
        return 1;
    case SHAPE_I16_PTR:
        *va_arg(ap, const int16_t **) = (const int16_t *)res.ptr;
        return 1;
    case SHAPE_I32_PTR:
        *va_arg(ap, const int32_t **) = (const int32_t *)res.ptr;
        return 1;
    case SHAPE_I64_PTR:
        *va_arg(ap, const int64_t **) = (const int64_t *)res.ptr;
        return 1;
    case SHAPE_F64_PTR:
        *va_arg(ap, const double **) = (const double *)res.ptr;
        return 1;
    case SHAPE_THREE_U16: {
        uint16_t **r = va_arg(ap, uint16_t **);
        uint16_t **g = va_arg(ap, uint16_t **);
        uint16_t **b = va_arg(ap, uint16_t **);
        /* The pointers-to-pointers themselves may be passed as
         * `const uint16_t **`; the representation is identical. */
        *r = (uint16_t *)res.ptr;
        *g = (uint16_t *)res.ptr2;
        *b = (uint16_t *)res.ptr3;
        return 1;
    }
    case SHAPE_C16_U8: {
        uint16_t *count = va_arg(ap, uint16_t *);
        const uint8_t **ptr = va_arg(ap, const uint8_t **);
        *count = (uint16_t)res.count;
        *ptr = (const uint8_t *)res.ptr;
        return 1;
    }
    case SHAPE_C32_U8: {
        uint32_t *count = va_arg(ap, uint32_t *);
        const uint8_t **ptr = va_arg(ap, const uint8_t **);
        *count = res.count;
        *ptr = (const uint8_t *)res.ptr;
        return 1;
    }
    case SHAPE_C16_U16: {
        uint16_t *count = va_arg(ap, uint16_t *);
        const uint16_t **ptr = va_arg(ap, const uint16_t **);
        *count = (uint16_t)res.count;
        *ptr = (const uint16_t *)res.ptr;
        return 1;
    }
    case SHAPE_C32_U16: {
        uint32_t *count = va_arg(ap, uint32_t *);
        const uint16_t **ptr = va_arg(ap, const uint16_t **);
        *count = res.count;
        *ptr = (const uint16_t *)res.ptr;
        return 1;
    }
    case SHAPE_C16_U32: {
        uint16_t *count = va_arg(ap, uint16_t *);
        const uint32_t **ptr = va_arg(ap, const uint32_t **);
        *count = (uint16_t)res.count;
        *ptr = (const uint32_t *)res.ptr;
        return 1;
    }
    case SHAPE_C32_U32: {
        uint32_t *count = va_arg(ap, uint32_t *);
        const uint32_t **ptr = va_arg(ap, const uint32_t **);
        *count = res.count;
        *ptr = (const uint32_t *)res.ptr;
        return 1;
    }
    case SHAPE_C16_U64: {
        uint16_t *count = va_arg(ap, uint16_t *);
        const uint64_t **ptr = va_arg(ap, const uint64_t **);
        *count = (uint16_t)res.count;
        *ptr = (const uint64_t *)res.ptr;
        return 1;
    }
    case SHAPE_C32_U64: {
        uint32_t *count = va_arg(ap, uint32_t *);
        const uint64_t **ptr = va_arg(ap, const uint64_t **);
        *count = res.count;
        *ptr = (const uint64_t *)res.ptr;
        return 1;
    }
    case SHAPE_C16_F32: {
        uint16_t *count = va_arg(ap, uint16_t *);
        const float **ptr = va_arg(ap, const float **);
        *count = (uint16_t)res.count;
        *ptr = (const float *)res.ptr;
        return 1;
    }
    case SHAPE_C32_F32: {
        uint32_t *count = va_arg(ap, uint32_t *);
        const float **ptr = va_arg(ap, const float **);
        *count = res.count;
        *ptr = (const float *)res.ptr;
        return 1;
    }
    case SHAPE_C16_F64: {
        uint16_t *count = va_arg(ap, uint16_t *);
        const double **ptr = va_arg(ap, const double **);
        *count = (uint16_t)res.count;
        *ptr = (const double *)res.ptr;
        return 1;
    }
    case SHAPE_C32_F64: {
        uint32_t *count = va_arg(ap, uint32_t *);
        const double **ptr = va_arg(ap, const double **);
        *count = res.count;
        *ptr = (const double *)res.ptr;
        return 1;
    }
    case SHAPE_C16_ASCII: {
        uint16_t *count = va_arg(ap, uint16_t *);
        const char **ptr = va_arg(ap, const char **);
        *count = (uint16_t)res.count;
        *ptr = (const char *)res.ptr;
        return 1;
    }
    case SHAPE_C32_ASCII: {
        uint32_t *count = va_arg(ap, uint32_t *);
        const char **ptr = va_arg(ap, const char **);
        *count = res.count;
        *ptr = (const char *)res.ptr;
        return 1;
    }
    case SHAPE_C16_I16: {
        uint16_t *count = va_arg(ap, uint16_t *);
        const int16_t **ptr = va_arg(ap, const int16_t **);
        *count = (uint16_t)res.count;
        *ptr = (const int16_t *)res.ptr;
        return 1;
    }
    case SHAPE_C32_I16: {
        uint32_t *count = va_arg(ap, uint32_t *);
        const int16_t **ptr = va_arg(ap, const int16_t **);
        *count = res.count;
        *ptr = (const int16_t *)res.ptr;
        return 1;
    }
    case SHAPE_C16_I32: {
        uint16_t *count = va_arg(ap, uint16_t *);
        const int32_t **ptr = va_arg(ap, const int32_t **);
        *count = (uint16_t)res.count;
        *ptr = (const int32_t *)res.ptr;
        return 1;
    }
    case SHAPE_C32_I32: {
        uint32_t *count = va_arg(ap, uint32_t *);
        const int32_t **ptr = va_arg(ap, const int32_t **);
        *count = res.count;
        *ptr = (const int32_t *)res.ptr;
        return 1;
    }
    case SHAPE_C16_I64: {
        uint16_t *count = va_arg(ap, uint16_t *);
        const int64_t **ptr = va_arg(ap, const int64_t **);
        *count = (uint16_t)res.count;
        *ptr = (const int64_t *)res.ptr;
        return 1;
    }
    case SHAPE_C32_I64: {
        uint32_t *count = va_arg(ap, uint32_t *);
        const int64_t **ptr = va_arg(ap, const int64_t **);
        *count = res.count;
        *ptr = (const int64_t *)res.ptr;
        return 1;
    }
    default:
        return 0;
    }
}

int TIFFVGetField(TIFF *tif, uint32_t tag, va_list ap)
{
    return tiff_vget_field_impl(tif, tag, 0, ap);
}

int TIFFVGetFieldDefaulted(TIFF *tif, uint32_t tag, va_list ap)
{
    return tiff_vget_field_impl(tif, tag, 1, ap);
}

int TIFFGetField(TIFF *tif, uint32_t tag, ...)
{
    int status;
    va_list ap;
    va_start(ap, tag);
    status = TIFFVGetField(tif, tag, ap);
    va_end(ap);
    return status;
}

int TIFFGetFieldDefaulted(TIFF *tif, uint32_t tag, ...)
{
    int status;
    va_list ap;
    va_start(ap, tag);
    status = TIFFVGetFieldDefaulted(tif, tag, ap);
    va_end(ap);
    return status;
}

/* ------------------------------------------------------------------ */
/* TIFFSetField family.                                               */
/* ------------------------------------------------------------------ */

#define TIFFTAG_JPEGCOLORMODE_TRAMPOLINE 65538u

enum
{
    SET_UNKNOWN = 0,
    SET_U8 = 1,
    SET_I8 = 2,
    SET_U16 = 3,
    SET_I16 = 4,
    SET_U32 = 5,
    SET_I32 = 6,
    SET_U64 = 7,
    SET_I64 = 8,
    SET_F32 = 9,
    SET_F64 = 10,
    SET_ASCII = 11,
    SET_U16_PAIR = 12,
    SET_COLORMAP = 13,
    SET_TRANSFERFUNC = 14,
    SET_C0_PTR = 15,
    SET_C16_PTR = 16,
    SET_C32_PTR = 17
};

int TIFFVSetField(TIFF *tif, uint32_t tag, va_list ap)
{
    TiffSetFieldMeta meta;
    TiffSetFieldInput input;
    if (tag == TIFFTAG_JPEGCOLORMODE_TRAMPOLINE)
    {
        int value = va_arg(ap, int);
        return tiff_ffi_set_jpeg_color_mode(tif, value);
    }
    memset(&meta, 0, sizeof(meta));
    memset(&input, 0, sizeof(input));
    tiff_ffi_set_field_meta(tif, tag, &meta);
    switch (meta.kind)
    {
    case SET_U8:
        input.uval = (uint8_t)va_arg(ap, unsigned int);
        break;
    case SET_I8:
        input.ival = (int8_t)va_arg(ap, int);
        break;
    case SET_U16:
        input.uval = (uint16_t)va_arg(ap, unsigned int);
        break;
    case SET_I16:
        input.ival = (int16_t)va_arg(ap, int);
        break;
    case SET_U32:
        input.uval = va_arg(ap, uint32_t);
        break;
    case SET_I32:
        input.ival = va_arg(ap, int);
        break;
    case SET_U64:
        input.uval = va_arg(ap, uint64_t);
        break;
    case SET_I64:
        input.ival = va_arg(ap, int64_t);
        break;
    case SET_F32:
        input.fval = va_arg(ap, double);
        break;
    case SET_F64:
        input.fval = va_arg(ap, double);
        break;
    case SET_ASCII:
        input.ptr1 = va_arg(ap, const char *);
        break;
    case SET_U16_PAIR:
        input.uval = (uint16_t)va_arg(ap, unsigned int);
        input.ival = (uint16_t)va_arg(ap, unsigned int);
        break;
    case SET_COLORMAP:
        input.count = meta.fixed_count;
        input.ptr1 = va_arg(ap, const uint16_t *);
        input.ptr2 = va_arg(ap, const uint16_t *);
        input.ptr3 = va_arg(ap, const uint16_t *);
        break;
    case SET_TRANSFERFUNC:
        input.count = meta.fixed_count;
        input.ptr1 = va_arg(ap, const uint16_t *);
        if (meta.elem_type > 1)
        {
            input.ptr2 = va_arg(ap, const uint16_t *);
            input.ptr3 = va_arg(ap, const uint16_t *);
        }
        break;
    case SET_C0_PTR:
        input.count = meta.fixed_count;
        input.ptr1 = va_arg(ap, const void *);
        break;
    case SET_C16_PTR:
        input.count = (uint16_t)va_arg(ap, unsigned int);
        input.ptr1 = va_arg(ap, const void *);
        break;
    case SET_C32_PTR:
        input.count = va_arg(ap, uint32_t);
        input.ptr1 = va_arg(ap, const void *);
        break;
    default:
        return tiff_ffi_set_field_value(tif, tag, &meta, &input);
    }
    return tiff_ffi_set_field_value(tif, tag, &meta, &input);
}

int TIFFSetField(TIFF *tif, uint32_t tag, ...)
{
    int status;
    va_list ap;
    va_start(ap, tag);
    status = TIFFVSetField(tif, tag, ap);
    va_end(ap);
    return status;
}

/* ------------------------------------------------------------------ */
/* _TIFFMultiplySSize (LIBTIFF_4.7.2).                               */
/*                                                                    */
/* Implemented here rather than in Rust: the Rust definition is     */
/* called from several modules, which defeated `.symver` version    */
/* placement, while the C definition takes its version from         */
/* libtiff.map like the other trampolines. Semantics mirror         */
/* upstream tif_aux.c exactly.                                      */
/* ------------------------------------------------------------------ */

tmsize_t _TIFFMultiplySSize(TIFF *tif, tmsize_t first, tmsize_t second,
                            const char *where)
{
    if (first <= 0 || second <= 0)
    {
        if (tif != NULL && where != NULL)
            TIFFErrorExtR(tif, where,
                          "Invalid argument to _TIFFMultiplySSize() in %s",
                          where);
        return 0;
    }
    if (first > TIFF_TMSIZE_T_MAX / second)
    {
        if (tif != NULL && where != NULL)
            TIFFErrorExtR(tif, where, "Integer overflow in %s", where);
        return 0;
    }
    return first * second;
}

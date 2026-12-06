// R1 differential fuzzer: C libtiff vs image-tiff via Rust adapter.
#include <algorithm>
#include <cstdarg>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <string>
#include <vector>

#include "tiffio.h"

extern "C" struct R1RustResult {
    int32_t status;
    uint32_t width;
    uint32_t height;
    uint32_t bits_per_sample;
    uint32_t samples_per_pixel;
    uint32_t compression;
    uint32_t photometric;
    uint32_t planar_config;
    uint32_t sample_format;
    uint32_t predictor;
    uint32_t is_tiled;
    uint32_t total_ifds;
    uint64_t pixel_len;
    unsigned char *pixel_data;
};

extern "C" int32_t r1_rust_decode(const unsigned char *data, size_t len,
                                  R1RustResult *out);
extern "C" void r1_rust_free(R1RustResult *out);

namespace {

constexpr uint64_t kMaxBuffer = 16ULL * 1024 * 1024;
constexpr uint64_t kMaxTileBuffer = 64ULL * 1024 * 1024;

struct MemorySource {
    const uint8_t *data;
    size_t size;
    size_t pos = 0;
};

struct ErrorCapture {
    std::string error;
    std::string warning;
};

struct CResult {
    bool ok = false;
    bool opened = false;
    uint32_t width = 0;
    uint32_t height = 0;
    uint32_t bits_per_sample = 0;
    uint32_t samples_per_pixel = 0;
    uint32_t compression = 0;
    uint32_t photometric = 0;
    uint32_t planar_config = 0;
    uint32_t sample_format = 0;
    uint32_t predictor = 0;
    uint32_t is_tiled = 0;
    std::vector<uint8_t> pixels;
    bool pixels_skipped = false;
    std::string error;
};

struct RustCopy {
    int32_t status = 2;
    uint32_t width = 0;
    uint32_t height = 0;
    uint32_t bits_per_sample = 0;
    uint32_t samples_per_pixel = 0;
    uint32_t compression = 0;
    uint32_t photometric = 0;
    uint32_t planar_config = 0;
    uint32_t sample_format = 0;
    uint32_t predictor = 0;
    uint32_t is_tiled = 0;
    uint32_t total_ifds = 0;
    std::vector<uint8_t> pixels;
};

struct DiffOutcome {
    std::string name;
    std::string detail;
};

std::string sanitize(std::string text) {
    for (char &ch : text) {
        if (ch == '\t' || ch == '\n' || ch == '\r') {
            ch = ' ';
        }
    }
    if (text.size() > 600) {
        text.resize(600);
    }
    return text;
}

void capture_into(std::string *slot, const char *module, const char *fmt,
                  va_list ap) {
    if (slot == nullptr || !slot->empty()) {
        return;
    }
    char buffer[1024] = {0};
    if (fmt != nullptr) {
        std::vsnprintf(buffer, sizeof(buffer), fmt, ap);
    }
    *slot = std::string(module == nullptr ? "" : module) + ": " + buffer;
}

}  // namespace

extern "C" void r1_silent_handler(const char *, const char *, va_list) {}

extern "C" int r1_error_handler_extr(TIFF *, void *user_data,
                                    const char *module, const char *fmt,
                                    va_list ap) {
    auto *capture = static_cast<ErrorCapture *>(user_data);
    if (capture != nullptr) {
        capture_into(&capture->error, module, fmt, ap);
    }
    return 1;
}

extern "C" int r1_warning_handler_extr(TIFF *, void *user_data,
                                      const char *module, const char *fmt,
                                      va_list ap) {
    auto *capture = static_cast<ErrorCapture *>(user_data);
    if (capture != nullptr) {
        capture_into(&capture->warning, module, fmt, ap);
    }
    return 1;
}

extern "C" tmsize_t r1_mem_read(thandle_t handle, void *buf, tmsize_t size) {
    auto *src = static_cast<MemorySource *>(handle);
    if (src == nullptr || buf == nullptr || size <= 0) {
        return 0;
    }
    if (src->pos >= src->size) {
        return 0;
    }
    size_t avail = src->size - src->pos;
    size_t count = static_cast<size_t>(size) < avail
                       ? static_cast<size_t>(size)
                       : avail;
    std::memcpy(buf, src->data + src->pos, count);
    src->pos += count;
    return static_cast<tmsize_t>(count);
}

extern "C" tmsize_t r1_mem_write(thandle_t, void *, tmsize_t) { return 0; }

extern "C" toff_t r1_mem_seek(thandle_t handle, toff_t off, int whence) {
    auto *src = static_cast<MemorySource *>(handle);
    if (src == nullptr) {
        return static_cast<toff_t>(-1);
    }
    int64_t base = 0;
    if (whence == SEEK_CUR) {
        base = static_cast<int64_t>(src->pos);
    } else if (whence == SEEK_END) {
        base = static_cast<int64_t>(src->size);
    } else if (whence != SEEK_SET) {
        return static_cast<toff_t>(-1);
    }
    __int128 next = static_cast<__int128>(base) + static_cast<int64_t>(off);
    if (next < 0) {
        return static_cast<toff_t>(-1);
    }
    src->pos = static_cast<size_t>(next);
    return static_cast<toff_t>(next);
}

extern "C" int r1_mem_close(thandle_t) { return 1; }

extern "C" toff_t r1_mem_size(thandle_t handle) {
    auto *src = static_cast<MemorySource *>(handle);
    return src == nullptr ? 0 : static_cast<toff_t>(src->size);
}

namespace {

bool read_u32_field(TIFF *tif, uint32_t tag, uint32_t *out) {
    return TIFFGetField(tif, tag, out) != 0;
}

uint32_t read_defaulted_u16(TIFF *tif, uint32_t tag, uint32_t fallback) {
    uint16_t value = static_cast<uint16_t>(fallback);
    if (TIFFGetFieldDefaulted(tif, tag, &value) != 0) {
        return value;
    }
    return fallback;
}

bool decode_non_tiled_plane(TIFF *tif, CResult *result, uint8_t *row,
                            uint32_t plane, size_t scanline,
                            std::string *err) {
    uint16_t sample = result->planar_config == 2
                          ? static_cast<uint16_t>(plane)
                          : static_cast<uint16_t>(0);
    for (uint32_t y = 0; y < result->height; ++y) {
        if (TIFFReadScanline(tif, row, y, sample) < 0) {
            *err = "TIFFReadScanline failed";
            return false;
        }
        size_t offset = (static_cast<size_t>(plane) * result->height + y) *
                        scanline;
        std::memcpy(result->pixels.data() + offset, row, scanline);
    }
    return true;
}

bool decode_non_tiled(TIFF *tif, CResult *result, std::string *err) {
    tmsize_t scanline_sz = TIFFScanlineSize(tif);
    if (scanline_sz <= 0) {
        *err = "TIFFScanlineSize failed";
        return false;
    }
    if (result->samples_per_pixel == 0) {
        *err = "samples_per_pixel zero";
        return false;
    }
    size_t scanline = static_cast<size_t>(scanline_sz);
    uint64_t planes = result->planar_config == 2 ? result->samples_per_pixel : 1;
    __int128 total = static_cast<__int128>(scanline) * result->height * planes;
    if (total > static_cast<__int128>(kMaxBuffer)) {
        *err = "c buffer too large";
        return false;
    }
    result->pixels.assign(static_cast<size_t>(total), 0);
    std::vector<uint8_t> row(scanline, 0);
    for (uint32_t plane = 0; plane < planes; ++plane) {
        if (!decode_non_tiled_plane(tif, result, row.data(), plane, scanline,
                                    err)) {
            return false;
        }
    }
    return true;
}

bool decode_tile_at(TIFF *tif, CResult *result, uint8_t *tile, uint32_t x,
                    uint32_t y, uint16_t sample, uint32_t plane,
                    uint32_t tile_w, uint32_t tile_h, uint64_t tile_row_bytes,
                    uint64_t bps_bytes, uint64_t spp_plane,
                    uint64_t plane_row_bytes, std::string *err);

bool copy_tile_row(const uint8_t *tile, uint32_t tile_row_bytes, uint32_t row,
                   uint8_t *dst, size_t copy_bytes) {
    const uint8_t *src = tile + static_cast<size_t>(row) * tile_row_bytes;
    std::memcpy(dst, src, copy_bytes);
    return true;
}

bool decode_one_tile_plane(TIFF *tif, CResult *result, uint8_t *tile,
                           uint32_t plane, uint32_t tile_w, uint32_t tile_h,
                           uint64_t tile_row_bytes, uint64_t bps_bytes,
                           uint64_t spp_plane, std::string *err) {
    uint16_t sample = result->planar_config == 2
                          ? static_cast<uint16_t>(plane)
                          : static_cast<uint16_t>(0);
    uint64_t plane_row_bytes =
        static_cast<uint64_t>(result->width) * bps_bytes * spp_plane;
    for (uint32_t y = 0; y < result->height; y += tile_h) {
        for (uint32_t x = 0; x < result->width; x += tile_w) {
            if (!decode_tile_at(tif, result, tile, x, y, sample, plane,
                                tile_w, tile_h, tile_row_bytes, bps_bytes,
                                spp_plane, plane_row_bytes, err)) {
                return false;
            }
        }
    }
    return true;
}

bool decode_tile_at(TIFF *tif, CResult *result, uint8_t *tile, uint32_t x,
                    uint32_t y, uint16_t sample, uint32_t plane,
                    uint32_t tile_w, uint32_t tile_h,
                    uint64_t tile_row_bytes, uint64_t bps_bytes,
                    uint64_t spp_plane, uint64_t plane_row_bytes,
                    std::string *err) {
    tmsize_t got = TIFFReadTile(tif, tile, x, y, 0, sample);
    if (got < 0) {
        *err = "TIFFReadTile failed";
        return false;
    }
    uint64_t valid_w =
        std::min<uint64_t>(tile_w, static_cast<uint64_t>(result->width - x));
    uint64_t valid_h =
        std::min<uint64_t>(tile_h, static_cast<uint64_t>(result->height - y));
    size_t copy_row =
        static_cast<size_t>(valid_w * bps_bytes * spp_plane);
    for (uint64_t row = 0; row < valid_h; ++row) {
        size_t dst_offset =
            static_cast<size_t>(
                (static_cast<uint64_t>(plane) * result->height + y + row) *
                plane_row_bytes +
            static_cast<uint64_t>(x) * bps_bytes * spp_plane);
        copy_tile_row(tile, static_cast<uint32_t>(tile_row_bytes),
                      static_cast<uint32_t>(row),
                      result->pixels.data() + dst_offset, copy_row);
    }
    return true;
}

bool decode_tiled(TIFF *tif, CResult *result, std::string *err) {
    if (result->bits_per_sample == 0) {
        *err = "bits_per_sample zero";
        return false;
    }
    if (result->bits_per_sample % 8 != 0) {
        result->pixels_skipped = true;
        result->pixels.clear();
        return true;
    }
    if (result->samples_per_pixel == 0) {
        *err = "samples_per_pixel zero";
        return false;
    }
    uint32_t tile_w = 0;
    uint32_t tile_h = 0;
    if (!read_u32_field(tif, TIFFTAG_TILEWIDTH, &tile_w) ||
        !read_u32_field(tif, TIFFTAG_TILELENGTH, &tile_h) || tile_w == 0 ||
        tile_h == 0) {
        *err = "tile dimensions missing";
        return false;
    }
    uint64_t bps_bytes = result->bits_per_sample / 8;
    uint64_t spp_plane = result->planar_config == 2 ? 1 : result->samples_per_pixel;
    uint64_t planes = result->planar_config == 2 ? result->samples_per_pixel : 1;
    __int128 row_bytes = static_cast<__int128>(result->width) * bps_bytes *
                         spp_plane;
    __int128 total = row_bytes * result->height * planes;
    __int128 tile_row = static_cast<__int128>(tile_w) * bps_bytes * spp_plane;
    __int128 tile_total = tile_row * tile_h;
    if (total > static_cast<__int128>(kMaxBuffer) ||
        tile_total > static_cast<__int128>(kMaxTileBuffer)) {
        *err = "c buffer too large";
        return false;
    }
    result->pixels.assign(static_cast<size_t>(total), 0);
    std::vector<uint8_t> tile(static_cast<size_t>(tile_total), 0);
    for (uint32_t plane = 0; plane < planes; ++plane) {
        if (!decode_one_tile_plane(tif, result, tile.data(), plane, tile_w,
                                   tile_h, static_cast<uint64_t>(tile_row),
                                   bps_bytes, spp_plane, err)) {
            return false;
        }
    }
    return true;
}

bool decode_c_pixels(TIFF *tif, CResult *result, std::string *err) {
    if (result->is_tiled != 0) {
        return decode_tiled(tif, result, err);
    }
    return decode_non_tiled(tif, result, err);
}

void invert_uint_pixels(CResult *result) {
    size_t chunk = result->bits_per_sample / 8;
    uint64_t max_value = chunk >= 8 ? UINT64_MAX
                                    : ((1ULL << (chunk * 8)) - 1ULL);
    for (size_t i = 0; i + chunk <= result->pixels.size(); i += chunk) {
        uint64_t value = 0;
        std::memcpy(&value, result->pixels.data() + i, chunk);
        value = max_value - value;
        std::memcpy(result->pixels.data() + i, &value, chunk);
    }
}

void invert_float_pixels(CResult *result) {
    if (result->bits_per_sample == 32) {
        for (size_t i = 0; i + 4 <= result->pixels.size(); i += 4) {
            float value = 0.0F;
            std::memcpy(&value, result->pixels.data() + i, 4);
            value = 1.0F - value;
            std::memcpy(result->pixels.data() + i, &value, 4);
        }
        return;
    }
    for (size_t i = 0; i + 8 <= result->pixels.size(); i += 8) {
        double value = 0.0;
        std::memcpy(&value, result->pixels.data() + i, 8);
        value = 1.0 - value;
        std::memcpy(result->pixels.data() + i, &value, 8);
    }
}

void apply_white_is_zero(CResult *result) {
    if (result->photometric != 0 || result->samples_per_pixel != 1) {
        return;
    }
    uint32_t bits = result->bits_per_sample;
    bool uint_case = result->sample_format == 1 &&
                     (bits == 1 || bits == 2 || bits == 4 || bits == 8 ||
                      bits == 16 || bits == 32 || bits == 64);
    bool fp_case = result->sample_format == 3 && (bits == 32 || bits == 64);
    if (!uint_case && !fp_case) {
        return;
    }
    if (bits <= 8) {
        for (uint8_t &byte : result->pixels) {
            byte = static_cast<uint8_t>(~byte);
        }
        return;
    }
    if (fp_case) {
        invert_float_pixels(result);
        return;
    }
    invert_uint_pixels(result);
}

void run_rgba_pass(TIFF *tif, const CResult *result) {
    if (result->width == 0 || result->height == 0) {
        return;
    }
    __int128 count = static_cast<__int128>(result->width) * result->height;
    if (count > 4 * 1024 * 1024) {
        return;
    }
    char emsg[1024] = {0};
    if (TIFFRGBAImageOK(tif, emsg) != 1) {
        return;
    }
    std::vector<uint32_t> raster(static_cast<size_t>(count), 0);
    (void)TIFFReadRGBAImageOriented(tif, result->width, result->height,
                                    raster.data(), ORIENTATION_BOTLEFT, 0);
}

bool read_c_tags(TIFF *tif, CResult *result, ErrorCapture *capture) {
    uint32_t width = 0;
    uint32_t height = 0;
    if (!read_u32_field(tif, TIFFTAG_IMAGEWIDTH, &width) ||
        !read_u32_field(tif, TIFFTAG_IMAGELENGTH, &height) || width == 0 ||
        height == 0) {
        result->error = capture != nullptr && !capture->error.empty()
                            ? capture->error
                            : "missing dimensions";
        return false;
    }
    result->width = width;
    result->height = height;
    result->bits_per_sample =
        read_defaulted_u16(tif, TIFFTAG_BITSPERSAMPLE, 1);
    result->samples_per_pixel =
        read_defaulted_u16(tif, TIFFTAG_SAMPLESPERPIXEL, 1);
    result->compression =
        read_defaulted_u16(tif, TIFFTAG_COMPRESSION, 1);
    result->photometric =
        read_defaulted_u16(tif, TIFFTAG_PHOTOMETRIC, 1);
    result->planar_config =
        read_defaulted_u16(tif, TIFFTAG_PLANARCONFIG, 1);
    result->sample_format =
        read_defaulted_u16(tif, TIFFTAG_SAMPLEFORMAT, 1);
    result->predictor = read_defaulted_u16(tif, TIFFTAG_PREDICTOR, 1);
    result->is_tiled = TIFFIsTiled(tif) != 0 ? 1 : 0;
    return true;
}

CResult run_c_decode(const uint8_t *data, size_t size) {
    CResult result;
    ErrorCapture capture;
    MemorySource source{data, size, 0};
    TIFFOpenOptions *opts = TIFFOpenOptionsAlloc();
    if (opts == nullptr) {
        result.error = "TIFFOpenOptionsAlloc failed";
        return result;
    }
    TIFFOpenOptionsSetMaxCumulatedMemAlloc(opts, 32 * 1024 * 1024);
    TIFFOpenOptionsSetErrorHandlerExtR(opts, r1_error_handler_extr, &capture);
    TIFFOpenOptionsSetWarningHandlerExtR(opts, r1_warning_handler_extr,
                                         &capture);
    TIFF *tif = TIFFClientOpenExt("r1-memory", "r", &source, r1_mem_read,
                                  r1_mem_write, r1_mem_seek, r1_mem_close,
                                  r1_mem_size, nullptr, nullptr, opts);
    TIFFOpenOptionsFree(opts);
    if (tif == nullptr) {
        result.error = capture.error.empty() ? "TIFFClientOpenExt failed"
                                             : capture.error;
        return result;
    }
    result.opened = true;
    struct Guard {
        TIFF *tif = nullptr;
        ~Guard() {
            if (tif != nullptr) {
                TIFFClose(tif);
            }
        }
    } guard{tif};
    if (!read_c_tags(tif, &result, &capture)) {
        return result;
    }
    std::string pixel_err;
    if (!decode_c_pixels(tif, &result, &pixel_err)) {
        result.error = pixel_err.empty() ? capture.error : pixel_err;
        return result;
    }
    if (!result.pixels_skipped) {
        apply_white_is_zero(&result);
    }
    run_rgba_pass(tif, &result);
    result.ok = true;
    return result;
}

RustCopy run_rust_decode(const uint8_t *data, size_t size) {
    R1RustResult out{};
    RustCopy copy;
    copy.status = r1_rust_decode(data, size, &out);
    copy.width = out.width;
    copy.height = out.height;
    copy.bits_per_sample = out.bits_per_sample;
    copy.samples_per_pixel = out.samples_per_pixel;
    copy.compression = out.compression;
    copy.photometric = out.photometric;
    copy.planar_config = out.planar_config;
    copy.sample_format = out.sample_format;
    copy.predictor = out.predictor;
    copy.is_tiled = out.is_tiled;
    copy.total_ifds = out.total_ifds;
    if (out.pixel_data != nullptr && out.pixel_len > 0 &&
        out.pixel_len <= 64ULL * 1024 * 1024) {
        copy.pixels.assign(out.pixel_data, out.pixel_data + out.pixel_len);
    }
    r1_rust_free(&out);
    return copy;
}

std::string first_tag_mismatch(const CResult *c_result, const RustCopy *rust) {
    struct Field {
        const char *name;
        uint32_t c_value;
        uint32_t rust_value;
    };
    Field fields[] = {
        {"width", c_result->width, rust->width},
        {"height", c_result->height, rust->height},
        {"bits_per_sample", c_result->bits_per_sample,
         rust->bits_per_sample},
        {"samples_per_pixel", c_result->samples_per_pixel,
         rust->samples_per_pixel},
        {"compression", c_result->compression, rust->compression},
        {"photometric", c_result->photometric, rust->photometric},
        {"planar_config", c_result->planar_config, rust->planar_config},
        {"sample_format", c_result->sample_format, rust->sample_format},
        {"predictor", c_result->predictor, rust->predictor},
        {"is_tiled", c_result->is_tiled, rust->is_tiled},
    };
    for (const Field &field : fields) {
        if (field.c_value != field.rust_value) {
            char buffer[256];
            std::snprintf(buffer, sizeof(buffer), "tag %s c=%u rust=%u",
                          field.name, field.c_value, field.rust_value);
            return buffer;
        }
    }
    return "";
}

int64_t first_diff_offset(const std::vector<uint8_t> &a,
                          const std::vector<uint8_t> &b) {
    size_t common = a.size() < b.size() ? a.size() : b.size();
    for (size_t i = 0; i < common; ++i) {
        if (a[i] != b[i]) {
            return static_cast<int64_t>(i);
        }
    }
    if (a.size() != b.size()) {
        return static_cast<int64_t>(common);
    }
    return -1;
}

DiffOutcome classify_both_ok(const CResult *c_result, const RustCopy *rust) {
    DiffOutcome outcome;
    std::string tag_detail = first_tag_mismatch(c_result, rust);
    if (!tag_detail.empty()) {
        outcome.name = "TAG_MISMATCH";
        outcome.detail = tag_detail;
        return outcome;
    }
    if (c_result->pixels_skipped) {
        outcome.name = "MATCH";
        outcome.detail = "pixels_skipped=1 rust_pixels=" +
                         std::to_string(rust->pixels.size()) +
                         " total_ifds=" + std::to_string(rust->total_ifds);
        return outcome;
    }
    int64_t diff = first_diff_offset(c_result->pixels, rust->pixels);
    if (diff < 0) {
        outcome.name = "MATCH";
        outcome.detail = "pixels=" + std::to_string(rust->pixels.size()) +
                         " total_ifds=" + std::to_string(rust->total_ifds);
        return outcome;
    }
    outcome.name = "PIXEL_MISMATCH";
    if (c_result->pixels.size() != rust->pixels.size()) {
        outcome.detail = "pixel_len c=" +
                         std::to_string(c_result->pixels.size()) +
                         " rust=" + std::to_string(rust->pixels.size()) +
                         " first_diff=" + std::to_string(diff);
        return outcome;
    }
    outcome.detail = "first_diff=" + std::to_string(diff) + " c_byte=" +
                     std::to_string(c_result->pixels[static_cast<size_t>(diff)]) +
                     " rust_byte=" +
                     std::to_string(rust->pixels[static_cast<size_t>(diff)]);
    return outcome;
}

DiffOutcome classify(const CResult *c_result, const RustCopy *rust) {
    DiffOutcome outcome;
    if (!c_result->ok && rust->status == 2) {
        outcome = {"BOTH_ERROR", "c_error=" + c_result->error + " rust_status=2"};
        return outcome;
    }
    if (rust->status == 1) {
        outcome.name = "UNSUPPORTED_BY_RUST";
        outcome.detail = std::string("rust_status=1 c_ok=") +
                         (c_result->ok ? "1" : "0");
        return outcome;
    }
    if (c_result->ok && rust->status == 2) {
        outcome.name = "C_OK_RUST_ERROR";
        outcome.detail = "rust_status=2 c_pixels=" +
                         std::to_string(c_result->pixels.size());
        return outcome;
    }
    if (!c_result->ok && rust->status == 0) {
        outcome.name = "RUST_OK_C_ERROR";
        outcome.detail = "c_error=" + c_result->error + " rust_pixels=" +
                         std::to_string(rust->pixels.size());
        return outcome;
    }
    return classify_both_ok(c_result, rust);
}

void maybe_abort_on_diff(const DiffOutcome *outcome) {
    const char *env = std::getenv("R1_ABORT_ON_DIFF");
    if (env == nullptr || std::strcmp(env, "1") != 0) {
        return;
    }
    if (outcome->name == "C_OK_RUST_ERROR" ||
        outcome->name == "TAG_MISMATCH" ||
        outcome->name == "PIXEL_MISMATCH") {
        std::fprintf(stderr, "R1_ABORT_ON_DIFF %s %s\n", outcome->name.c_str(),
                     outcome->detail.c_str());
        std::fflush(stderr);
        std::abort();
    }
}

DiffOutcome run_one(const uint8_t *data, size_t size) {
    TIFFSetErrorHandler(r1_silent_handler);
    TIFFSetWarningHandler(r1_silent_handler);
    RustCopy rust = run_rust_decode(data, size);
    if (rust.status == -1) {
        std::fprintf(stderr, "R1 PANIC rust_status=-1 size=%zu\n", size);
        std::fflush(stderr);
        std::abort();
    }
    CResult c_result = run_c_decode(data, size);
    DiffOutcome outcome = classify(&c_result, &rust);
    outcome.detail = sanitize(outcome.detail);
    maybe_abort_on_diff(&outcome);
    return outcome;
}

bool read_file_bytes(const char *path, std::vector<uint8_t> *out) {
    FILE *file = std::fopen(path, "rb");
    if (file == nullptr) {
        return false;
    }
    uint8_t buffer[8192];
    size_t count = 0;
    while ((count = std::fread(buffer, 1, sizeof(buffer), file)) > 0) {
        out->insert(out->end(), buffer, buffer + count);
    }
    std::fclose(file);
    return true;
}

}  // namespace

extern "C" int LLVMFuzzerTestOneInput(const uint8_t *data, size_t size) {
    (void)run_one(data, size);
    return 0;
}

#ifdef R1_STANDALONE
int main(int argc, char *argv[]) {
    TIFFSetErrorHandler(r1_silent_handler);
    TIFFSetWarningHandler(r1_silent_handler);
    for (int i = 1; i < argc; ++i) {
        std::vector<uint8_t> bytes;
        if (!read_file_bytes(argv[i], &bytes)) {
            std::printf("BOTH_ERROR\t%s\tcannot_open_file\n", argv[i]);
            std::fflush(stdout);
            continue;
        }
        DiffOutcome outcome =
            run_one(bytes.empty() ? reinterpret_cast<const uint8_t *>("")
                                  : bytes.data(),
                    bytes.size());
        std::printf("%s\t%s\t%s\n", outcome.name.c_str(), argv[i],
                    outcome.detail.c_str());
        std::fflush(stdout);
    }
    return 0;
}
#endif

// R3 differential fuzzer: upstream C libtiff (via libr3_c_oracle.so,
// symbols hidden) vs the Rust libtiff.so.6 in target/release. Both sides
// run the identical C API probe (see fuzz/r3_probe.h and
// fuzz/r3_c_oracle.c) and fill R3ProbeResult; outcomes are compared and
// reported as MATCH / OPEN_DIFF / TAG_MISMATCH / SIZE_MISMATCH /
// PIXEL_MISMATCH / RGBA_DIFF / C_OK_RUST_ERROR / RUST_OK_C_ERROR.
#include <algorithm>
#include <cstdarg>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <string>
#include <system_error>
#include <vector>

#include "r3_probe.h"
#include "tiffio.h"

#ifdef R3_STANDALONE
#include <filesystem>
#endif

namespace {

constexpr uint64_t kMaxCumulatedMemAlloc = 64ULL * 1024 * 1024;
constexpr uint64_t kMaxChunkBytes = 64ULL * 1024 * 1024;
constexpr uint64_t kMaxRgbaPixels = 16ULL * 1024 * 1024;

struct MemorySource {
    const uint8_t *data;
    size_t size;
    size_t pos = 0;
};

struct ErrorCapture {
    std::string error;
    std::string warning;
};

struct DiffOutcome {
    std::string name;
    std::string detail;
};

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

void set_error(R3ProbeResult *out, const ErrorCapture *capture,
               const char *fallback) {
    const std::string &text =
        capture != nullptr && !capture->error.empty() ? capture->error
                                                      : std::string(fallback);
    std::snprintf(out->error, sizeof(out->error), "%s", text.c_str());
}

uint32_t defaulted_u16(TIFF *tif, uint32_t tag, uint32_t fallback) {
    uint16_t value = static_cast<uint16_t>(fallback);
    if (TIFFGetFieldDefaulted(tif, tag, &value) != 0) {
        return value;
    }
    return fallback;
}

unsigned char *alloc_zero(uint64_t count) {
    if (count == 0) {
        count = 1;
    }
    return static_cast<unsigned char *>(std::calloc(1, static_cast<size_t>(count)));
}

// chunk0: encoded tile 0 when tiled, encoded strip 0 otherwise.
bool read_chunk0(TIFF *tif, const R3ProbeResult *out, unsigned char **buf_out,
                 uint64_t *len_out) {
    uint64_t want = out->is_tiled != 0 ? out->tile_size : out->strip_size;
    if (want == 0 || want > kMaxChunkBytes) {
        return false;
    }
    unsigned char *buf = alloc_zero(want);
    if (buf == nullptr) {
        return false;
    }
    tmsize_t got = out->is_tiled != 0
                       ? TIFFReadEncodedTile(tif, 0, buf, static_cast<tmsize_t>(want))
                       : TIFFReadEncodedStrip(tif, 0, buf, static_cast<tmsize_t>(want));
    if (got < 0) {
        std::free(buf);
        return false;
    }
    *buf_out = buf;
    *len_out = static_cast<uint64_t>(got);
    return true;
}

void probe_scanline0(TIFF *tif, R3ProbeResult *out) {
    if (out->is_tiled != 0 || out->scanline_size == 0 ||
        out->scanline_size > kMaxChunkBytes) {
        return;
    }
    unsigned char *buf = alloc_zero(out->scanline_size);
    if (buf == nullptr) {
        return;
    }
    if (TIFFReadScanline(tif, buf, 0, 0) < 0) {
        std::free(buf);
        return;
    }
    out->scan_data = buf;
    out->scan_ok = 1;
    out->scan_len = out->scanline_size;
    out->scan_hash = r3_fnv1a64(buf, out->scan_len);
}

void probe_rgba(TIFF *tif, R3ProbeResult *out) {
    if (out->image_width == 0 || out->image_length == 0) {
        return;
    }
    __int128 pixels = static_cast<__int128>(out->image_width) *
                      static_cast<__int128>(out->image_length);
    if (pixels > static_cast<__int128>(kMaxRgbaPixels)) {
        return;
    }
    uint64_t bytes = static_cast<uint64_t>(pixels) * 4ULL;
    unsigned char *buf = alloc_zero(bytes);
    if (buf == nullptr) {
        return;
    }
    auto *raster = reinterpret_cast<uint32_t *>(buf);
    if (TIFFReadRGBAImageOriented(tif, out->image_width, out->image_length,
                                  raster, ORIENTATION_TOPLEFT, 0) == 0) {
        std::free(buf);
        return;
    }
    out->rgba_data = buf;
    out->rgba_ok = 1;
    out->rgba_len = bytes;
    out->rgba_hash = r3_fnv1a64(buf, bytes);
}

void probe_jpeg_color_mode(TIFF *tif, R3ProbeResult *out) {
    // COMPRESSION_JPEG=7, PHOTOMETRIC_YCBCR=6, tiled only.
    if (out->compression != 7 || out->photometric != 6 ||
        out->is_tiled == 0) {
        return;
    }
    if (TIFFSetField(tif, TIFFTAG_JPEGCOLORMODE, JPEGCOLORMODE_RGB) == 0) {
        return;
    }
    uint64_t want = TIFFTileSize64(tif);
    if (want == 0 || want > kMaxChunkBytes) {
        return;
    }
    unsigned char *buf = alloc_zero(want);
    if (buf == nullptr) {
        return;
    }
    tmsize_t got = TIFFReadEncodedTile(tif, 0, buf, static_cast<tmsize_t>(want));
    if (got < 0) {
        std::free(buf);
        return;
    }
    out->jcm_data = buf;
    out->jcm_len = static_cast<uint64_t>(got);
    out->jcm_ok = 1;
    out->jcm_hash = r3_fnv1a64(out->jcm_data, out->jcm_len);
}

void free_probe_buffers(R3ProbeResult *out) {
    std::free(out->chunk_data);
    std::free(out->scan_data);
    std::free(out->rgba_data);
    std::free(out->jcm_data);
    out->chunk_data = nullptr;
    out->scan_data = nullptr;
    out->rgba_data = nullptr;
    out->jcm_data = nullptr;
}

}  // namespace

extern "C" void r3_rust_silent_handler(const char *, const char *, va_list) {}

extern "C" int r3_rust_error_handler_extr(TIFF *, void *user_data,
                                         const char *module, const char *fmt,
                                         va_list ap) {
    auto *capture = static_cast<ErrorCapture *>(user_data);
    if (capture != nullptr) {
        capture_into(&capture->error, module, fmt, ap);
    }
    return 1;
}

extern "C" int r3_rust_warning_handler_extr(TIFF *, void *user_data,
                                           const char *module,
                                           const char *fmt, va_list ap) {
    auto *capture = static_cast<ErrorCapture *>(user_data);
    if (capture != nullptr) {
        capture_into(&capture->warning, module, fmt, ap);
    }
    return 1;
}

extern "C" tmsize_t r3_rust_mem_read(thandle_t handle, void *buf,
                                     tmsize_t size) {
    auto *src = static_cast<MemorySource *>(handle);
    if (src == nullptr || buf == nullptr || size <= 0 ||
        src->pos >= src->size) {
        return 0;
    }
    size_t avail = src->size - src->pos;
    size_t count =
        static_cast<size_t>(size) < avail ? static_cast<size_t>(size) : avail;
    std::memcpy(buf, src->data + src->pos, count);
    src->pos += count;
    return static_cast<tmsize_t>(count);
}

extern "C" tmsize_t r3_rust_mem_write(thandle_t, void *, tmsize_t) {
    return 0;
}

extern "C" toff_t r3_rust_mem_seek(thandle_t handle, toff_t off, int whence) {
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
    __int128 next = static_cast<__int128>(base) + static_cast<__int128>(static_cast<int64_t>(off));
    if (next < 0 || next > static_cast<__int128>(SIZE_MAX)) {
        return static_cast<toff_t>(-1);
    }
    src->pos = static_cast<size_t>(next);
    return static_cast<toff_t>(next);
}

extern "C" int r3_rust_mem_close(thandle_t) { return 1; }

extern "C" toff_t r3_rust_mem_size(thandle_t handle) {
    auto *src = static_cast<MemorySource *>(handle);
    return src == nullptr ? 0 : static_cast<toff_t>(src->size);
}

namespace {

// The Rust-side probe: identical sequence to r3_c_probe in the oracle,
// but using the TIFF* symbols bound to target/release/libtiff.so.
int32_t run_rust_probe(const uint8_t *data, size_t size, R3ProbeResult *out) {
    std::memset(out, 0, sizeof(*out));
    out->status = R3_STATUS_INTERNAL_ERROR;
    if (data == nullptr && size > 0) {
        out->status = R3_STATUS_OPEN_ERROR;
        std::snprintf(out->error, sizeof(out->error), "%s", "null data");
        return out->status;
    }
    ErrorCapture capture;
    MemorySource source{data, size, 0};
    TIFFOpenOptions *opts = TIFFOpenOptionsAlloc();
    if (opts == nullptr) {
        std::snprintf(out->error, sizeof(out->error), "%s",
                      "TIFFOpenOptionsAlloc failed");
        return out->status;
    }
    TIFFOpenOptionsSetMaxCumulatedMemAlloc(
        opts, static_cast<tmsize_t>(kMaxCumulatedMemAlloc));
    TIFFOpenOptionsSetErrorHandlerExtR(opts, r3_rust_error_handler_extr,
                                       &capture);
    TIFFOpenOptionsSetWarningHandlerExtR(opts, r3_rust_warning_handler_extr,
                                         &capture);
    TIFF *tif = TIFFClientOpenExt("r3-memory", "r", &source,
                                  r3_rust_mem_read, r3_rust_mem_write,
                                  r3_rust_mem_seek, r3_rust_mem_close,
                                  r3_rust_mem_size, nullptr, nullptr, opts);
    TIFFOpenOptionsFree(opts);
    if (tif == nullptr) {
        out->status = R3_STATUS_OPEN_ERROR;
        set_error(out, &capture, "TIFFClientOpenExt failed");
        return out->status;
    }
    out->ndirs = TIFFNumberOfDirectories(tif);
    uint32_t width = 0;
    uint32_t height = 0;
    if (TIFFGetField(tif, TIFFTAG_IMAGEWIDTH, &width) == 0 ||
        TIFFGetField(tif, TIFFTAG_IMAGELENGTH, &height) == 0 || width == 0 ||
        height == 0) {
        out->status = R3_STATUS_TAG_ERROR;
        set_error(out, &capture, "missing dimensions");
        TIFFClose(tif);
        return out->status;
    }
    out->image_width = width;
    out->image_length = height;
    out->bits_per_sample = defaulted_u16(tif, TIFFTAG_BITSPERSAMPLE, 1);
    out->samples_per_pixel = defaulted_u16(tif, TIFFTAG_SAMPLESPERPIXEL, 1);
    out->compression = defaulted_u16(tif, TIFFTAG_COMPRESSION, 1);
    out->photometric = defaulted_u16(tif, TIFFTAG_PHOTOMETRIC, 1);
    out->planar_config = defaulted_u16(tif, TIFFTAG_PLANARCONFIG, 1);
    out->sample_format = defaulted_u16(tif, TIFFTAG_SAMPLEFORMAT, 1);
    out->predictor = defaulted_u16(tif, TIFFTAG_PREDICTOR, 1);
    out->is_tiled = TIFFIsTiled(tif) != 0 ? 1 : 0;
    out->scanline_size = TIFFScanlineSize64(tif);
    out->strip_size = TIFFStripSize64(tif);
    out->tile_size = TIFFTileSize64(tif);
    out->status = R3_STATUS_OK;
    probe_scanline0(tif, out);
    TIFFSetDirectory(tif, 0);
    if (read_chunk0(tif, out, &out->chunk_data, &out->chunk_len)) {
        out->chunk_ok = 1;
        out->chunk_hash = r3_fnv1a64(out->chunk_data, out->chunk_len);
    }
    probe_rgba(tif, out);
    probe_jpeg_color_mode(tif, out);
    TIFFClose(tif);
    return out->status;
}

std::string first_tag_mismatch(const R3ProbeResult *c_res,
                               const R3ProbeResult *rust) {
    struct Field {
        const char *name;
        uint32_t c_value;
        uint32_t rust_value;
    };
    const bool pred_codec =
        c_res->compression == 5 || c_res->compression == 8 ||
        c_res->compression == 32946 || c_res->compression == 50000;
    const Field fields[] = {
        {"ndirs", c_res->ndirs, rust->ndirs},
        {"image_width", c_res->image_width, rust->image_width},
        {"image_length", c_res->image_length, rust->image_length},
        {"bits_per_sample", c_res->bits_per_sample,
         rust->bits_per_sample},
        {"samples_per_pixel", c_res->samples_per_pixel,
         rust->samples_per_pixel},
        {"compression", c_res->compression, rust->compression},
        {"photometric", c_res->photometric, rust->photometric},
        {"planar_config", c_res->planar_config, rust->planar_config},
        {"sample_format", c_res->sample_format, rust->sample_format},
        {"is_tiled", c_res->is_tiled, rust->is_tiled},
    };
    if (pred_codec && c_res->predictor != rust->predictor) {
        char buffer[256];
        std::snprintf(buffer, sizeof(buffer), "tag predictor c=%u rust=%u",
                      c_res->predictor, rust->predictor);
        return buffer;
    }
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

std::string first_size_mismatch(const R3ProbeResult *c_res,
                                const R3ProbeResult *rust) {
    struct Field {
        const char *name;
        uint64_t c_value;
        uint64_t rust_value;
    };
    const Field fields[] = {
        {"scanline_size", c_res->scanline_size, rust->scanline_size},
        {"strip_size", c_res->strip_size, rust->strip_size},
        {"tile_size", c_res->tile_size, rust->tile_size},
    };
    for (const Field &field : fields) {
        if (field.c_value != field.rust_value) {
            char buffer[256];
            std::snprintf(buffer, sizeof(buffer), "size %s c=%llu rust=%llu",
                          field.name,
                          static_cast<unsigned long long>(field.c_value),
                          static_cast<unsigned long long>(field.rust_value));
            return buffer;
        }
    }
    return "";
}

int64_t first_buffer_diff(const unsigned char *a, uint64_t a_len,
                          const unsigned char *b, uint64_t b_len) {
    if (a == nullptr || b == nullptr) {
        return a_len == b_len ? -1 : 0;
    }
    uint64_t common = a_len < b_len ? a_len : b_len;
    for (uint64_t i = 0; i < common; ++i) {
        if (a[i] != b[i]) {
            return static_cast<int64_t>(i);
        }
    }
    return a_len == b_len ? -1 : static_cast<int64_t>(common);
}

bool probe_bytes_differ(int32_t c_ok, uint64_t c_len, uint64_t c_hash,
                        int32_t rust_ok, uint64_t rust_len,
                        uint64_t rust_hash) {
    return c_ok != rust_ok || c_len != rust_len || c_hash != rust_hash;
}

std::string byte_probe_detail(const char *label, int32_t c_ok, uint64_t c_len,
                              uint64_t c_hash, const unsigned char *c_data,
                              int32_t rust_ok, uint64_t rust_len,
                              uint64_t rust_hash,
                              const unsigned char *rust_data) {
    int64_t diff = first_buffer_diff(c_data, c_len, rust_data, rust_len);
    char buffer[512];
    std::snprintf(
        buffer, sizeof(buffer),
        "%s c_ok=%d rust_ok=%d c_len=%llu rust_len=%llu "
        "c_hash=%016llx rust_hash=%016llx first_diff=%lld",
        label, c_ok, rust_ok,
        static_cast<unsigned long long>(c_len),
        static_cast<unsigned long long>(rust_len),
        static_cast<unsigned long long>(c_hash),
        static_cast<unsigned long long>(rust_hash),
        static_cast<long long>(diff));
    return buffer;
}

DiffOutcome classify_both_ok(const R3ProbeResult *c_res,
                             const R3ProbeResult *rust) {
    DiffOutcome outcome;
    std::string tag_detail = first_tag_mismatch(c_res, rust);
    if (!tag_detail.empty()) {
        outcome.name = "TAG_MISMATCH";
        outcome.detail = tag_detail;
        return outcome;
    }
    std::string size_detail = first_size_mismatch(c_res, rust);
    if (!size_detail.empty()) {
        outcome.name = "SIZE_MISMATCH";
        outcome.detail = size_detail;
        return outcome;
    }
    if (probe_bytes_differ(c_res->chunk_ok, c_res->chunk_len, c_res->chunk_hash,
                           rust->chunk_ok, rust->chunk_len,
                           rust->chunk_hash)) {
        outcome.name = "PIXEL_MISMATCH";
        outcome.detail = byte_probe_detail(
            "chunk", c_res->chunk_ok, c_res->chunk_len, c_res->chunk_hash,
            c_res->chunk_data, rust->chunk_ok, rust->chunk_len,
            rust->chunk_hash, rust->chunk_data);
        return outcome;
    }
    if (probe_bytes_differ(c_res->scan_ok, c_res->scan_len, c_res->scan_hash,
                           rust->scan_ok, rust->scan_len, rust->scan_hash)) {
        outcome.name = "PIXEL_MISMATCH";
        outcome.detail = byte_probe_detail(
            "scan", c_res->scan_ok, c_res->scan_len, c_res->scan_hash,
            c_res->scan_data, rust->scan_ok, rust->scan_len, rust->scan_hash,
            rust->scan_data);
        return outcome;
    }
    if (probe_bytes_differ(c_res->rgba_ok, c_res->rgba_len, c_res->rgba_hash,
                           rust->rgba_ok, rust->rgba_len, rust->rgba_hash)) {
        outcome.name = "RGBA_DIFF";
        outcome.detail = byte_probe_detail(
            "rgba", c_res->rgba_ok, c_res->rgba_len, c_res->rgba_hash,
            c_res->rgba_data, rust->rgba_ok, rust->rgba_len, rust->rgba_hash,
            rust->rgba_data);
        return outcome;
    }
    if (probe_bytes_differ(c_res->jcm_ok, c_res->jcm_len, c_res->jcm_hash,
                           rust->jcm_ok, rust->jcm_len, rust->jcm_hash)) {
        outcome.name = "PIXEL_MISMATCH";
        outcome.detail = byte_probe_detail(
            "jcm", c_res->jcm_ok, c_res->jcm_len, c_res->jcm_hash,
            c_res->jcm_data, rust->jcm_ok, rust->jcm_len, rust->jcm_hash,
            rust->jcm_data);
        return outcome;
    }
    char buffer[256];
    std::snprintf(buffer, sizeof(buffer),
                  "ndirs=%u size=%ux%u chunk_len=%llu scan_len=%llu "
                  "rgba_len=%llu jcm_ok=%d",
                  c_res->ndirs, c_res->image_width, c_res->image_length,
                  static_cast<unsigned long long>(c_res->chunk_len),
                  static_cast<unsigned long long>(c_res->scan_len),
                  static_cast<unsigned long long>(c_res->rgba_len),
                  c_res->jcm_ok);
    outcome.name = "MATCH";
    outcome.detail = buffer;
    return outcome;
}

DiffOutcome classify(const R3ProbeResult *c_res, const R3ProbeResult *rust) {
    DiffOutcome outcome;
    bool c_ok = c_res->status == R3_STATUS_OK;
    bool rust_ok = rust->status == R3_STATUS_OK;
    if (!c_ok && !rust_ok) {
        if (c_res->status == rust->status) {
            outcome.name = "MATCH";
            outcome.detail = "both_error status=" +
                             std::to_string(c_res->status) +
                             " c_error=" + std::string(c_res->error) +
                             " rust_error=" + std::string(rust->error);
        } else {
            outcome.name = "OPEN_DIFF";
            outcome.detail = "c_status=" + std::to_string(c_res->status) +
                             " rust_status=" + std::to_string(rust->status) +
                             " c_error=" + std::string(c_res->error) +
                             " rust_error=" + std::string(rust->error);
        }
        return outcome;
    }
    if (c_ok && !rust_ok) {
        outcome.name = "C_OK_RUST_ERROR";
        outcome.detail = "c_status=0 rust_status=" +
                         std::to_string(rust->status) +
                         " rust_error=" + std::string(rust->error);
        return outcome;
    }
    if (!c_ok && rust_ok) {
        outcome.name = "RUST_OK_C_ERROR";
        outcome.detail = "rust_status=0 c_status=" +
                         std::to_string(c_res->status) +
                         " c_error=" + std::string(c_res->error);
        return outcome;
    }
    return classify_both_ok(c_res, rust);
}

DiffOutcome run_one(const uint8_t *data, size_t size) {
    TIFFSetErrorHandler(r3_rust_silent_handler);
    TIFFSetWarningHandler(r3_rust_silent_handler);
    R3ProbeResult c_res;
    R3ProbeResult rust_res;
    (void)r3_c_probe(data, size, &c_res);
    (void)run_rust_probe(data, size, &rust_res);
    DiffOutcome outcome = classify(&c_res, &rust_res);
    r3_c_probe_free(&c_res);
    free_probe_buffers(&rust_res);
    outcome.detail = sanitize(outcome.detail);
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

#ifdef R3_STANDALONE
bool has_tiff_extension(const std::string &path) {
    std::string lower = path;
    std::transform(lower.begin(), lower.end(), lower.begin(),
                   [](unsigned char ch) { return static_cast<char>(std::tolower(ch)); });
    auto ends_with = [&lower](const char *suffix) {
        size_t n = std::strlen(suffix);
        return lower.size() >= n && lower.compare(lower.size() - n, n, suffix) == 0;
    };
    return ends_with(".tif") || ends_with(".tiff");
}

void collect_paths(const char *arg, std::vector<std::string> *out) {
    namespace fs = std::filesystem;
    std::error_code ec;
    fs::path root(arg);
    if (!fs::is_directory(root, ec)) {
        out->push_back(arg);
        return;
    }
    std::vector<std::string> found;
    for (const auto &entry : fs::recursive_directory_iterator(root, ec)) {
        std::error_code entry_ec;
        if (!entry.is_regular_file(entry_ec)) {
            continue;
        }
        std::string path = entry.path().string();
        if (has_tiff_extension(path)) {
            found.push_back(path);
        }
    }
    std::sort(found.begin(), found.end());
    out->insert(out->end(), found.begin(), found.end());
}
#endif

}  // namespace

extern "C" int LLVMFuzzerTestOneInput(const uint8_t *data, size_t size) {
    (void)run_one(data, size);
    return 0;
}

#ifdef R3_STANDALONE
int main(int argc, char *argv[]) {
    if (argc < 2) {
        std::fprintf(stderr,
                     "usage: %s <file-or-directory> [more paths...]\n",
                     argv[0]);
        return 2;
    }
    TIFFSetErrorHandler(r3_rust_silent_handler);
    TIFFSetWarningHandler(r3_rust_silent_handler);
    std::vector<std::string> paths;
    for (int i = 1; i < argc; ++i) {
        collect_paths(argv[i], &paths);
    }
    for (const std::string &path : paths) {
        std::vector<uint8_t> bytes;
        if (!read_file_bytes(path.c_str(), &bytes)) {
            std::printf("BOTH_ERROR\t%s\tcannot_open_file\n", path.c_str());
            std::fflush(stdout);
            continue;
        }
        const uint8_t *ptr = bytes.empty()
                                 ? reinterpret_cast<const uint8_t *>("")
                                 : bytes.data();
        DiffOutcome outcome = run_one(ptr, bytes.size());
        std::printf("%s\t%s\t%s\n", outcome.name.c_str(), path.c_str(),
                    outcome.detail.c_str());
        std::fflush(stdout);
    }
    return 0;
}
#endif

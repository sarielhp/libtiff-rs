// R5 stateful differential fuzzer.
//
// Both the C oracle (fuzz/r5_stateful_oracle.c, upstream C libtiff) and this
// translation unit (Rust libtiff) compile the same fuzz/r5_program.h, so
// every TIFF* call below resolves to the respective backend. The two
// R5Outcome summaries are then compared field by field.
//
// Build a libFuzzer binary without extra defines, or a standalone
// `r5_diff_runner` with -DR5_STANDALONE (mirroring r3_diff_fuzzer.cc).

#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <string>

#include "r5_stateful.h"
#include "r5_program.h"

#ifdef R5_STANDALONE
#include <algorithm>
#include <cctype>
#include <filesystem>
#include <system_error>
#include <vector>
#endif

namespace {

struct R5Diff {
    const char *name;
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

// Run the shared program against the Rust libtiff symbols.
int32_t run_rust_exec(const uint8_t *ops, size_t len, R5Outcome *out) {
    if (out == nullptr) {
        return -1;
    }
    std::memset(out, 0, sizeof(*out));
    return execute_program(ops, len, out);
}

bool outcomes_differ(const R5Outcome &a, const R5Outcome &b) {
    uint32_t n;
    uint32_t i;

    if (a.open_ok != b.open_ok || a.reopen_ok != b.reopen_ok) {
        return true;
    }
    if (a.ndirs != b.ndirs) {
        return true;
    }
    n = a.ndirs < b.ndirs ? a.ndirs : b.ndirs;
    if (n > static_cast<uint32_t>(R5_MAX_DIRS)) {
        n = static_cast<uint32_t>(R5_MAX_DIRS);
    }
    for (i = 0; i < n; ++i) {
        if (a.widths[i] != b.widths[i] || a.heights[i] != b.heights[i] ||
            a.comps[i] != b.comps[i] ||
            a.pixel_hashes[i] != b.pixel_hashes[i]) {
            return true;
        }
    }
    if (a.final_len != b.final_len) {
        return true;
    }
    return false;
}

// Human-readable first difference, used by the standalone comparison summary.
std::string first_mismatch(const R5Outcome &c, const R5Outcome &r) {
    char buffer[256];
    uint32_t n;
    uint32_t i;

    if (c.open_ok != r.open_ok) {
        std::snprintf(buffer, sizeof(buffer), "open c=%d r=%d",
                      static_cast<int>(c.open_ok), static_cast<int>(r.open_ok));
        return buffer;
    }
    if (c.reopen_ok != r.reopen_ok) {
        std::snprintf(buffer, sizeof(buffer), "reopen c=%d r=%d",
                      static_cast<int>(c.reopen_ok),
                      static_cast<int>(r.reopen_ok));
        return buffer;
    }
    if (c.ndirs != r.ndirs) {
        std::snprintf(buffer, sizeof(buffer), "ndirs c=%u r=%u",
                      static_cast<unsigned>(c.ndirs),
                      static_cast<unsigned>(r.ndirs));
        return buffer;
    }
    n = c.ndirs < r.ndirs ? c.ndirs : r.ndirs;
    if (n > static_cast<uint32_t>(R5_MAX_DIRS)) {
        n = static_cast<uint32_t>(R5_MAX_DIRS);
    }
    for (i = 0; i < n; ++i) {
        if (c.widths[i] != r.widths[i]) {
            std::snprintf(buffer, sizeof(buffer), "dir%u width c=%u r=%u",
                          static_cast<unsigned>(i),
                          static_cast<unsigned>(c.widths[i]),
                          static_cast<unsigned>(r.widths[i]));
            return buffer;
        }
        if (c.heights[i] != r.heights[i]) {
            std::snprintf(buffer, sizeof(buffer), "dir%u height c=%u r=%u",
                          static_cast<unsigned>(i),
                          static_cast<unsigned>(c.heights[i]),
                          static_cast<unsigned>(r.heights[i]));
            return buffer;
        }
        if (c.comps[i] != r.comps[i]) {
            std::snprintf(buffer, sizeof(buffer), "dir%u comp c=%u r=%u",
                          static_cast<unsigned>(i),
                          static_cast<unsigned>(c.comps[i]),
                          static_cast<unsigned>(r.comps[i]));
            return buffer;
        }
        if (c.pixel_hashes[i] != r.pixel_hashes[i]) {
            std::snprintf(buffer, sizeof(buffer),
                          "dir%u hash c=%016llx r=%016llx",
                          static_cast<unsigned>(i),
                          static_cast<unsigned long long>(c.pixel_hashes[i]),
                          static_cast<unsigned long long>(r.pixel_hashes[i]));
            return buffer;
        }
    }
    if (c.final_len != r.final_len) {
        std::snprintf(buffer, sizeof(buffer), "len c=%llu r=%llu",
                      static_cast<unsigned long long>(c.final_len),
                      static_cast<unsigned long long>(r.final_len));
        return buffer;
    }
    return "outcomes differ";
}

// A divergence is fatal only when neither side reported an error, so benign
// differences from deliberately invalid tag sequences never trip the fuzzer.
bool is_fatal(const R5Outcome &c, const R5Outcome &r) {
    if (c.open_ok != r.open_ok && (c.had_error == 0 || r.had_error == 0)) {
        return true;
    }
    if (c.reopen_ok != r.reopen_ok &&
        (c.had_error == 0 || r.had_error == 0)) {
        return true;
    }
    if (c.had_error == 0 && r.had_error == 0 && c.final_len > 0 &&
        r.final_len > 0 && c.reopen_ok != 0 && r.reopen_ok != 0 &&
        outcomes_differ(c, r)) {
        return true;
    }
    return false;
}

R5Diff classify(const R5Outcome &c, const R5Outcome &r) {
    R5Diff diff;
    char buffer[512];

    if (outcomes_differ(c, r)) {
        diff.name = "DIFF";
        std::snprintf(
            buffer, sizeof(buffer),
            "open c=%d r=%d reopen c=%d r=%d ndirs c=%u r=%u "
            "len c=%llu r=%llu err c=%d r=%d",
            static_cast<int>(c.open_ok), static_cast<int>(r.open_ok),
            static_cast<int>(c.reopen_ok), static_cast<int>(r.reopen_ok),
            static_cast<unsigned>(c.ndirs), static_cast<unsigned>(r.ndirs),
            static_cast<unsigned long long>(c.final_len),
            static_cast<unsigned long long>(r.final_len),
            static_cast<int>(c.had_error), static_cast<int>(r.had_error));
        diff.detail = sanitize(first_mismatch(c, r) + " | " + buffer);
    } else {
        diff.name = "MATCH";
        std::snprintf(buffer, sizeof(buffer), "ndirs=%u len=%llu err=%d",
                      static_cast<unsigned>(c.ndirs),
                      static_cast<unsigned long long>(c.final_len),
                      static_cast<int>(c.had_error));
        diff.detail = sanitize(buffer);
    }
    return diff;
}

R5Diff run_one(const uint8_t *data, size_t size, bool *fatal_out) {
    R5Outcome c_out;
    R5Outcome r_out;
    int32_t c_rc;
    int32_t r_rc;

    std::memset(&c_out, 0, sizeof(c_out));
    std::memset(&r_out, 0, sizeof(r_out));
    c_rc = r5_c_exec(data, size, &c_out);
    r_rc = run_rust_exec(data, size, &r_out);
    if (fatal_out != nullptr) {
        *fatal_out = c_rc != r_rc || is_fatal(c_out, r_out);
    }
    return classify(c_out, r_out);
}

#ifdef R5_STANDALONE

bool read_file_bytes(const char *path, std::vector<uint8_t> *out) {
    FILE *file = std::fopen(path, "rb");
    uint8_t buffer[8192];
    size_t count;
    if (file == nullptr) {
        return false;
    }
    while ((count = std::fread(buffer, 1, sizeof(buffer), file)) > 0) {
        out->insert(out->end(), buffer, buffer + count);
    }
    std::fclose(file);
    return true;
}

bool has_tiff_extension(const std::string &path) {
    std::string lower = path;
    std::transform(lower.begin(), lower.end(), lower.begin(),
                   [](unsigned char ch) {
                       return static_cast<char>(std::tolower(ch));
                   });
    auto ends_with = [&lower](const char *suffix) {
        size_t n = std::strlen(suffix);
        return lower.size() >= n &&
               lower.compare(lower.size() - n, n, suffix) == 0;
    };
    return ends_with(".tif") || ends_with(".tiff") || ends_with(".bin");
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

#endif  // R5_STANDALONE

}  // namespace

extern "C" int LLVMFuzzerTestOneInput(const uint8_t *data, size_t size) {
    bool fatal = false;
    R5Diff diff = run_one(data, size, &fatal);
    if (fatal) {
        std::fprintf(stderr, "[r5] fatal divergence: %s %s\n", diff.name,
                     diff.detail.c_str());
        std::fflush(stderr);
        __builtin_trap();
    }
    return 0;
}

#ifdef R5_STANDALONE
int main(int argc, char *argv[]) {
    if (argc < 2) {
        std::fprintf(stderr, "usage: %s <file-or-directory> [more...]\n",
                     argv[0]);
        return 2;
    }
    std::vector<std::string> paths;
    for (int i = 1; i < argc; ++i) {
        collect_paths(argv[i], &paths);
    }
    for (const std::string &path : paths) {
        std::vector<uint8_t> bytes;
        if (!read_file_bytes(path.c_str(), &bytes)) {
            std::printf("READ_ERROR\t%s\n", path.c_str());
            std::fflush(stdout);
            continue;
        }
        const uint8_t *ptr = bytes.empty()
                                 ? reinterpret_cast<const uint8_t *>("")
                                 : bytes.data();
        bool fatal = false;
        R5Diff diff = run_one(ptr, bytes.size(), &fatal);
        std::printf("%s\t%s\t%s\t%s\n", diff.name, fatal ? "FATAL" : "ok",
                    path.c_str(), diff.detail.c_str());
        std::fflush(stdout);
    }
    return 0;
}
#endif  // R5_STANDALONE

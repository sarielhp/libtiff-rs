#include "tiffio.hxx"

#include <cstdio>
#include <cstring>
#include <istream>
#include <memory>
#include <ostream>

namespace {

struct InputStreamState {
    std::istream *stream;
    std::ios::pos_type start_pos;
};

struct OutputStreamState {
    std::ostream *stream;
    std::ios::pos_type start_pos;
};

bool to_off_type(uint64_t value, std::ios::off_type &out) {
    out = static_cast<std::ios::off_type>(value);
    return static_cast<uint64_t>(out) == value;
}

std::ios_base::seekdir to_seekdir(int whence) {
    switch (whence) {
        case SEEK_CUR:
            return std::ios::cur;
        case SEEK_END:
            return std::ios::end;
        case SEEK_SET:
        default:
            return std::ios::beg;
    }
}

extern "C" tmsize_t stream_os_read(thandle_t, void *, tmsize_t) {
    return 0;
}

extern "C" tmsize_t stream_is_read(thandle_t fd, void *buf, tmsize_t size) {
    auto *state = reinterpret_cast<InputStreamState *>(fd);
    std::streamsize req = size;
    if (static_cast<tmsize_t>(req) != size || req < 0) {
        return static_cast<tmsize_t>(-1);
    }
    state->stream->read(static_cast<char *>(buf), req);
    return static_cast<tmsize_t>(state->stream->gcount());
}

extern "C" tmsize_t stream_os_write(thandle_t fd, void *buf, tmsize_t size) {
    auto *state = reinterpret_cast<OutputStreamState *>(fd);
    std::ostream *os = state->stream;
    std::streamsize req = size;
    if (static_cast<tmsize_t>(req) != size || req < 0) {
        return static_cast<tmsize_t>(-1);
    }
    const std::ios::pos_type before = os->tellp();
    if (before < 0) {
        return static_cast<tmsize_t>(-1);
    }
    os->write(static_cast<const char *>(buf), req);
    if (os->fail()) {
        return static_cast<tmsize_t>(-1);
    }
    const std::ios::pos_type after = os->tellp();
    if (after < before) {
        return static_cast<tmsize_t>(-1);
    }
    return static_cast<tmsize_t>(after - before);
}

extern "C" tmsize_t stream_is_write(thandle_t, void *, tmsize_t) {
    return 0;
}

bool extend_ostream_to(OutputStreamState *state, std::ostream *os, uint64_t off,
                       int whence) {
    const std::ios::iostate saved = os->rdstate();
    os->clear(saved & ~std::ios::failbit);

    std::ios::pos_type origin = state->start_pos;
    if (whence == SEEK_CUR) {
        origin = os->tellp();
    } else if (whence == SEEK_END) {
        os->seekp(0, std::ios::end);
        origin = os->tellp();
    }
    os->clear(saved);

    if (origin < 0) {
        return false;
    }
    const uint64_t target = static_cast<uint64_t>(origin) + off;
    if (target <= static_cast<uint64_t>(state->start_pos)) {
        return false;
    }

    os->clear(saved & ~std::ios::failbit);
    os->seekp(0, std::ios::end);
    const std::ios::pos_type end_pos = os->tellp();
    if (end_pos < 0 || static_cast<uint64_t>(end_pos) > target) {
        return false;
    }
    const uint64_t pad = target - static_cast<uint64_t>(end_pos);
    for (uint64_t i = 0; i < pad; ++i) {
        os->put('\0');
    }
    std::ios::off_type seek_target = 0;
    if (!to_off_type(target, seek_target)) {
        return false;
    }
    os->seekp(seek_target, std::ios::beg);
    return !os->fail();
}

extern "C" uint64_t stream_os_seek(thandle_t fd, uint64_t off, int whence) {
    auto *state = reinterpret_cast<OutputStreamState *>(fd);
    std::ostream *os = state->stream;
    if (os->fail()) {
        return static_cast<uint64_t>(-1);
    }

    uint64_t raw = off;
    if (whence == SEEK_SET) {
        if (state->start_pos < 0) {
            return static_cast<uint64_t>(-1);
        }
        raw = static_cast<uint64_t>(state->start_pos) + off;
    }
    std::ios::off_type offset = 0;
    if (!to_off_type(raw, offset) || (whence == SEEK_SET && offset < 0)) {
        return static_cast<uint64_t>(-1);
    }
    os->seekp(offset, to_seekdir(whence));

    if (os->fail() && !extend_ostream_to(state, os, off, whence)) {
        return static_cast<uint64_t>(-1);
    }
    const std::ios::pos_type pos = os->tellp();
    if (pos < 0) {
        return static_cast<uint64_t>(-1);
    }
    return static_cast<uint64_t>(pos - state->start_pos);
}

extern "C" uint64_t stream_is_seek(thandle_t fd, uint64_t off, int whence) {
    auto *state = reinterpret_cast<InputStreamState *>(fd);
    std::istream *is = state->stream;

    uint64_t raw = off;
    if (whence == SEEK_SET) {
        if (state->start_pos < 0) {
            return static_cast<uint64_t>(-1);
        }
        raw = static_cast<uint64_t>(state->start_pos) + off;
    }
    std::ios::off_type offset = 0;
    if (!to_off_type(raw, offset) || (whence == SEEK_SET && offset < 0)) {
        return static_cast<uint64_t>(-1);
    }
    is->seekg(offset, to_seekdir(whence));
    if (is->fail()) {
        return static_cast<uint64_t>(-1);
    }
    return static_cast<uint64_t>(is->tellg() - state->start_pos);
}

extern "C" uint64_t stream_os_size(thandle_t fd) {
    auto *state = reinterpret_cast<OutputStreamState *>(fd);
    std::ostream *os = state->stream;
    const std::ios::pos_type cur = os->tellp();
    os->seekp(0, std::ios::end);
    const std::ios::pos_type end_pos = os->tellp();
    os->seekp(cur);
    if (end_pos < state->start_pos) {
        return 0;
    }
    return static_cast<uint64_t>(end_pos - state->start_pos);
}

extern "C" uint64_t stream_is_size(thandle_t fd) {
    auto *state = reinterpret_cast<InputStreamState *>(fd);
    std::istream *is = state->stream;
    const std::ios::pos_type cur = is->tellg();
    is->seekg(0, std::ios::end);
    const std::ios::pos_type end_pos = is->tellg();
    is->seekg(cur);
    if (end_pos < state->start_pos) {
        return 0;
    }
    return static_cast<uint64_t>(end_pos - state->start_pos);
}

extern "C" int stream_os_close(thandle_t fd) {
    delete reinterpret_cast<OutputStreamState *>(fd);
    return 0;
}

extern "C" int stream_is_close(thandle_t fd) {
    delete reinterpret_cast<InputStreamState *>(fd);
    return 0;
}

extern "C" int stream_dummy_map(thandle_t, void **, toff_t *) {
    return 0;
}

extern "C" void stream_dummy_unmap(thandle_t, void *, toff_t) {}

}  // namespace

TIFF *TIFFStreamOpen(const char *name, std::ostream *os) {
    if (!os) {
        return nullptr;
    }
    if (!os->fail() && static_cast<std::streamoff>(os->tellp()) < 0) {
        *os << '\0';
        os->seekp(0);
    }
    auto state = std::make_unique<OutputStreamState>();
    state->stream = os;
    state->start_pos = os->tellp();
    TIFF *tif = TIFFClientOpen(
        name, "wm", reinterpret_cast<thandle_t>(state.get()), stream_os_read,
        stream_os_write, stream_os_seek, stream_os_close, stream_os_size,
        stream_dummy_map, stream_dummy_unmap);
    if (tif) {
        state.release();
    }
    return tif;
}

TIFF *TIFFStreamOpen(const char *name, std::istream *is) {
    if (!is) {
        return nullptr;
    }
    auto state = std::make_unique<InputStreamState>();
    state->stream = is;
    state->start_pos = is->tellg();
    TIFF *tif = TIFFClientOpen(
        name, "rm", reinterpret_cast<thandle_t>(state.get()), stream_is_read,
        stream_is_write, stream_is_seek, stream_is_close, stream_is_size,
        stream_dummy_map, stream_dummy_unmap);
    if (tif) {
        state.release();
    }
    return tif;
}

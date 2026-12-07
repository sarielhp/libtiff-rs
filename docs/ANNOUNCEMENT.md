# Replacing `libtiff.so.6` in Rust Without Rewriting Callers

Parsing untrusted TIFF files in C remains one of the sharpest memory-safety liabilities across document, imaging, and GIS stacks (`Pillow`, `ImageMagick`, `GDAL`, `Ghostscript`, `Poppler`, `Qt`). While pure-Rust decoders like `image-tiff` exist, existing C/C++/Python ecosystems cannot adopt them without rewriting every caller off `libtiff`'s C ABI (`TIFFOpen`, `TIFFGetField` borrowed pointers, `TIFFSetTagExtender`, custom directories, and `TIFFReadRGBAImage`).

`libtiff-rs` is an ABI-compatible drop-in replacement for `/usr/lib/x86_64-linux-gnu/libtiff.so.6` (matching `4.7.2`), `libtiff.a`, and `libtiffxx.so.6`.

## Key Engineering Results

- **Try any existing Linux app in one command (`LD_PRELOAD`):**
  ```bash
  ruby tools/package.rb --prefix /tmp/libtiff-rs
  LD_PRELOAD=/tmp/libtiff-rs/lib/libtiff.so.6 python3 your_pillow_app.py
  ```
- **Exact ABI & Header Parity:** `204/204` dynamic function symbols across `LIBTIFF_4.0`–`LIBTIFF_4.7.2` (with zero external C codec `DT_NEEDED` libraries — only `libgcc_s`, `libm`, `libc`, and `ld-linux`), plus `2/2` `libtiffxx` C++ `TIFFStreamOpen` symbols (`LIBTIFFXX_4.0`), `libtiff-4.pc`, CMake `TIFF::TIFF` / `TIFF::CXX`, and `.deb` packaging.
- **20 Codecs Verified Bidirectionally Against C:** Includes pure-Rust ISO JBIG T.82, LZMA2, LERC (`none`/`deflate`/`zstd` + `NaN` masks), PixarLog, SGILog/SGILog24, Group 3/4 Fax (`FILLBITS` / 2D), ZSTD, WebP, JPEG, LZW, Deflate (`zlib-rs`), PackBits, NeXT, and ThunderScan. Legacy `OJPEG (6)` and retired CLI utilities are excluded by policy.
- **Measured Against Real Ecosystem Workloads:** Passed unmodified `libgeotiff`, `GDAL` (`GDALBuildOverviews`, `Float32` `Deflate`/`LERC`, `ZSTD` `BigTIFF`), `Ghostscript` (`12` TIFF devices), `Qt6`, `ImageMagick`, `Poppler`, `Pillow`, and upstream `tiffinfo`/`tiffcp`/`tiffset`/`tiff2rgba`, plus `48/48` CVE PoCs safe, `430,582` OSS-Fuzz runs with zero crashes/OOMs, and `23` upstream `v4.6`–`v4.7.2` MR reproducers.
- **Honest Safety Boundary:** `crates/tiff-core` (`17,094` LOC) compiles under `#![forbid(unsafe_code)]`; `unsafe` pointer conversions live strictly inside the `7,277`-line `crates/tiff-ffi` ABI shim plus `crates/trampoline.c` (`va_list` forwarding) and `crates/tiff-ffi/cxx/tif_stream.cpp` (`std::iostream` wrapper).
- **Predictable Performance & Threading:** Single-threaded by default (so `fork()` workers and `GDAL` pools see zero surprise threads), with `zlib-rs` Deflate write running `7.57x` faster than system C (`5.71 ms` vs `43.24 ms` on `2048x2048`) and opt-in `LIBTIFF_RS_THREADS=auto` accelerating `TIFFReadRGBAImageOriented` to `11.93 ms` vs `28.35 ms` C (LZW) and `14.50 ms` vs `54.97 ms` C (tiled JPEG).

# libtiff-rs

Memory-safe Rust drop-in replacement for `libtiff.so.6` (`LIBTIFF_4.0`–`LIBTIFF_4.7.2`) and companion `libtiffxx.so.6` (`LIBTIFFXX_4.0`).

## Architecture

- **`crates/tiff-core` (`#![forbid(unsafe_code)]`)**: Safe Rust implementation of TIFF / BigTIFF container parsing, directory navigation/mutation (`TIFFReadDirectory`, `TIFFWriteDirectory`, `TIFFRewriteDirectory`, `TIFFCheckpointDirectory`, `TIFFUnlinkDirectory`), custom/EXIF/GPS directories, `TIFFRGBAImage` streaming/tiled decoding, geometry helpers, and 20 compression codecs.
- **`crates/tiff-ffi`**: C ABI (`cdylib` / `staticlib`) exporting all **204/204** dynamic function symbols with GNU ELF symbol versioning (`LIBTIFF_4.0` through `LIBTIFF_4.7.2` via `crates/tiff-ffi/libtiff.map`), panic guards across C boundaries, and [`crates/trampoline.c`](crates/trampoline.c) for C `va_list` varargs (`TIFFGetField`, `TIFFSetField`, `TIFFGetFieldDefaulted`).
  - Shared builds (`cargo build --release --offline`) include `.symver` version definitions and emit `target/release/libtiff.so` (`DT_SONAME: libtiff.so.6`, runtime `DT_NEEDED` only `libgcc_s.so.1`, `libm.so.6`, `libc.so.6`, `ld-linux-x86-64.so.2` — zero external C codec library dependencies).
  - Static archive builds pass `--features no-symver --crate-type staticlib` to avoid ELF `.symver` conflicts inside `target/release/libtiff.a`.
- **`crates/tiff-ffi/cxx`**: Thin C++ stream adapter ([`tif_stream.cpp`](crates/tiff-ffi/cxx/tif_stream.cpp), [`libtiffxx.map`](crates/tiff-ffi/cxx/libtiffxx.map)) providing `libtiffxx` (`TIFFStreamOpen` for `std::istream*` and `std::ostream*`, `LIBTIFFXX_4.0`) layered over `TIFFClientOpen`.
- **`include/`**: Public headers matching `/usr/include/x86_64-linux-gnu/` (`tiff.h`, `tiffio.h`, `tiffio.hxx`, `tiffvers.h`, `tiffconf.h`).

## Codec & Feature Coverage

- **20 configured compression schemes** matching `TIFFGetConfiguredCODECs`:
  - Uncompressed (`1`), CCITT RLE (`2`), CCITT Group 3 (`3`, 1D/2D/`FILLBITS`), CCITT Group 4 (`4`), LZW (`5`), JPEG (`7`), Adobe Deflate (`8`), NeXT (`32766`), CCITT RLE/W (`32771`), PackBits (`32773`), ThunderScan (`32809`), PixarLog (`32909`), Deflate (`32946`), ISO JBIG T.82 (`34661`), SGILog / SGILog24 (`34676` / `34677`), LERC (`34887`, with optional `none`/`deflate`/`zstd` and `NaN` masks), LZMA (`34925`), ZSTD (`50000`), and WebP (`50001`).
  - Horizontal (`Predictor=2`) and floating-point (`Predictor=3`) predictors, Classic TIFF & BigTIFF, little/big endian, planar contig & separate, subsampled YCbCr, custom fields (`TIFFMergeFieldInfo`, `TIFFSetTagExtender`), and `TIFFOpenOptions*` memory/error limits.
  - **Intentional exclusion:** Legacy OJPEG (`Compression=6`) is unconfigured/rejected by policy, and retired CLI binaries in `tools` are excluded from scope.

## Build & Staging

```bash
# Run unit & integration suite (offline workspace)
cargo test --workspace --offline

# Stage shared/static libraries, headers, pkg-config, CMake config (and optional .deb)
# Default prefix: target/stage
ruby tools/package.rb --prefix /path/to/stage --deb

# Run full repository quality gate (Ruby checks, cargo tests, packaging, ABI, codecs, downstream apps)
ruby tools/check
```

Staged layout under `<prefix>/`:
- `lib/libtiff.so.6.3.0` (`libtiff.so.6`, `libtiff.so` symlinks; `~3.8 MB` stripped) & `lib/libtiff.a`
- `lib/libtiffxx.so.6.3.0` (`libtiffxx.so.6`, `libtiffxx.so` symlinks; `~14 KB` stripped) & `lib/libtiffxx.a`
- `include/{tiff.h,tiffio.h,tiffio.hxx,tiffvers.h,tiffconf.h}`
- `lib/pkgconfig/libtiff-4.pc` (`Version: 4.7.2`, relocatable `${pcfiledir}/../..`)
- `lib/cmake/tiff/{tiff-config.cmake,tiff-config-version.cmake}` exporting `TIFF::TIFF` and `TIFF::CXX`

## Multi-Threading Control

To avoid unexpected threads or CPU oversubscription for drop-in C callers (`GDAL`, `fork()` workers), `libtiff.so.6` is **strictly single-threaded by default**. Opt into scoped multi-threaded decompression/color conversion for multi-strip/multi-tile `TIFFReadRGBAImage[Oriented]`:

- **Environment variable (`LD_PRELOAD` / C/C++ callers):** `LIBTIFF_RS_THREADS=auto` (or `0`, `N` workers up to `64`; `1` / `off` restores single-threaded execution). All worker threads join before returning (`std::thread::scope`), keeping `TIFFClientOpen` I/O callbacks sequential and post-call `fork()` safe.
- **Rust API:** `OpenOptions::new().with_max_threads(0)` (`0` = auto, `1` = single-threaded, `n` = cap at `n` threads).

## Verification Summary

Verified against system `libtiff.so.6` (`4.7.2`) and third-party consumers:
- **Unit & Integration Tests:** `102/102` passed (`cargo test --workspace --offline`).
- **ABI & Packaging Parity:** [`compat/r8_package_verify.rb`](compat/r8_package_verify.rb) — `204/204` C ELF symbols (`LIBTIFF_4.*`), `2/2` C++ symbols (`LIBTIFFXX_4.0`), `5/5` header SHA-256 matches, shared/static `pkg-config`, and CMake `TIFF::TIFF` / `TIFF::CXX` builds.
- **204-Symbol & Codec Matrix:** [`compat/r6a_api_verify.rb`](compat/r6a_api_verify.rb) and [`compat/r6b_codecs_verify.rb`](compat/r6b_codecs_verify.rb) bidirectional C-vs-Rust parity across all 20 codecs.
- **Ecosystem `LD_PRELOAD`:** [`compat/r6c_ecosystem_verify.rb`](compat/r6c_ecosystem_verify.rb) — `libgeotiff.so.5`, `libgdal.so.39`, Qt6 `libqtiff.so`, and ImageMagick `convert` across all oracle directions.
- **Extended C/C++, Downstream Suites & Upstream Bug Reproducers:** [`compat/r6d_compat_verify.rb`](compat/r6d_compat_verify.rb) (Ghostscript 12 TIFF devices, `test_write_read_tags`, 8-thread concurrency), [`compat/r10_downstream_verify.rb`](compat/r10_downstream_verify.rb) (`tiffinfo`, `tiffcp`, `tiffset`, `tiff2rgba`, `Pillow`, `Poppler`, `ImageMagick`, `GDAL`, `GeoTIFF`, `Qt6`, `Ghostscript` in `1`-thread and `LIBTIFF_RS_THREADS=auto` modes), and [`compat/r6e_mr_verify.rb`](compat/r6e_mr_verify.rb) (`23` upstream `libtiff` MR/CVE reproducers, `0` replicated bugs in Rust).
- **Security, Performance & Licensing:** `48/48` CVE PoCs safe ([`log/r6b_codecs.md`](log/r6b_codecs.md)), `430,582` libFuzzer runs (`0` crashes/OOMs, [`log/r6c_hardening.md`](log/r6c_hardening.md)), and hot-path / parallel benchmarks documented in [`log/r7_performance.md`](log/r7_performance.md), [`log/r9_parallelism.md`](log/r9_parallelism.md), and [`log/final_report.md`](log/final_report.md). Dual-licensed under [`LICENSE-MIT`](LICENSE-MIT) / [`LICENSE-APACHE`](LICENSE-APACHE) (with [`LICENSE-LIBTIFF`](LICENSE-LIBTIFF) for the BSD-like C headers/shims).

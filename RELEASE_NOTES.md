# libtiff-rs `v4.7.2-rs.1`

Drop-in memory-safe Rust replacement for `libtiff.so.6` (`LIBTIFF_4.0`–`LIBTIFF_4.7.2`), `libtiff.a`, and companion C++ stream library `libtiffxx.so.6` / `libtiffxx.a`.

## Artifacts

- **`libtiff-rs-v4.7.2-rs.1-linux-x86_64.tar.gz`**: Relocatable prefix (`lib/libtiff.so.6.3.0`, `lib/libtiff.a`, `lib/libtiffxx.so.6.3.0`, `lib/libtiffxx.a`, `include/`, `lib/pkgconfig/libtiff-4.pc`, `lib/cmake/tiff/`).
- **`libtiff-rs_4.7.2_amd64.deb`**: Debian multiarch package (`Provides: libtiff6 (= 4.7.2-1), libtiffxx6 (= 4.7.2-1), libtiff-dev (= 4.7.2-1)`).
- **`patches/*.patch`**: Three upstreamable fixes extracted from `vendor/` (`fax-0.2.7.patch`, `image-webp-0.2.5.patch`, `zune-jpeg-0.5.15.patch`).

## Highlights

- **Full ABI & Codec Compatibility:** Exports `204/204` C symbols (`LIBTIFF_4.0`–`LIBTIFF_4.7.2`), `2/2` `libtiffxx` C++ symbols (`LIBTIFFXX_4.0`), `5/5` headers matching upstream `4.7.2`, and all `20` configured codecs (including pure-Rust ISO JBIG T.82, LZMA2, LERC, PixarLog, SGILog/SGILog24, Fax3-2D/`FILLBITS`, NeXT, ThunderScan, ZSTD, WebP). Legacy `OJPEG (6)` and retired CLI tools are excluded by policy.
- **Safety Boundary:** `crates/tiff-core` (`17,094` LOC) compiles under `#![forbid(unsafe_code)]`; unsafe FFI glue (`crates/tiff-ffi`), C vararg forwarding (`crates/trampoline.c`), and `TIFFStreamOpen` (`crates/tiff-ffi/cxx/tif_stream.cpp`) live strictly in the thin ABI layer.
- **Unmodified Ecosystem Validation:** Passed `libgeotiff`, `GDAL` (`libgdal.so.39`), Qt6 `libqtiff`, `Ghostscript` (`12` TIFF devices), `ImageMagick`, `Poppler` (`pdftoppm -tiff`), `Pillow` `13.0.0`, and compiled upstream `tiffinfo`/`tiffcp`/`tiffset`/`tiff2rgba`.
- **CVE, Fuzz & Upstream MR Checks:** `48/48` CVE PoCs safe, `430,582` `tiff_read_rgba_fuzzer` runs (`0` crashes/OOMs), `23` upstream `libtiff` `v4.6`–`v4.7.2` MR reproducers (`0` replicated bugs).
- **Opt-In Multi-Threading:** Strictly single-threaded by default; set `LIBTIFF_RS_THREADS=auto` (or `N`) to accelerate multi-strip/multi-tile `TIFFReadRGBAImage[Oriented]` (`11.93 ms` vs `28.35 ms` C on `2048x2048` LZW, `14.50 ms` vs `54.97 ms` C on `2048x2048` tiled JPEG).

# Research Report: AI-Assisted Memory-Safe Rust Drop-In Replacement for `libtiff.so.6` (R0–R10)

- **Plan:** [plans/libtiff.md](file:///home/sariel/prog/26/ai/libtiff/plans/libtiff.md)
- **Milestone Logs:**
  - [R0 ABI Inventory](file:///home/sariel/prog/26/ai/libtiff/log/r0_abi_inventory.md)
  - [R1 Differential Fuzzer](file:///home/sariel/prog/26/ai/libtiff/log/r1_differential_fuzzer.md)
  - [R2 Read-Only Library](file:///home/sariel/prog/26/ai/libtiff/log/r2_library.md)
  - [R3 Measured Fidelity & Fuzzing](file:///home/sariel/prog/26/ai/libtiff/log/r3_fidelity_and_fuzzing.md)
  - [R3+ Corpora, CVE PoCs & Hardening](file:///home/sariel/prog/26/ai/libtiff/log/r3p_corpora_and_lzw.md)
  - [R4a Write Path](file:///home/sariel/prog/26/ai/libtiff/log/r4a_write_path.md)
  - [R4b Update, Append & Custom Directories](file:///home/sariel/prog/26/ai/libtiff/log/r4b_update_and_custom_dir.md)
  - [R4c Full Codec & Upstream C Parity](file:///home/sariel/prog/26/ai/libtiff/log/r4c_full_coverage.md)
  - [R5 Adversarial Fuzzing & Coverage](file:///home/sariel/prog/26/ai/libtiff/log/r5_adversarial_testing.md)
  - [R6.1 204-Symbol ABI Matrix](file:///home/sariel/prog/26/ai/libtiff/log/r6a_api_matrix.md)
  - [R6.2 Full 20-Codec Matrix](file:///home/sariel/prog/26/ai/libtiff/log/r6b_codecs.md)
  - [R6.3 Ecosystem `LD_PRELOAD` & FFI/Codec Hardening](file:///home/sariel/prog/26/ai/libtiff/log/r6c_hardening.md)
  - [R6.4 Extended Compatibility & Deep ABI Parity](file:///home/sariel/prog/26/ai/libtiff/log/r6d_extended_compat.md)
  - [R6.5 Upstream `libtiff` MR/PR Reproducers](file:///home/sariel/prog/26/ai/libtiff/log/r6e_upstream_mrs.md)
  - [R7 Performance & Hot-Path Optimization](file:///home/sariel/prog/26/ai/libtiff/log/r7_performance.md)
  - [R8 Packaging & `libtiffxx` Integration](file:///home/sariel/prog/26/ai/libtiff/log/r8_packaging.md)
  - [R9 Scoped Multi-Thread RGBA & Vectorized Predictors](file:///home/sariel/prog/26/ai/libtiff/log/r9_parallelism.md)

## Drop-In Readiness Verdict

**Ready as a binary- and source-compatible drop-in replacement for `libtiff.so.6` (`LIBTIFF_4.0`–`LIBTIFF_4.7.2`), `libtiff.a`, and `libtiffxx.so.6` / `libtiffxx.a`** across C, C++, Python (`Pillow`), GIS (`libgeotiff`, `GDAL`), Qt6 (`libqtiff`), `ImageMagick`, `Ghostscript` (`12` TIFF devices), `Poppler` (`pdftoppm -tiff`), and upstream tools (`tiffinfo`, `tiffcp`, `tiffset`, `tiff2rgba`). Legacy `OJPEG (6)` and retired CLI utilities are excluded by policy.

## Summary Across R0–R10

### RQ1: ABI, Codec Matrix, Packaging & Downstream Validation
- **ELF ABI & Header Parity (`100%`):**
  - `libtiff.so.6.3.0` (`DT_SONAME: libtiff.so.6`, `3,935,344` bytes stripped; `DT_NEEDED`: only `libgcc_s.so.1`, `libm.so.6`, `libc.so.6`, `ld-linux-x86-64.so.2`) exports all `204/204` `FUNC` symbols across `LIBTIFF_4.0`–`LIBTIFF_4.7.2` matching `/usr/lib/x86_64-linux-gnu/libtiff.so.6`.
  - `libtiff.a` (`no-symver` feature, `24,884,098` bytes `strip -g`) links statically without `.symver` indirect conflicts.
  - Companion `libtiffxx.so.6.3.0` (`14,312` bytes, `LIBTIFFXX_4.0`, `2/2` `TIFFStreamOpen` overloads) and `libtiffxx.a` (`8,684` bytes), relocatable `libtiff-4.pc`, CMake `TIFF::TIFF` / `TIFF::CXX`, `5/5` system-identical headers, and `libtiff-rs_4.7.2_amd64.deb` (`6,339,868` bytes) staged cleanly via [tools/package.rb](file:///home/sariel/prog/26/ai/libtiff/tools/package.rb).
- **20-Codec Matrix:** All `20` configured codecs verified bidirectionally (`write_sys`/`write_rust` $\times$ `verify_sys`/`verify_rust`), adding pure-Rust ISO JBIG T.82, LZMA2, LERC (`none`/`deflate`/`zstd` + `NaN` masks), PixarLog, SGILog/SGILog24 (`FLOAT`/`16BIT`/`8BIT`), Fax3-2D/`FILLBITS`, NeXT, ThunderScan, CCITTRLEW, ZSTD, and WebP.
- **Workspace & Regression Suites ([tools/check](file:///home/sariel/prog/26/ai/libtiff/tools/check)):**
  - `cargo test --workspace --offline`: **102/102 passed** (`64` `tiff-core` unit, `17` `decode_tests` including `1T`-vs-`4T` parallel parity, `3` `oracle_parity`, `7` `synthetic`, `9` `write_tests`, `2` `tiff-ffi` unit).
  - [r6a_api_verify.rb](file:///home/sariel/prog/26/ai/libtiff/compat/r6a_api_verify.rb): `204/204` symbols linked, `0` diffs, `TIFFOpenOptions*` parity.
  - [r6b_codecs_verify.rb](file:///home/sariel/prog/26/ai/libtiff/compat/r6b_codecs_verify.rb): `8/8` bidirectional codec checks (`err=0`).
  - [r6c_ecosystem_verify.rb](file:///home/sariel/prog/26/ai/libtiff/compat/r6c_ecosystem_verify.rb) & [r6d_compat_verify.rb](file:///home/sariel/prog/26/ai/libtiff/compat/r6d_compat_verify.rb): `libgeotiff.so.5`, `libgdal.so.39`, Qt6 `libqtiff.so`, `Ghostscript` (`12` TIFF devices), `ImageMagick`, `test_write_read_tags`, `libtiffxx_streams`, and `8`-thread concurrency all passed.
  - [r10_downstream_verify.rb](file:///home/sariel/prog/26/ai/libtiff/compat/r10_downstream_verify.rb): compiled upstream `tiffinfo`/`tiffcp`/`tiffset`/`tiff2rgba`, `Pillow` `13.0.0` (`9` cases including multi-page & `2048x2048`), `Poppler` (`pdftoppm -tiff` `4` compressions, `2` pages), `ImageMagick` (`6` codecs/tiled), `GDAL`/`GeoTIFF`/`Qt6`/`Ghostscript` verified across both `LIBTIFF_RS_THREADS=1` and `LIBTIFF_RS_THREADS=auto` (`ImageMagick` `WebP` compared via `1T==auto` + normalized RMSE `< 0.02` due to lossless VP8L vs lossy VP8 default).

### RQ2: Adversarial Testing, Fuzzing & Upstream Bug Reproducers
- **Historical CVE & OSS-Fuzz:** `48/48` `asarubbo/poc` CVE files exited `SAFE`; `430,582` `tiff_read_rgba_fuzzer` runs (`11s`, `-rss_limit_mb=2048`) had `0` crashes and `0` OOMs ([r6c_hardening.md](file:///home/sariel/prog/26/ai/libtiff/log/r6c_hardening.md)).
- **Upstream `libtiff` v4.6–v4.7.2 MR Audit (`783` ChangeLog MRs):** `23` targeted reproducers ([r6e_upstream_mrs.md](file:///home/sariel/prog/26/ai/libtiff/log/r6e_upstream_mrs.md)) confirmed **`0` replicated upstream bugs in Rust** (including strict rejection of `StripByteCounts = 0x70000000` where system C succeeded).
- **Bugs Caught by Downstream Testing:**
  - `R6.3`: `TIFFSetTagExtender` warning deferral, `TIFFSetSubDirectory(0)`, and `"r+"`/`"w+"` overview IFD chain reuse for `GDALBuildOverviews`.
  - `R6.4`: `Fax3` `FILLBITS` byte alignment for `Ghostscript`, mid-strip `TIFFCheckpointDirectory` preservation, and `NUMBEROFINKS` ordering for `test_write_read_tags`.
  - `R10`: `build_read_tag_map` syncing `ChopUpSingleUncompressedStrip` `RowsPerStrip`/`StripOffsets`/`StripByteCounts` fixes 16-bit uncompressed multi-strip reads in `ImageMagick`.

### RQ3: Unsafe Containment & Code Footprint (Post-R10)
| Component | Path | Lines | Safety Model |
| --- | --- | ---: | --- |
| Safe Core | `crates/tiff-core/src/*.rs` | `17,094` | `#![forbid(unsafe_code)]` (`0` unsafe blocks) |
| Rust FFI | `crates/tiff-ffi/src/*.rs` | `7,277` | `295` `unsafe` token lines across C-ABI boundary |
| C Vararg Shim | `crates/trampoline.c` | `760` | `va_list` forwarding (`TIFFGetField*`, `TIFFSetField*`, `TIFFError*`/`Warning*`) |
| C++ Streams | `crates/tiff-ffi/cxx/tif_stream.cpp` | `250` | `TIFFStreamOpen` adapter over `TIFFClientOpen` |
| **Total** | | **`25,381`** | **67.3% `#![forbid(unsafe_code)]` Rust** |

### RQ4: Throughput & Memory (`2048x2048` RGB `uint8`)
- **`zlib-rs` + L1-cached MSB LZW (`R7`):** Real Deflate read improved `13.40 ms` $\rightarrow$ **`1.28 ms`** (`10.5x`; C: `0.92 ms`), Deflate write `28.96 ms` $\rightarrow$ **`5.71 ms`** (**7.57x faster than C** `43.24 ms`), and Peak RSS stayed `~20.8–21.4 MB` (`~38–45%` below system C `28.4–38.1 MB` on `r3_pillow_and_perf.rb`).
- **Opt-In Scoped Parallelism (`R9`, default `1` thread; `LIBTIFF_RS_THREADS=auto`):** Isolated `TIFFReadRGBAImageOriented` dropped `bench_lzw.tif` from `39.90 ms` (1T) to **`11.93 ms`** (**2.38x faster than C** `28.35 ms`) and `bench_jpeg_tiled.tif` from `70.56 ms` (1T) to **`14.50 ms`** (**3.79x faster than C** `54.97 ms`).

## Self-Contained Build & Licensing
- Copied minimal `tiff` crate (`src/`, `benches/`, `Cargo.toml`, `LICENSE`, `README.md`) into [`vendor/image-tiff`](file:///home/sariel/prog/26/ai/libtiff/vendor/image-tiff) so offline/cloned workspace builds no longer depend on untracked `upstream/`.
- Added root [`LICENSE-MIT`](file:///home/sariel/prog/26/ai/libtiff/LICENSE-MIT), [`LICENSE-APACHE`](file:///home/sariel/prog/26/ai/libtiff/LICENSE-APACHE), [`LICENSE-LIBTIFF`](file:///home/sariel/prog/26/ai/libtiff/LICENSE-LIBTIFF), Cargo workspace metadata, `.github/workflows/ci.yml`, and [tools/check](file:///home/sariel/prog/26/ai/libtiff/tools/check).

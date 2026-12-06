# Log: Milestone R3 — Measured Fidelity, Differential Fuzzing & Performance

- **Date:** 2026-12-06
- **Workers & Calibration:**
  - R3.1 (`openrouter/stealth/tinsel-alpha`, 8m0s): `fuzz/r3_c_oracle.map`, `fuzz/r3_probe.h`, `fuzz/r3_c_oracle.c`, `fuzz/r3_diff_fuzzer.cc`, `fuzz/build_r3.rb`
  - R3.2 Upstream C Read Suite (`litellm/opencode/deepseek-v4.1-flash`, 8m49s, first empirical calibration run): `compat/r3_upstream_read.rb`, `compat/r3_upstream_summary.json`, `compat/r3_upstream_report.md`
  - R3.2 Pillow Parity & Performance Suite (`litellm/lumen/qwen4-35b-a3b`, 8m50s): `compat/r3_pillow_and_perf.rb`, `compat/r3_pillow_perf_summary.json`, `compat/r3_pillow_perf_report.md`
- **Reviewer:** Gemini 4 Hydrogen (High)
- **Deliverables:**
  - `fuzz/r3_c_oracle.map`, `fuzz/r3_probe.h`, `fuzz/r3_c_oracle.c`, `fuzz/r3_diff_fuzzer.cc`, `fuzz/build_r3.rb`
  - `compat/r3_upstream_read.rb`, `compat/r3_upstream_summary.json`, `compat/r3_upstream_report.md`
  - `compat/r3_pillow_and_perf.rb`, `compat/r3_pillow_perf_summary.json`, `compat/r3_pillow_perf_report.md`
  - R3.3 fixes in `crates/tiff-core/src/{decode,rgba}.rs`, `crates/tiff-core/tests/decode_tests.rs`, `crates/tiff-ffi/src/{field,getfield,lib}.rs`, and `.gitignore`

## Bugs & Regressions Caught by R3 Oracle / Tests / Fuzzer

1. **`GPSTAG_LATITUDE` `Rational` type confusion (`crates/tiff-ffi/src/getfield.rs`):**
   - Caught by `deepseek-v4.1-flash`'s `r3_api_suite` (`dir_custom_gps_read`). `getfield.rs` checked `field.field_type == TiffDataType::Rational` (picking `Float` = 4-byte `f32`) **before** `TiffSetGetFieldType::C0Double` (`Double` = 8-byte `f64`). C callers reading `GPSTAG_LATITUDE` as `double *` read out-of-bounds upper bytes (`1438867775780.57` vs `0.142857`). Fixed by prioritizing `C0Double`/`C0Float` before `Rational`/`Srational`.
2. **Stripped-image `TIFFTileSize64` divergence (`crates/tiff-core/src/decode.rs`):**
   - Caught by `r3_diff_runner` (`68/90` `SIZE_MISMATCH`). C `tif_dirread.c` initializes `td_tilewidth = td_imagewidth` and `td_tilelength = td_rowsperstrip` (unclamped, updated by `ChopUpSingleUncompressedStrip` even when `nstrips == 1`), so callers/OSS-Fuzz targets checking `TIFFTileSize64(tif)` on stripped TIFFs get strip-equivalent byte size rather than `0`. Fixed `DirectoryInfo::geometry()` and `chop_single_uncompressed_strip()`.
3. **`TIFFRawStripSize64` / `TIFFRawStripSize` on tiled files (`decode.rs`, `lib.rs`):**
   - Caught by `r3_api_suite` (`raw_strip_size_tiled`). C delegates `TIFFRawStripSize64` to `TIFFGetStrileByteCount` (supporting tile byte counts); updated `raw_strip_size_64` and `TIFFRawStripSize` to check `tile_byte_counts` when tiled.
4. **`TIFFMergeFieldInfo` return convention (`crates/tiff-ffi/src/field.rs`):**
   - Caught by `r3_api_suite` (`field_merge_return`). Upstream C returns `0` on success and `-1` on error (ours returned `1`/`0`). Aligned to `0`/`-1`.
5. **Open-time `MaxSingleMemAlloc` / `MaxCumulatedMemAlloc` (`crates/tiff-core/src/decode.rs`):**
   - Caught by `r3_api_suite` (`open_options_small_limit_rejected`). Checked initial IFD entry allocation via `check_alloc` inside `open_with_options`.
6. **4 GiB OOM DoS vector in `read_raw_chunk_vec` (`crates/tiff-core/src/decode.rs`, `rgba.rs`):**
   - Caught by 60s `r3_diff_fuzzer` (`oom-6ade413da0ab0de51e819e973583adc5e27af858`, `malloc(4294964737)`). Added `check_alloc` + stream-length bounds check (`UnexpectedEof` before allocating) in `read_raw_chunk_vec`, plus checked integer multiplication + `check_alloc` guards in `rgba.rs` raster/sample allocators and regression test `giant_strip_byte_count_rejected_without_oom`.
7. **RGBA streaming RSS & throughput (`crates/tiff-core/src/rgba.rs`):**
   - Caught by `qwen4-35b-a3b`'s `c_bench` (`150.6 MB` RSS vs `33.5 MB` C; `146.8 ms` vs `3.9 ms` C on `2048x2048` RGB uncompressed). Replaced full-image `Vec<u64>` (`96 MB`) + intermediate `Vec<u32>` (`16 MB`) materialization in `read_rgba_image_oriented` with chunk-streaming directly into the final `Vec<u32>` plus fast 8-bit contiguous RGB/RGBA slice loops, cutting RSS ~4.1x (`150.6 MB` -> `36.2 MB`) and `c_bench` latency ~5x (`146.8 ms` -> `29.1–31.7 ms`).

## Verification Results (Run After Final Edit)

- **Cargo workspace (`cargo test --workspace --offline`):** `55` passed, `0` failed (`30` unit, `15` `decode_tests`, `3` `oracle_parity`, `7` `synthetic`), `0` warnings.
- **Ruby static & complexity gates (`ruby-audit`, `ruby-static-analysis`):** all 3 scripts (`compat/r3_upstream_read.rb`, `compat/r3_pillow_and_perf.rb`, `fuzz/build_r3.rb`) exited `0` (`117` compliant methods, `0` RuboCop/Flay offenses; `r3_upstream_read.rb` has one non-fatal soft 800-line length warning at `985` lines due to embedded C).
- **Retargeted C-vs-Rust `libtiff.so.6` differential corpus triage (`fuzz/bin/r3_diff_runner` across 90 files in `upstream/libtiff/test/images` + `upstream/image-tiff/tests/images`):**
  - `MATCH`: `62` (`0` `TAG_MISMATCH`, `0` unexpected `SIZE_MISMATCH`)
  - `RGBA_DIFF`: `18` (all 18 are `12-bit`/`32-bit`/`fp16`/signed formats where Rust `TIFFReadRGBAImageOriented` succeeds and C refuses)
  - `PIXEL_MISMATCH`: `6` (`2` OJPEG `comp=6`, `4` JPEG `comp=7` `zune-jpeg` vs `libjpeg-turbo` rounding)
  - `C_OK_RUST_ERROR`: `3` (`2` copies of `logluv-3c-16b.tiff`, `1` `test_ifd_loop_to_self.tif`)
  - `SIZE_MISMATCH`: `1` (`ojpeg_single_strip_no_rowsperstrip.tiff`)
- **Sustained differential fuzzing (`fuzz/bin/r3_diff_fuzzer`, 60s seeded with 309 corpus files + `fuzz/corpus`):**
  - `6,118` runs in `61 s` (~`100 exec/s`, `cov: 12907`, `ft: 34267`, `corp: 563/14211Kb`)
  - `0` ASan/UBSan/OOM/panic/crash artifacts; OOM reproducer (`oom-6ade413da0ab0de51e819e973583adc5e27af858`) passes in `18 ms`.
- **Upstream C read suite (`ruby compat/r3_upstream_read.rb`):**
  - `r3_api_suite`: C `26/26`, Rust `LD_PRELOAD` `24/26` (remaining 2 are `test_ifd_loop_to_self.tif` rejected at `TIFFOpen` instead of `TIFFReadDirectory`).
  - `raw_decode`: C `PASS`, Rust `FAIL` at `Cluster 64` subsampled YCbCr `Cb/Cr` (`135, 124` vs `134, 119`; bilinear upsample+repack in `zune-jpeg` vs raw DCT in `libjpeg`).
- **Pillow 13.0.0 read parity (`ruby compat/r3_pillow_and_perf.rb`, 90 images):**
  - `identical`: `59`, `metadata_mismatch`: `0`, `behavior_mismatch`: `0`, `both_failed`: `24`, `pixel_mismatch`: `7` (`4` JPEG with `max_abs_diff` 1–4, `3` OJPEG `comp=6`).
- **Performance & Memory vs C (median of 5 runs, `2048x2048` RGB uint8):**
  - `bench_none.tif`: Pillow `7.38` vs `4.68 ms`; `c_bench` `4.31` vs `31.67 ms`; RSS `33,412` vs `36,196 KB`
  - `bench_lzw.tif`: Pillow `30.14` vs `99.20 ms`; `c_bench` `53.00` vs `211.08 ms`; RSS `37,956` vs `36,452 KB`
  - `bench_deflate.tif`: Pillow `8.18` vs `4.81 ms`; `c_bench` `3.91` vs `25.51 ms`; RSS `33,704` vs `36,152 KB`
  - `bench_jpeg_tiled.tif`: Pillow `59.27` vs `70.36 ms`; `c_bench` `110.61` vs `155.10 ms`; RSS `28,696` vs `36,584 KB`
- **Unsafe-code surface (`wc -l` / `rg`):**
  - `crates/tiff-core/src/`: `6,782` lines (`#![forbid(unsafe_code)]`, `0` unsafe blocks)
  - `crates/tiff-ffi/src/` + `crates/trampoline.c`: `6,783` lines (`6,144` Rust + `639` C)

## Remaining Known Divergences

- `test_ifd_loop_to_self.tif`: rejected at `TIFFOpen` by `image-tiff::Decoder::new` rather than on `TIFFReadDirectory(tif)`.
- `logluv-3c-16b.tiff` (`Compression=34676`) and legacy `OJPEG` (`Compression=6`): unsupported by `image-tiff`.
- `raw_decode` packed subsampled JPEG-YCbCr chroma rounding (`Cb/Cr` off by `1`–`5` due to `zune-jpeg` upsampling before `repack_ycbcr`).
- `libtiffpic` and external CVE corpora were not downloaded (no internet fetch requested).

# Research Report: AI-Assisted Memory-Safe Rust Drop-In Replacement for `libtiff.so.6` (R0–R3+)

- **Plan:** [plans/libtiff.md](file:///home/sariel/prog/26/ai/libtiff/plans/libtiff.md)
- **Milestone Logs:**
  - [R0 ABI Inventory](file:///home/sariel/prog/26/ai/libtiff/log/r0_abi_inventory.md)
  - [R1 Differential Fuzzer](file:///home/sariel/prog/26/ai/libtiff/log/r1_differential_fuzzer.md)
  - [R2 Read-Only Library](file:///home/sariel/prog/26/ai/libtiff/log/r2_library.md)
  - [R3 Measured Fidelity & Fuzzing](file:///home/sariel/prog/26/ai/libtiff/log/r3_fidelity_and_fuzzing.md)
  - [R3+ Corpora, CVE PoCs & Hardening](file:///home/sariel/prog/26/ai/libtiff/log/r3p_corpora_and_lzw.md)

## Executive Answers to Research Questions

### RQ1: Fidelity (ABI, Metadata, Pixels, & Unmodified Consumers)
- **ELF Symbol & Version Parity (`100%`):** `target/release/libtiff.so` (`SONAME=libtiff.so.6`) exports all `204` `FUNC` symbols across all `9` `LIBTIFF_4.*` nodes (`LIBTIFF_4.0`–`LIBTIFF_4.7.2`) matching system `/usr/lib/x86_64-linux-gnu/libtiff.so.6` (`0` missing, `0` extra, `0` version mismatches). A `global_asm!` `.symver` mechanism avoids `rustc`'s anonymous cdylib version script collision, while [crates/trampoline.c](file:///home/sariel/prog/26/ai/libtiff/crates/trampoline.c) bridges C variadic functions (`TIFFGetField*`, `TIFFSetField*`, `TIFFError*`, `TIFFWarning*`).
- **Cargo Test Suite:** `55` passed, `0` failed (`30` unit, `15` `decode_tests`, `3` `oracle_parity`, `7` `synthetic`), `0` warnings.
- **Public C Read API Suite (`compat/r3_upstream_read.rb`):** `24/26` passed on Rust `LD_PRELOAD` vs `26/26` on system C `libtiff` (the remaining `2` checks both stem from `image-tiff` rejecting `test_ifd_loop_to_self.tif` at `TIFFOpen` instead of `TIFFReadDirectory`). `raw_decode` passes `TIFFSetField(TIFFTAG_JPEGCOLORMODE, JPEGCOLORMODE_RGB)` sizing/tile read and differs only on raw subsampled JPEG-YCbCr `Cb/Cr` chroma packing (`Cluster 64`: `135, 124` vs `134, 119`).
- **Differential Triage across `151` Images (`90` repo + `61` `libtiffpic`):**
  - `90` repo images (`r3_diff_runner`): `62 MATCH`, `18 RGBA_DIFF` (`12-bit`/`32-bit`/`fp16`/signed formats where Rust `TIFFReadRGBAImageOriented` succeeds and C refuses), `6 PIXEL_MISMATCH` (`4` JPEG IDCT rounding, `2` OJPEG), `3 C_OK_RUST_ERROR` (`logluv-3c-16b.tiff` x2, `test_ifd_loop_to_self.tif`), `1 SIZE_MISMATCH` (`ojpeg_single_strip_no_rowsperstrip.tiff`).
  - `61` `libtiffpic` images (`r3_diff_runner`): `27 MATCH`, `23 RGBA_DIFF` (non-standard bit depths/16-bit CMYK where Rust RGBA succeeds and C refuses), `5 C_OK_RUST_ERROR` (LogLuv, `quad-tile.tif`, `text.tif`), `4 PIXEL_MISMATCH` (`quad-jpeg`, OJPEG/Thunderscan), `2 SIZE_MISMATCH` (`fax2d`, `g3test`).
- **Unmodified Consumers (`LD_PRELOAD=/tmp/sariel/libtiff/libtiff.so.6`):**
  - **Pillow 13.0.0 (`90` repo images):** `59 identical`, `24 both_failed`, `7 pixel_mismatch` (`4` JPEG `max_abs_diff <= 4`, `3` OJPEG), `0` metadata or behavior mismatches.
  - **Pillow 13.0.0 (`61` `libtiffpic` images):** `28 identical`, `28 both_failed`, `4 pixel_mismatch`, `1 behavior_mismatch` (`quad-tile.tif`).
  - **ImageMagick (`magick`):** `identify` and PNG conversion of `quad-tile.jpg.tiff` succeeded cleanly via `coders/tiff.so`.
  - **Poppler (`pdftoppm 26.07.0`):** links cleanly; write APIs (`pdftoppm -tiff`) are stubbed until R4.

### RQ2: Differential Findings in *Both* Implementations
- **Bugs Found in Upstream C `libtiff` v4.7.2 (ASan/UBSan Oracle):**
  1. `tif_aux.c:373-386` (`TIFFVGetFieldDefaulted` `TIFFTAG_PREDICTOR`): casts `tif->tif_data` unconditionally to `TIFFPredictorState*`, reading garbage/aliased memory when non-predictor codecs (`OJPEG`, `JPEG`, `Fax3`) own `tif->tif_data`.
  2. `tif_luv.c:1104, 1110, 1111, 1253, 1256, 1257`: UBSan misaligned `int16_t` stores during `off_luv24.tif` and `off_luv32.tif` scanline decoding.
- **Bugs Found & Fixed in AI-Generated Rust (`tiff-core` / `tiff-ffi`):**
  1. **OOM DoS (`4 GiB` `malloc(4294964737)`):** caught by `r3_diff_fuzzer`; `read_raw_chunk_vec` allocated `StripByteCounts` without `check_alloc` or stream-bounds checks.
  2. **`GPSTAG_LATITUDE` type confusion:** `Rational` matched `Float` (`f32`) before `C0Double` (`f64`), causing garbage upper float bits / OOB reads in C callers.
  3. **Caller `fd` closed on `TIFFFdOpen` failure:** caught by `libtiffpic` sequential Pillow run (`quad-tile.tif` → `EBADF` on later files); `FileReader::from_fd` and `ClientReader::new` now delay `owned_close = true` until `open_common` succeeds.
  4. **Stripped-image `TIFFTileSize64`, `TIFFMergeFieldInfo` (`0` vs `1`), `TIFFRawStripSize64` on tiles, `JPEGCOLORMODE_RGB` upsampling, `STANDARD_FIELDS` `pass_count`/`ok_to_change` swap, `ClientReader::read` EOF `Ok(0)`, `handlers.rs` `Once` init race.**
- **Fuzzing & CVE PoC Resilience (`fuzz/bin/r3_diff_fuzzer`, `compat/r3p_corpora_check.rb`):**
  - `48/48` historical `asarubbo/poc` CVE files exited `SAFE` (`0` ASan/UBSan/panic/timeout) across system C, ASan+UBSan C 4.7.2, and Rust `LD_PRELOAD`.
  - Pre-`owned_close` 120s fuzzing: `10,694` runs (`cov: 14868`, `ft: 40761`), `0` Rust crashes/OOMs. Post-final-edit replay & fuzzing across the `787`-seed `19 MB` corpus: `1,312` runs in `35 s`, `0` crash/OOM artifacts.

### RQ3: Cost, Failure Modes, Worker Calibration & Code Surface
- **Unsafe-Code Containment:** `crates/tiff-core/src` is `6,807` lines under `#![forbid(unsafe_code)]` (`0` unsafe lines); FFI + trampoline unsafe boundary is contained in `6,788` lines (`6,149` Rust in `crates/tiff-ffi/src` + `639` C in `crates/trampoline.c`).
- **Observed Worker Behavior & Empirical Calibration (recorded in `cheap-worker` skill):**
  - `opencode/tinsel-alpha-free` + `openrouter/stealth/tinsel-alpha`: strong for R0–R3 multi-file harnesses (`fuzz/r3_*` solved dual-DSO symbol isolation via `-Bsymbolic` + `local: *;`), but stalled when handed all `7` `tiff-core` modules in a single shot (`>12m`) and timed out at `49m7s` on R2.1b. Tight briefs with ≤4 modules eliminated stalls.
  - `litellm/opencode/deepseek-v4.1-flash`: calibrated cleanly on a single-file 985-line Ruby+C suite (`compat/r3_upstream_read.rb`, `8m49s`), passing `ruby-audit` + `ruby-static-analysis` and surfacing `5` real Rust bugs.
  - `litellm/lumen/qwen4-35b-a3b`: fast and accurate on self-contained single-file Ruby scripts (`check_map.rb` in `1m20s`, `compat/r3_pillow_and_perf.rb` in `8m50s`), but stalled when assigned a multi-binary dual-C + Python subprocess harness (`>2m`).
  - **Oracle vs Static Review:** Static review caught `fields.rs` swaps, EOF handling, and init races; automated C-oracle + fuzzing + `libtiffpic` caught `GPSTAG_LATITUDE`, `TIFFTileSize64` stripped sizing, `TIFFMergeFieldInfo` return code, `4 GiB` OOM DoS, and `TIFFFdOpen` error-path fd closure.

### RQ4: Performance & Memory vs System C (`2048x2048` RGB uint8, median of 5 iterations)

| Workload | Pillow C (ms) | Pillow Rust (ms) | `c_bench` C (ms) | `c_bench` Rust (ms) | Peak RSS C (KB) | Peak RSS Rust (KB) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `bench_none.tif` | 4.41 | 4.76 | 4.19 | 30.69 | 33,364 | 36,272 |
| `bench_lzw.tif` | 28.59 | 95.16 | 52.30 | 208.01 | 38,324 | 36,360 |
| `bench_deflate.tif` | 4.66 | 5.29 | 3.78 | 24.28 | 33,596 | 36,304 |
| `bench_jpeg_tiled.tif` | 55.80 | 70.97 | 106.91 | 150.87 | 28,584 | 36,600 |

- Streaming `read_rgba_image_oriented` in [rgba.rs](file:///home/sariel/prog/26/ai/libtiff/crates/tiff-core/src/rgba.rs) cut RSS from `~150.6 MB` down to `36.3–36.6 MB` (within `~1.0–1.28x` of system C, lower than C on `bench_lzw.tif`).
- Uncompressed and Deflate Pillow loads match system C speed (`4.8–5.3 ms`). LZW remains `~3.3x`–`4x` slower than C (`weezl` single-stream decoding vs C's table loop).

## Recommended Next Step: Milestone R4 (Optional Write Path)
If moving forward to a full read/write `libtiff.so.6` drop-in, stage **R4** in two slices:
1. **R4a (`"w"` Sequential Create & Write):** unstub `TIFFOpen("w")`/`TIFFFdOpen("w")`, `TIFFDefaultStripSize`/`TIFFDefaultTileSize`, writable `TIFFSetField`, `TIFFWriteScanline`, `TIFFWriteEncodedStrip`/`Tile`, `TIFFWriteRawStrip`/`Tile`, `TIFFWriteDirectory` (`image-tiff::encoder`).
2. **R4b (`"a"`/`"r+"` Mutation & GeoTIFF/GDAL):** `TIFFCreateDirectory`, `TIFFCheckpointDirectory`, `TIFFRewriteDirectory`, custom tag round-tripping.

# Log: Milestone R5 — Adversarial Stateful Fuzzing, Source Coverage & Final Verification

- **Date:** 2026-12-06
- **Deliverables:**
  - Added stateful write/update bytecode differential fuzzer & runner: [fuzz/r5_stateful.h](file:///home/sariel/prog/26/ai/libtiff/fuzz/r5_stateful.h), [fuzz/r5_program.h](file:///home/sariel/prog/26/ai/libtiff/fuzz/r5_program.h), [fuzz/r5_stateful_oracle.c](file:///home/sariel/prog/26/ai/libtiff/fuzz/r5_stateful_oracle.c), [fuzz/r5_c_oracle.map](file:///home/sariel/prog/26/ai/libtiff/fuzz/r5_c_oracle.map), [fuzz/r5_stateful_fuzzer.cc](file:///home/sariel/prog/26/ai/libtiff/fuzz/r5_stateful_fuzzer.cc), [fuzz/build_r5.rb](file:///home/sariel/prog/26/ai/libtiff/fuzz/build_r5.rb) (`ruby-audit`: `4` methods compliant; `ruby-static-analysis`: `0` offenses)
  - Hardened [crates/tiff-core/src/decode.rs](file:///home/sariel/prog/26/ai/libtiff/crates/tiff-core/src/decode.rs), [crates/tiff-core/src/codecs_ext.rs](file:///home/sariel/prog/26/ai/libtiff/crates/tiff-core/src/codecs_ext.rs), [crates/tiff-core/src/tags.rs](file:///home/sariel/prog/26/ai/libtiff/crates/tiff-core/src/tags.rs)
  - Added regression & FFI unit tests in [crates/tiff-core/tests/write_tests.rs](file:///home/sariel/prog/26/ai/libtiff/crates/tiff-core/tests/write_tests.rs) and [crates/tiff-ffi/src/color.rs](file:///home/sariel/prog/26/ai/libtiff/crates/tiff-ffi/src/color.rs)

## Adversarial Fuzzing Findings & Fixes

1. **Mid-Strip Geometry Resize Panic in `TiffFile::write_scanline` ([crates/tiff-core/src/decode.rs](file:///home/sariel/prog/26/ai/libtiff/crates/tiff-core/src/decode.rs)):**
   - **Discovery:** Caught by `fuzz/bin/r5_rust_fuzzer` (`180,467` runs in `61 s`) — modifying `IMAGEWIDTH` / `SAMPLESPERPIXEL` / `ROWSPERSTRIP` after writing row `0` without advancing to strip `1` triggered `range start index 45 out of range for slice of length 2` at `decode.rs:2603` (intercepted by `catch_unwind` in FFI).
   - **Fix:** Check `need_len = strip_rows * scanline` with overflow checks, resize `cur_strip_data` safely if strip dimensions change mid-strip, validate `[start..end]` bounds, and resize `plain` in `flush_pending_scanline_strip`.
2. **Phantom Empty Directory on `set_directory_rw` ([crates/tiff-core/src/decode.rs](file:///home/sariel/prog/26/ai/libtiff/crates/tiff-core/src/decode.rs)):**
   - **Discovery:** Caught by differential stateful bytecode seed `dcad6aeb1c9b4e345dacb3c65c874600d367734a` (`NDIRS_MISMATCH`: `C=1`, `Rust=2`). Calling `TIFFSetDirectory(0)` after populating metadata on an unsaved directory (without `TIFFWriteDirectory`, `TIFFCheckpointDirectory`, or written pixels) erroneously serialized an extra directory.
   - **Fix:** Shared `flush_dirty_write_dir_for_switch` helper across `set_directory_rw`, `next_image_rw`, and `last_directory_rw` now flushes only when updating an existing/checkpointed directory or when striles were written.
3. **Obsolete SGI `DataType` Tag (`32996`) -> `SampleFormat` (`339`) ([crates/tiff-core/src/tags.rs](file:///home/sariel/prog/26/ai/libtiff/crates/tiff-core/src/tags.rs), [crates/tiff-core/src/decode.rs](file:///home/sariel/prog/26/ai/libtiff/crates/tiff-core/src/decode.rs)):**
   - **Discovery:** `fuzz/bin/r3_diff_runner` flagged `cramps-tile.tif` and `quad-tile.tif` as `TAG_MISMATCH (tag sample_format c=4 rust=1)`.
   - **Fix:** Added `IfdTagMap::map_sgi_datatype_to_sample_format` and checked `TIFFTAG_DATATYPE` (`32996`) inside `sample_format_at`, turning both files into `MATCH`.
4. **Fax3 2-D `skip_eol` & Reader/Decoder Unit Coverage ([crates/tiff-core/src/codecs_ext.rs](file:///home/sariel/prog/26/ai/libtiff/crates/tiff-core/src/codecs_ext.rs)):**
   - Removed duplicate loop-end `skip_eol`/`byte_align` in `decode_fax3_2d` and added targeted unit tests for Fax3 2-D pass/vertical/horizontal modes, LogLuv24/LogLuv32 decoding, `DataType` `32996`, and `tiff-ffi` `color.rs` (`TIFFYCbCr*`, `TIFFCIELab*`, `TIFFXYZToRGB`, `TIFFSwab*`, bit-rev, checked math/alloc).
5. **Upstream C `libtiff` Bug Found by `r5_stateful_fuzzer`:**
   - `fuzz/bin/r5_stateful_fuzzer` triggered a fatal `UBSan`/`SIGFPE` division-by-zero crash inside the ASan+UBSan upstream C oracle at `upstream/libtiff/libtiff/tif_fax3.c:1251:12` (`if (cc % sp->b.rowbytes)` in `Fax3Encode`) after stateful `"a"` reopen + compression switch (`crash-a48ca319ec98b690bd162589f2ad72f7277a3bfe`). Rust handled the same sequence safely with zero panic.

## Post-Final-Edit Verification & Coverage Summary

- **Rust Test Suite (`cargo test --workspace --offline`):** **91/91 passed**, `0` failed, `0` warnings (`57` `tiff-core` unit, `15` `decode_tests`, `3` `oracle_parity`, `7` `synthetic`, `7` `write_tests`, `2` `tiff-ffi` unit).
- **Post-Fix Stateful Fuzzing (`r5_rust_fuzzer`, `31 s`):** `85,097` runs, **`0` panics, `0` crashes, `0` OOMs** across `887` minimized stateful programs.
- **Stateful Differential Triage (`r5_stateful_runner`, `887` corpus programs):**
  - Clean C oracle runs (`c_err == 0`, `106` programs): `51 REOPEN_FAIL_BOTH`, `29 RUST_OK_C_FAIL`, `24 MATCH`, `1 OPEN_FAIL_BOTH`, **`1 PIXEL_MISMATCH`** (partial 1-of-3-row Fax3 `TIFFWriteScanline` strip padding `7efbe928...`), **`0 NDIRS_MISMATCH`, `0 DIM_MISMATCH`, `0 COMP_MISMATCH`, `0 C_OK_RUST_FAIL`**.
  - Across all `887` programs: upstream C oracle crashed on `1` input (`C_ORACLE_CRASH`, `tif_fax3.c:1251` div-by-zero); Rust completed `887/887` cleanly.
- **Read Differential Fuzzing & Corpus Check (`r3_diff_fuzzer` / `r3_diff_runner`):**
  - `60 s` read fuzzing (`307` seeds -> `619` minimized / `57 MB`): `7,182` runs, `0` Rust ASan/UBSan/OOM/panic artifacts.
  - Full `151`-image corpus (`r3_diff_runner`): **`94 MATCH`, `45 RGBA_DIFF`** (high-bit-depth/signed/float formats decoded cleanly by Rust where C RGBA refuses), **`9 PIXEL_MISMATCH`** (JPEG/OJPEG rounding), **`3 SIZE_MISMATCH`**, **`0 TAG_MISMATCH`, `0 C_OK_RUST_ERROR`, `0 OPEN_DIFF`**.
- **Merged LLVM Source Coverage (`-C instrument-coverage` across workspace tests + R3/R3+/R4a/R4b/R4c suites + `r3`/`r5` fuzz corpora):**
  - `crates/tiff-core/src/` (`13,095` LOC, `#![forbid(unsafe_code)]`): **89.52% regions** (`14,526/16,226`), **84.85% functions** (`661/779`), **89.04% lines** (`8,245/9,260`). Highest: `jpeg_encode.rs` (`98.15%`), `encode.rs` (`94.40%`), `codecs_ext.rs` (`94.39%`), `codec_query.rs` (`91.43%`), `rgba.rs` (`90.02%`).
  - `crates/tiff-ffi/src/` (`7,184` LOC): **65.06% regions** (`4,673/7,183`), **64.25% functions** (`399/621`), **63.83% lines** (`3,281/5,140`).
  - Combined `src` (`crates/tiff-core/src` + `crates/tiff-ffi/src`): **82.02% regions** (`19,199/23,409`), **75.71% functions** (`1,060/1,400`), **80.04% lines** (`11,526/14,400`); including test files (`crates/` total): **84.03% regions** (`22,455/26,722`), **81.57% lines** (`12,855/15,759`).
- **All Compatibility & Ecosystem Suites Passed (`LD_PRELOAD`):**
  - `compat/r4a_write_verify.rb`: **PASS** (`204/204` ELF symbols, `5/5` upstream C, `8/8` C oracle hashes, `7/7` Pillow, `5/5` ImageMagick, `4/4` Poppler).
  - `compat/r4b_verify.rb`: **PASS** (`6/6` upstream C tests + classic/BigTIFF/EXIF cross-oracle).
  - `compat/r4c_verify.rb`: **PASS** (`6/6` upstream C tests including `167/167` `test_IFD_enlargement` & `1024/1024` `test_RGBAImage`, JPEG/WebP/CCITT-RLE/Fax3 oracle, `6/6` corpus RGBA, `7/7` Pillow save+load).
  - `compat/r3_upstream_read.rb`: `26/26` API suite parity (`0` divergences); `raw_decode` C-only minor `Cb/Cr` chroma delta (`135, 124` vs `134, 119`).
  - `compat/r3p_corpora_check.rb`: **`48/48` CVE PoCs `SAFE`**; `libtiffpic` Pillow (`61`): `30 identical, 28 both_failed, 3 pixel_mismatch, 0 behavior_mismatch`.
  - `compat/r3_pillow_and_perf.rb` (`90` repo images): `59 identical, 24 both_failed, 7 pixel_mismatch, 0 metadata_mismatch, 0 behavior_mismatch`.

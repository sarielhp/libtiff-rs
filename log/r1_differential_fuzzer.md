# Log: Milestone R1 — Differential Fuzzer

- **Date:** 2026-12-06
- **Worker:** `opencode/tinsel-alpha-free` (`opencode run --auto --archived`)
- **Reviewer:** Gemini 4 Hydrogen (High)
- **Attempts:** 1 (~22m39s)
- **Deliverables:**
  - `.gitignore` (ignores build/target/bin/corpus/artifacts under `fuzz/`)
  - `fuzz/r1-adapter/Cargo.toml`, `fuzz/r1-adapter/src/lib.rs`
  - `fuzz/r1_diff_fuzzer.cc`
  - `fuzz/build_r1.rb`
  - `fuzz/r1_triage.rb`
  - `fuzz/r1_triage_summary.json`
  - `fuzz/r1_triage_report.md`

## Brief Summary

Tightly specified:
- Exact crate layout (`fuzz/r1-adapter` `staticlib` with `catch_unwind`, `read_image_to_buffer` for full planar support, `Limits`, `r1_rust_decode`/`r1_rust_free`)
- Exact C++ harness (`TIFFClientOpenExt` + `TIFFOpenOptionsSetMaxCumulatedMemAlloc` + `ExtR` handlers, `WhiteIsZero` matching `image-tiff::invert_colors`, cropped tile copying, secondary `TIFFReadRGBAImageOriented` ASan/UBSan pass, `R1_STANDALONE` TSV runner)
- Exact Ruby standards (`ruby-audit` + `ruby-static-analysis` passing with exit 0)
- Exact temp path (`/tmp/sariel/libtiff/`)

## Verification & What Checks Caught

- **`ruby-audit`:** Passed (`fuzz/build_r1.rb`: 26 methods compliant; `fuzz/r1_triage.rb`: 44 methods compliant).
- **`ruby-static-analysis`:** Passed (0 offenses on both scripts on first attempt after brief tuning).
- **Build (`ruby fuzz/build_r1.rb`):** Built ASan+UBSan+fuzzer-no-link `libtiff.a` + `libr1_adapter.a` + `fuzz/bin/r1_diff_fuzzer` + `fuzz/bin/r1_diff_runner` (clearing `LD_PRELOAD=libgtk-nocsd.so.0` for ASan compatibility).
- **Corpus triage (`ruby fuzz/r1_triage.rb`):** 90 upstream test images:
  - `MATCH`: 63
  - `UNSUPPORTED_BY_RUST`: 15
  - `TAG_MISMATCH`: 6 (`tag predictor c=0 rust=1` on Fax4/JPEG images)
  - `PIXEL_MISMATCH`: 1 (`extra_bits_rgb_8b.tiff`: `c=256 rust=192`)
  - `C_OK_RUST_ERROR`: 4 (`quad-lzw-compat.tiff` x2, `webp_lossless_rgba_alpha_fully_opaque.tif`, `test_ifd_loop_to_self.tif`)
  - `RUST_OK_C_ERROR`: 1 (`tiled-jpeg-ycbcr.tif`: `TIFFReadScanline failed`)
  - `PANIC`/`CRASH`/`ERROR`: 0
- **Fuzzing (`fuzz/bin/r1_diff_fuzzer`, 30s):** 15,725 runs (507 exec/s), 0 crashes/panics/ASan/UBSan findings.

## Reviewer Root-Cause Analysis of Differential Findings (RQ2)

1. **Upstream C `libtiff` type-confusion quirk (`TAG_MISMATCH` `predictor c=0 rust=1`):**
   - Verified in `upstream/libtiff/libtiff/tif_aux.c:373-386`: `TIFFVGetFieldDefaulted` handles `TIFFTAG_PREDICTOR` by unconditionally casting `tif->tif_data` to `TIFFPredictorState*` and reading `(uint16_t)sp->predictor` even when a non-predictor codec (`Fax3CodecState*`, `JPEGState*`) owns `tif->tif_data`! Because `Fax3BaseState::rw_mode` is `0` (`O_RDONLY`) and `JPEGState` defers `cinfo.d.err` initialization until decode (`tif_jpeg.c:2747`), `TIFFGetFieldDefaulted` returns `1` with `0` at directory-read time (and would read the low 16 bits of `&sp->err` if called after JPEG decode!).
2. **`image-tiff` drops `ExtraSamples=Unspecified` (`PIXEL_MISMATCH` on `extra_bits_rgb_8b.tiff`):**
   - `SamplesPerPixel=4`, `Photometric=RGB`, `ExtraSamples=[0]`: C `TIFFReadScanline` returns 256 bytes (4 samples/px), while `image-tiff::read_image_to_buffer` returns `ColorType::RGB(8)` = 192 bytes (3 samples/px). In R2 `tiff-core`/`tiff-ffi`, `TIFFReadScanline`/`TIFFReadEncodedStrip` must preserve all `SamplesPerPixel` bytes.
3. **`image-tiff` decode errors where C succeeds (`C_OK_RUST_ERROR`):**
   - `quad-lzw-compat.tiff` (old-style LZW quirk), `webp_lossless_rgba_alpha_fully_opaque.tif` (WebP lossless RGBA), and `test_ifd_loop_to_self.tif` (IFD0 self-loop rejected up-front in Rust vs readable IFD0 in C).
4. **C `TIFFReadScanline` rejects subsampled YCbCr JPEG (`RUST_OK_C_ERROR`):**
   - `tiled-jpeg-ycbcr.tif` is actually strip-based (`RowsPerStrip=16`, `Photometric=6`, `YCbCrSubsampling=[2,2]`). C `TIFFReadScanline` fails without `JPEGCOLORMODE_RGB`/strip-RGBA decoding, while `image-tiff` decodes via `zune-jpeg`.

## Reviewer / Human Edits

- None required; all R1 code and Ruby checks passed cleanly on first attempt.

## Brief-Tuning Lessons

- Requiring both `ruby-audit` and `ruby-static-analysis` plus explicit `/tmp/sariel/libtiff/` placement eliminated the R0 cleanup issues completely.
- Checking `image-tiff` internals (`read_image_to_buffer` vs `read_image`, `invert_colors`) before writing the brief avoided false-positive mismatches on planar and `WhiteIsZero` images.

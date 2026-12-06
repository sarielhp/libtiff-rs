# Log: Milestone R2 — Read-Only `libtiff.so.6` Replacement

- **Date:** 2026-12-06
- **Workers:**
  - R2.1 full single-shot (`opencode/tinsel-alpha-free`): canceled (>12m; over-explored C sources without writing files)
  - R2.1a (`opencode/tinsel-alpha-free`): workspace, headers, symbol map, 6 base `tiff-core` modules (~18m31s)
  - R2.1b (`openrouter/stealth/tinsel-alpha`): `decode.rs`, `rgba.rs`, `oracle_parity.rs`, `synthetic.rs` (~49m7s, `exit 143` timeout before finishing `decode_tests.rs`; completed by Hydrogen-High)
  - R2.2 (`openrouter/stealth/tinsel-alpha`, with `litellm/lumen/qwen4-35b-a3b` generating `check_map.rb`): `crates/tiff-ffi`, `crates/trampoline.c`, `libtiff.so.6`
- **Reviewer:** Gemini 4 Hydrogen (High)
- **Deliverables:**
  - Root `Cargo.toml`
  - `include/{tiff.h,tiffio.h,tiffvers.h,tiffconf.h}`
  - `crates/tiff-core/src/{lib,error,io,fields,tags,geometry,codec_query,decode,rgba}.rs` (`#![forbid(unsafe_code)]`)
  - `crates/tiff-core/tests/{decode_tests,oracle_parity,synthetic}.rs`
  - `crates/trampoline.c` (C varargs -> `va_list` shims)
  - `crates/tiff-ffi/{Cargo.toml,build.rs,libtiff.map}` and `crates/tiff-ffi/src/{lib,field,getfield,handlers,reader,color,stubs}.rs`
  - Build artifact: `target/release/libtiff.so` (`SONAME=libtiff.so.6`) and `target/release/libtiff.a` (16,741 total lines across R2 sources/headers/tests)

## Architecture Summary

- **`tiff-core` (`#![forbid(unsafe_code)]`):**
  - Wraps `image-tiff` (`0.11.3`) with a synthetic-TIFF trick for clean reuse of codec pipelines, adding full `libtiff` directory/tag semantics, `TIFFField` metadata (`STANDARD_FIELDS`, 282 entries), `tif_strip.c`/`tif_tile.c` `_64` size formulas, CCITT 1-D Modified Huffman + FillOrder=2 bit reversal + LSB old-style LZW (`quad-lzw-compat`), horizontal/FP predictors in host byte order, YCbCr packed/upsampled modes, `TIFFReadRGBAImage[Oriented]`, and per-document allocation limits.
- **`tiff-ffi` + `trampoline.c`:**
  - `cdylib` (`SONAME=libtiff.so.6`) + `staticlib` exporting all 204 `FUNC` symbols across the 9 `LIBTIFF_4.*` version nodes in `crates/tiff-ffi/libtiff.map`.
  - Attaches ELF `.symver` directives via `global_asm!` to the 192 Rust exports (because `rustc` passes an anonymous cdylib version script ahead of `-Wl,--version-script`), while the 12 C symbols defined in `crates/trampoline.c` receive versions from `libtiff.map`.
  - Wraps every FFI entry point in `catch_unwind` (`guard`), tracks per-IFD arena allocations for borrowed `TIFFGetField` outputs, bridges `TIFFClientOpen` C callbacks to `Read + Seek`, and exposes color (`TIFFYCbCrToRGB`, `TIFFCIELabToRGB`) and read-path entry points plus explicit write-path stubs.

## Reviewer-Caught Bugs & Fixes (R2.1–R2.3)

1. **`fields.rs` column transposition & tag width (R2.1a review):**
   - `pass_count` and `ok_to_change` were swapped across 189 rows of `STANDARD_FIELDS`; `tag` was `u16` (truncating `>= 65536` pseudo-tags such as `TIFFTAG_JPEGQUALITY`/`JPEGCOLORMODE`); `find_field` omitted the `TiffDataType::Any` (`TIFF_ANY`) wildcard match.
   - R2.3 also added codec tags `Group3Options` (292) and `Group4Options` (293) to `STANDARD_FIELDS` (280 -> 282 entries), removing spurious `unknown tag 292` warnings on fax images.
2. **Old-style LSB LZW & directory boundary (R2.1b review):**
   - Fixed `decode_lzw_lsb` to use `weezl::BitOrder::Lsb` with 8-bit initial code size (`quad-lzw-compat.tiff` RGBA match) and added `is_last_directory()`.
3. **`ClientReader::read` EOF handling (R2.3 review, `crates/tiff-ffi/src/reader.rs`):**
   - Returned `Err(UnexpectedEof)` when the C `readproc` callback returned `0` bytes at EOF, breaking Rust `Read` consumers that expect `Ok(0)` at EOF; fixed to return `Ok(0)`.
4. **`handlers.rs` initialization race (R2.3 review, `crates/tiff-ffi/src/handlers.rs`):**
   - Replaced `AtomicUsize::swap` initialization in `ensure_initialised()` (where a concurrent second thread could observe uninitialized globals before defaults finished storing) with `std::sync::Once`.
5. **`JPEGCOLORMODE_RGB` upsampled decoding (R2.3 review, `decode.rs` / `rgba.rs` / `getfield.rs`):**
   - Pillow sets `TIFFSetField(tif, TIFFTAG_JPEGCOLORMODE, 1)` (`JPEGCOLORMODE_RGB`) before reading JPEG-compressed YCbCr tiles (`quad-tile.jpg.tiff`). Previously `tiff-ffi` recorded `handle.jpeg_color_mode = 1` without setting `doc.geometry.upsampled = true` or converting YCbCr triples to RGB, causing `TIFFTileSize` to return 24576 instead of 49152 (`OSError('decoder error -2')` in Pillow).
   - Wired `TiffDocument::set_jpeg_color_mode` to update `geometry.upsampled` (resetting on directory change), convert decoded YCbCr triples in place via `rgba::ycbcr_to_rgb_in_place`, and added `jpeg_color_mode_rgb_upsamples_ycbcr_tile` in `decode_tests.rs`.

## Verification Results

All checks below were run after the final R2.3 edit:

- **`cargo test --workspace --offline`:** 54 passed, 0 failed (`30` unit tests in `tiff-core`, `14` in `decode_tests`, `3` in `oracle_parity`, `7` in `synthetic`), 0 warnings.
- **Release build & ELF ABI:**
  - `cargo build --release --offline`: built `target/release/libtiff.so` and `target/release/libtiff.a` with 0 warnings.
  - `readelf -d target/release/libtiff.so | grep SONAME`: `Library soname: [libtiff.so.6]`.
  - Symbol version verification (`/tmp/sariel/libtiff/qwen4_bench/check_map.rb`): `matched: 204, missing: 0, extra: 0, version mismatch: 0`.
  - Note: `abidiff` is not installed on this host.
- **C API smoke test (`/tmp/sariel/libtiff/r2_2_smoke` linked directly against Rust `libtiff.so.6`):** `56 checks, 0 failures` (version, error/warning `va_list` formatting, `_TIFFmalloc`/`realloc`/`memcpy`/`memset`, `TIFFOpenOptions`, `TIFFGetField[Defaulted]`, field registry, `JPEGCOLORMODE`, strip/scanline/tile/raw/RGBA reads).
- **C-vs-Rust API parity probe (`/tmp/sariel/libtiff/r2_3_parity` across all 90 `.tif`/`.tiff` files in `upstream/libtiff/test/images` + `upstream/image-tiff/tests/images`):**
  - `open_both=87/90` (Rust rejects the 2 copies of `logluv-3c-16b.tiff` and `test_ifd_loop_to_self.tif` at open time).
  - `geom_match=87/87` (`w`, `h`, `bps`, `spp`, `compression`, `photometric`, `planar`, `orientation`, `tiled`, `tw`, `tl`, `nd`, `ns`, `nt`, `scanline_size`, `strip_size`, `tile_size`).
  - `client_open=87/87` (`TIFFClientOpen` in-memory stream + EOF `0` return).
  - `sok_exact=86/87` (`TIFFReadScanline` exact hash parity on all 86 non-OJPEG images; differs only on OJPEG `ojpeg_chewey_subsamp21_multi_strip.tiff`).
  - `cok_exact=80/87` (exact strip/tile parity on all lossless images; differs on 3 OJPEG `comp=6` and 4 JPEG `comp=7` IDCT-rounding images).
  - `rok_exact=63/87` (`TIFFReadRGBAImageOriented`; 17 differences are `12-bit`/`32-bit`/`fp16` images where Rust succeeds and C refuses; 3 OJPEG; 4 JPEG IDCT rounding).
  - `quad-tile.jpg.tiff` `JPEGCOLORMODE_RGB`: C and Rust both report `jcm=1:49152`.
- **Unmodified binary consumers via `LD_PRELOAD=/tmp/sariel/libtiff/libtiff.so.6`:**
  - **Pillow 13.0.0** on `upstream/libtiff/test/images/*.tif*` (31 files): system `libtiff.so.6` loads 28, Rust loads the exact same 28 (`sys_ok=28 rust_ok=28`). `24/28` match MD5 byte-for-byte; `quad-tile.jpg.tiff` decodes to RGB `(512, 384)` with `max_diff=4`, `mean_diff=0.163`; the remaining 3 are OJPEG (`comp=6`).
  - **ImageMagick (`magick`):** `tiff.so` coder links `libtiff.so.6`; `magick identify` succeeded on all 4 tested images (`quad-tile.jpg.tiff`, `minisblack-1c-8b.tiff`, `palette-1c-8b.tiff`, `rgb-3c-8b.tiff`) and `magick` converted `quad-tile.jpg.tiff` to PNG cleanly.
  - **Poppler (`pdftoppm 26.07.0`):** dynamic link resolution under `LD_PRELOAD` succeeded (`pdftoppm -h`). (Write paths needed for `pdftoppm -tiff` conversion are stubbed until R4.)

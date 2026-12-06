# Milestone R6.1: 204-Symbol ABI Parity, Vendored Codec Hardening, and FFI Fixes

## Scope

- Audited pure-Rust codec dependencies and vendored local `[patch.crates-io]` forks under [vendor/](file:///home/sariel/prog/26/ai/libtiff/vendor) for un-guardable decoder/encoder panics and missing YCbCr raw extraction:
  - `vendor/image-webp` (`0.2.5`): replaced panicking Huffman table asserts with `Err(DecodingError::HuffmanError)` in [huffman.rs](file:///home/sariel/prog/26/ai/libtiff/vendor/image-webp/src/lossless/decoder/huffman.rs).
  - `vendor/fax` (`0.2.7`): guarded backward `Mode::Vertical` (`a1_i32 < a0 as i32`) and `a0 == 0 && a1 == 0` underflow in [decoder.rs](file:///home/sariel/prog/26/ai/libtiff/vendor/fax/src/decoder.rs) and [encoder.rs](file:///home/sariel/prog/26/ai/libtiff/vendor/fax/src/encoder.rs).
  - `vendor/zune-jpeg` (`0.5.15`): fixed asymmetric/multi-SOS sampling factor panics, fixed CMYK/YCCK RGBA strides, and added `JpegDecoder::decode_raw_ycbcr_tiff_packed` across [mcu.rs](file:///home/sariel/prog/26/ai/libtiff/vendor/zune-jpeg/src/mcu.rs), [mcu_prog.rs](file:///home/sariel/prog/26/ai/libtiff/vendor/zune-jpeg/src/mcu_prog.rs), [worker.rs](file:///home/sariel/prog/26/ai/libtiff/vendor/zune-jpeg/src/worker.rs), and [decoder.rs](file:///home/sariel/prog/26/ai/libtiff/vendor/zune-jpeg/src/decoder.rs).
- Closed upstream FFI and core parity gaps:
  - `ExtR` non-zero stop propagation in [trampoline.c](file:///home/sariel/prog/26/ai/libtiff/crates/trampoline.c) and [handlers.rs](file:///home/sariel/prog/26/ai/libtiff/crates/tiff-ffi/src/handlers.rs).
  - `TIFFReadFromUserBuffer` across active codecs and `raw_decode` packed YCbCr JPEG support in [decode.rs](file:///home/sariel/prog/26/ai/libtiff/crates/tiff-core/src/decode.rs) and [lib.rs](file:///home/sariel/prog/26/ai/libtiff/crates/tiff-ffi/src/lib.rs).
  - `_TIFFClampDoubleToUInt32(NaN) == u32::MAX` in [color.rs](file:///home/sariel/prog/26/ai/libtiff/crates/tiff-ffi/src/color.rs).
  - Per-codec `TIFFGetMaxCompressionRatio` parity in [field.rs](file:///home/sariel/prog/26/ai/libtiff/crates/tiff-ffi/src/field.rs).
  - Default `map`/`unmap` client proc pointers, `u32::MAX` cursor initialization (`TIFFCurrentRow` / `TIFFCurrentStrip` / `TIFFCurrentTile`), `TIFFReadEXIFDirectory` / `TIFFReadGPSDirectory` custom-field installation (`GPSTAG_VERSIONID`), and `TIFFPrintDirectory` `"Image Width / Image Length"` formatting in [lib.rs](file:///home/sariel/prog/26/ai/libtiff/crates/tiff-ffi/src/lib.rs).
- Added 204-symbol differential parity suite: [compat/r6_204_symbols.c](file:///home/sariel/prog/26/ai/libtiff/compat/r6_204_symbols.c) and [compat/r6a_api_verify.rb](file:///home/sariel/prog/26/ai/libtiff/compat/r6a_api_verify.rb).

## Verified Checks (post-final-edit)

- `cargo test --workspace --offline`: `91 passed; 0 failed; 0 ignored` (`57 + 15 + 3 + 7 + 7 + 2`).
- `cargo build --release --offline`: built clean.
- `ruby compat/r6a_api_verify.rb`:
  - `symbols_linked=204/204 missing=` (verified via `nm -D -u` against `compat/r0_abi_inventory.json`).
  - `sym204`: `sys_ok=true`, `rust_ok=true`, `diffs=0` across all 52 output lines (groups A–F, `TIFFReadFromUserBuffer`, RGBA, rational precision, and tag matrix).
  - `open_options` (adapted `upstream/libtiff/test/test_open_options.c`): `sys_ok=true`, `rust_ok=true`.
- `ruby-audit compat/r6a_api_verify.rb` & `ruby-static-analysis compat/r6a_api_verify.rb`: passed (`6 methods compliant`, `0` RuboCop offenses).
- `ruby compat/r3_upstream_read.rb`: `raw_decode: system=PASS rust=PASS`, `r3_api_suite`: `26/26 passed` (system & rust), `divergences: 0`.
- `ruby compat/r4a_write_verify.rb`: `ALL R4A CHECKS PASSED` (`symbol_map` `204/204`, `5/5` upstream C, `8/8` C oracle hashes, Pillow/ImageMagick/Poppler).
- `ruby compat/r4b_verify.rb`: `6/6` upstream tests passed + cross-oracle PASS.
- `ruby compat/r4c_verify.rb`: `6/6` upstream tests passed + codec cross-oracle + corpus RGBA + Pillow roundtrips PASS.
- `ruby compat/r3p_corpora_check.rb`: `48/48` CVE PoCs SAFE across system/C ASan/Rust; `libtiffpic` Pillow `61` cases (`30` identical, `28` both_failed, `3` expected pixel tolerance diffs).

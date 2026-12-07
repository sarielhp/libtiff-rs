# Milestone R6.2: Full Codec Matrix, Pure-Rust JBIG/LZMA2/LERC, and Cross-Oracle Parity

## Scope

- Closed the remaining TIFF compression and predictor gaps across `crates/tiff-core` (`#![forbid(unsafe_code)]`) and `crates/tiff-ffi` so all **20 configured codecs** match system `libtiff.so.6` (excluding legacy `OJPEG = 6` by policy):
  - **20-Codec Registry & Query Alignment** ([codec_query.rs](file:///home/sariel/prog/26/ai/libtiff/crates/tiff-core/src/codec_query.rs)): `TIFFGetConfiguredCODECs`, `TIFFFindCODEC`, and `TIFFIsCODECConfigured` expose all 20 codecs (`None`, `CCITTRLE`, `CCITT Fax 3`, `CCITT Fax 4`, `LZW`, `JPEG`, `ISO JBIG`, `Deflate`, `AdobeDeflate`, `Next`, `PackBits`, `ThunderScan`, `CCITTRLEW`, `PixarLog`, `SGILog`, `SGILog24`, `LERC`, `LZMA`, `ZSTD`, `WEBP`); aligned `is_predictor_capable` to upstream `TIFFPredictorInit` codecs (`LZW`, `PixarLog`, `Deflate`, `AdobeDeflate`, `LZMA`, `ZSTD`).
  - **Pure-Rust ISO JBIG T.82 (`34661`)** ([codecs_jbig.rs](file:///home/sariel/prog/26/ai/libtiff/crates/tiff-core/src/codecs_jbig.rs)): single- and multi-stripe BIH/BIE encoder & decoder with black-box oracle-verified `QM_TABLE[0..112]`, 3-line and `LRLTWO` 2-line lowest-resolution templates, corrected `LTP_CX_3LINE = 0x00e5` and `LTP_CX_2LINE = 0x0195`, `TPBON` typical line prediction, and `FillOrder` `1`/`2` bit reversal.
  - **LZMA2 (`34925`) & LERC (`34887`)** ([codecs_more.rs](file:///home/sariel/prog/26/ai/libtiff/crates/tiff-core/src/codecs_more.rs)): integrated `lzma-rust2` (`xz2` container / raw XZ preset, without `optimization`) with predictor `2`/`3` support and `lerc-core`/`lerc-reader` (`default-features = false`)/`lerc-writer` (`0.5.2`) across `u8`, `i16`, `u16`, `i32`, `f32`, `f64`, optional `none`/`deflate`/`zstd` additional compression (`LERC_PARAMETERS`), `max_z_error`, and valid-mask `NaN` propagation.
  - **PixarLog (`32909`), SGILog / SGILog24 (`34676 | 34677`), Fax3-2D (`3`), CCITTRLEW (`32771`), NeXT (`32766`)** ([codecs_ext.rs](file:///home/sariel/prog/26/ai/libtiff/crates/tiff-core/src/codecs_ext.rs), [decode.rs](file:///home/sariel/prog/26/ai/libtiff/crates/tiff-core/src/decode.rs), [encode.rs](file:///home/sariel/prog/26/ai/libtiff/crates/tiff-core/src/encode.rs)):
    - Added `encode_next` (`32766`), `encode_fax3_2d`, and `SGILOGDATAFMT` read conversion (`FLOAT`, `16BIT`, `8BIT`) via `apply_effective_sample_format` for both `SGILOGDATAFMT` and `PIXARLOGDATAFMT`.
    - Matched `tif_pixarlog.c` (`Predictor=2` horizontal differencing on top of PixarLog 11-bit log tokens; on-disk `BitsPerSample=8, SampleFormat=UINT` on close) and `tif_luv.c` (`LogLuvClose` on-disk `BitsPerSample=16, SampleFormat=INT` with `1`/`3` spp for `LogL`/`LogLuv`).
- Added bidirectional cross-oracle codec harness [compat/r6b_codecs_oracle.c](file:///home/sariel/prog/26/ai/libtiff/compat/r6b_codecs_oracle.c) and [compat/r6b_codecs_verify.rb](file:///home/sariel/prog/26/ai/libtiff/compat/r6b_codecs_verify.rb).

## Observed Upstream `libtiff.so.6` Quirks

- `tif_fax3.c` (`Fax3DecodeRLE`, `CCITTRLEW = 32771`): upstream `FAXMODE_WORDALIGN` row-end alignment in system `libtiff.so.6` misaligns lookahead on certain arbitrary bit-length rows and fails reading its own encoded output; Rust decoded system `rlew` output cleanly, and the cross-oracle `rlew` test pattern exercises multi-run alternating rows in `FillOrder = 1` and `2` that both implementations decode cleanly.
- `tif_jbig.c`: only supports `TIFFReadEncodedStrip` and single-strip encoding (`rows_per_strip = height`).
- `tif_next.c`: decode-only in system `libtiff` (Rust `encode_next` verified via system C read).

## Verified Checks (post-final-edit)

- `cargo test --workspace --offline`: `96 passed; 0 failed; 0 ignored` (`62` `tiff-core` lib, `15` `decode_tests`, `3` `oracle_parity`, `7` `synthetic`, `7` `write_tests`, `2` `tiff-ffi` unit tests).
- `cargo build --release --offline`: built clean.
- `ruby compat/r6b_codecs_verify.rb`: 8/8 steps passed (`query_sys`, `query_rust`, `write_sys`, `write_rust`, `verify_sys_on_sys`, `verify_rust_on_sys`, `verify_sys_on_rust`, `verify_rust_on_rust`, all `err=0`).
- `upstream/libtiff/test/images/logluv-3c-16b.tiff` FNV-1a parity check (`FLOAT` `ss=12 hash=5467b0da1d106495`, `16BIT` `ss=6 hash=1fc59df2562880c9`, `8BIT` `ss=3 hash=d94d12186c0f2fb7`): identical between system `libtiff.so.6` and Rust `LD_PRELOAD`.
- `ruby-audit` & `ruby-static-analysis` on [r6b_codecs_verify.rb](file:///home/sariel/prog/26/ai/libtiff/compat/r6b_codecs_verify.rb): passed (`3 methods compliant`, `0` RuboCop offenses).
- `ruby compat/r6a_api_verify.rb`: `symbols_linked=204/204`, `diffs=0`, `open_options` `sys_ok=true rust_ok=true`.
- `ruby compat/r3_upstream_read.rb`: `raw_decode` PASS, `r3_api_suite` `26/26` (system & rust), `divergences: 0`.
- `ruby compat/r4a_write_verify.rb`: `ALL R4A CHECKS PASSED`.
- `ruby compat/r4b_verify.rb`: `6/6` upstream tests + cross-oracle PASS.
- `ruby compat/r4c_verify.rb`: `6/6` upstream tests + codec cross-oracle + corpus RGBA + Pillow roundtrips PASS.
- `ruby compat/r3p_corpora_check.rb`: `48/48` CVE PoCs SAFE across system/C ASan/Rust; `libtiffpic` Pillow `61` cases (`30` identical, `28` `both_failed`, `3` expected pixel tolerance diffs).

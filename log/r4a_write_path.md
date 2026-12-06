# Log: Milestone R4a — Sequential Create & Write Path (`"w"`, `"wb"`, `"wl"`, `"w8"`)

- **Date:** 2026-12-06
- **Deliverables:**
  - [crates/tiff-core/src/encode.rs](file:///home/sariel/prog/26/ai/libtiff/crates/tiff-core/src/encode.rs) (`#![forbid(unsafe_code)]` sequential ClassicTIFF / BigTIFF write engine)
  - Updated [crates/tiff-core/Cargo.toml](file:///home/sariel/prog/26/ai/libtiff/crates/tiff-core/Cargo.toml), [crates/tiff-core/src/lib.rs](file:///home/sariel/prog/26/ai/libtiff/crates/tiff-core/src/lib.rs), [crates/tiff-core/src/tags.rs](file:///home/sariel/prog/26/ai/libtiff/crates/tiff-core/src/tags.rs), [crates/tiff-core/src/decode.rs](file:///home/sariel/prog/26/ai/libtiff/crates/tiff-core/src/decode.rs)
  - Updated [crates/tiff-ffi/src/reader.rs](file:///home/sariel/prog/26/ai/libtiff/crates/tiff-ffi/src/reader.rs), [crates/tiff-ffi/src/lib.rs](file:///home/sariel/prog/26/ai/libtiff/crates/tiff-ffi/src/lib.rs), [crates/tiff-ffi/src/getfield.rs](file:///home/sariel/prog/26/ai/libtiff/crates/tiff-ffi/src/getfield.rs), [crates/tiff-ffi/src/stubs.rs](file:///home/sariel/prog/26/ai/libtiff/crates/tiff-ffi/src/stubs.rs), [crates/trampoline.c](file:///home/sariel/prog/26/ai/libtiff/crates/trampoline.c)
  - Added [crates/tiff-core/tests/write_tests.rs](file:///home/sariel/prog/26/ai/libtiff/crates/tiff-core/tests/write_tests.rs), [compat/r4a_write_verify.rb](file:///home/sariel/prog/26/ai/libtiff/compat/r4a_write_verify.rb), [compat/r4a_write_summary.json](file:///home/sariel/prog/26/ai/libtiff/compat/r4a_write_summary.json)

## Key Implemented Behavior & Bugfixes Caught by Oracle/Consumer Testing

1. **Pure-Rust Write Engine (`crates/tiff-core/src/encode.rs`, `decode.rs`):**
   - Header/IFD writing for ClassicTIFF (`"w"`, `"wb"`, `"wl"`) and BigTIFF (`"w8"`, `"w8b"`), sequential directory chaining, aligned external tag value blocks, mandatory sample/strile tags, and ClassicTIFF 32-bit range validation (`LONG8`/`SLONG8`/`IFD8`).
   - Compressions: Uncompressed (`1`), CCITT G4 (`4` via `fax34::encoder`), LZW MSB (`5` via `weezl`), Deflate/Adobe Deflate (`8`/`32946` via `flate2`), PackBits (`32773`), Zstd (`50000` via `zstd`), plus `Predictor=2` horizontal differencing, `Predictor=3` floating-point byte-plane differencing, host/file byte swapping, and `FillOrder=2` bit reversal.
   - Added `IoBackend<R>` (`Read(Decoder<R>) | Write(R)`) and `TiffWriteState` into `TiffDocument` supporting `write_scanline`, `write_encoded_strip`, `write_raw_strip`, `write_encoded_tile`, `write_raw_tile`, `write_tile`, `flush_data`, `flush`, `rewrite_directory`, `write_directory`, `finish_write`, `set_field`, `unset_field`, `setup_strips`, `write_check`, `set_compression_scheme`.
2. **C ABI Write Path & Trampoline (`trampoline.c`, `getfield.rs`, `reader.rs`, `stubs.rs`, `lib.rs`):**
   - Implemented `std::io::Write` for `FileReader`, `ClientReader` (`write_proc`), and `ReaderKind`; updated `TIFFOpenExt`/`TIFFFdOpenExt`/`TIFFClientOpenExt` for `'w'` modes and `TIFFClose` to flush/write dirty directories before teardown.
   - Replaced `TIFFVSetField` stub with dynamic metadata-driven `va_list` decoding (`tiff_ffi_set_field_meta` / `tiff_ffi_set_field_value`) covering pseudo-tags (`65537..=65599`), scalar integer/promoted-float/ASCII tags, `U16Pair`, `ColorMap`/`TransferFunction` 3-plane pointers, `C0` fixed arrays, and `C16`/`C32` pass-count arrays.
   - Implemented `TIFFWriteScanline`, `TIFFWriteEncodedStrip`, `TIFFWriteRawStrip`, `TIFFWriteEncodedTile`, `TIFFWriteRawTile`, `TIFFWriteTile`, `TIFFWriteDirectory`, `TIFFRewriteDirectory`, `TIFFFlush`, `TIFFFlushData`, `TIFFWriteCheck`, `TIFFSetupStrips`, `TIFFUnsetField`, `TIFFSetCompressionScheme`, and `TIFFWriteBufferSetup` while preserving all `.symver` directives (`libtiff.map`).
3. **Interoperability Bugs Caught & Fixed:**
   - **Pillow `TIFFClientOpen` + `TIFFFlush` ordering:** Pillow flushes its output buffer right after calling `TIFFFlush` (before `TIFFClose`). Upgrading `flush()` to call `rewrite_directory()` when dirty (tracking `flushed_link_pos` so a follow-up `TIFFWriteDirectory` or `TIFFClose` doesn't duplicate or lose the directory) resolved Pillow save parity across all modes/codecs.
   - **PackBits row boundaries (`tif_packbits.c` parity):** `encode_packbits` now encodes row-by-row (`src.chunks(row_len)`) so packets never cross scanlines during row-by-row `TIFFReadScanline` reads by C `libtiff`.
   - **CCITT G4 bit polarity (`tif_fax3.c` parity):** Mapped bit `0` -> `Color::White` and bit `1` -> `Color::Black` independent of `Photometric` (`BlackIsZero` vs `WhiteIsZero`), matching C `libtiff`'s `Fax3Encode`/`Fax3Decode` across Pillow and ImageMagick `Group4` writes.
   - **Embedded-NUL `InkNames` (tag 333) & BigTIFF `SignedBig` lists (`decode.rs`):** Added `read_raw_ifd_ascii` for tag `333` and `IfdValue::SignedBig` list decoding in `tag_value_from_list`, plus ClassicTIFF `LONG8`/`SLONG8`/`IFD8` narrow coercion on encode and NULL-plane rejection for `TransferFunction`.

## Verification Results (Post-Final-Edit)

- **`ruby-audit` & `ruby-static-analysis` on [compat/r4a_write_verify.rb](file:///home/sariel/prog/26/ai/libtiff/compat/r4a_write_verify.rb):** `9` methods compliant, `0` RuboCop offenses, exit `0`.
- **`cargo test --workspace --offline`:** `58` passed (`30` unit, `15` decode_tests, `3` oracle_parity, `7` synthetic, `3` write_tests), `0` failed, `0` warnings.
- **Symbol Map (`check_map.rb`):** `matched: 204`, `missing: 0`, `extra: 0`, `version mismatch: 0`.
- **Upstream C Public-ABI Write+Read Tests (`LD_PRELOAD`):** `5/5` passed (`ascii_tag`, `short_tag`, `long_tag`, `strip_rw`, `transferfunc`, exit `0`).
- **C-vs-Rust Write Cross-Oracle (`c_oracle`):** `8/8` exact FNV-1a hashes across all four read/write pairings (`Rust->Sys`, `Rust->Rust`, `Sys->Rust`, `Sys->Sys`) covering `"wl"`, `"wb"`, `"w8"`, `None`, `LZW`+Pred2, `Deflate`+Pred2+`ExtraSamples`, `PackBits` 16-bit, `Zstd`, tiled RGB+f32 multipage+`UnsetField`+`TIFFFlush`, `TIFFClientOpen`, and `TIFFFdOpen`.
- **Real Consumers Writing Under `LD_PRELOAD` & Verified Under System `libtiff.so.6`:**
  - **Pillow 13.0.0:** `7/7` exact pixel SHA256 parity (`raw`, `tiff_lzw`, `tiff_deflate`, `packbits`, `group4` 1-bit, palette `"P"`, 3-frame `save_all=True`).
  - **ImageMagick (`magick`):** `5/5` exact pixel SHA256 parity (`None`, `LZW`, `Zip`, tiled `16x16` LZW, `Group4`).
  - **Poppler (`pdftoppm -tiff`):** `4/4` exact pixel SHA256 parity (`default`, `lzw`, `deflate`, `packbits` across a 2-page PDF).

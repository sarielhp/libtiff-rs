# Milestone R6.4 — Extended Compatibility Suite & Deep ABI Parity Fixes

## Scope

Milestone R6.4 expands compatibility testing across remaining upstream C tag coverage, header byte-parity, C++ `libtiffxx.so.6` streams, Ghostscript (`libgs.so.10`) TIFF devices, multi-threaded concurrency, and deep edge-case cross-oracle checks.

## 1. Compatibility Bugs Found and Fixed

1. **`TIFFTAG_INKNAMES` (`333`) -> `TIFFTAG_NUMBEROFINKS` (`334`) auto-derivation (`upstream/libtiff/test/test_write_read_tags.c`):**
   - `crates/tiff-ffi/src/getfield.rs`: `tiff_ffi_set_field_value` now validates NUL termination at the end of `TIFFTAG_INKNAMES` (`333`), counts NUL-delimited ink names, and automatically sets `TIFFTAG_NUMBEROFINKS` (`334`), matching `tif_dir.c:586-632`.
   - With a static-table shim for internal `_TIFFGetFields()`, upstream `test_write_read_tags.c` now passes both **ClassicTIFF** and **BigTIFF** across all TIFF, GPS, and EXIF tag definitions under `LD_PRELOAD` (exit `0`).
2. **CCITT Group 3 1-D `GROUP3OPT_FILLBITS` (`T4Options & 4`, Ghostscript `tiffg3`):**
   - `crates/tiff-core/src/codecs_ext.rs` & `crates/tiff-core/src/encode.rs`: added `encode_fax3_with_options(..., fill_bits)` and wired `info.group3_options & 0x4 != 0` so pre-EOL zero fill bits byte-align each EOL end (`00 01`) like `libtiff` C `Fax3Encode`.
   - `crates/tiff-core/src/decode.rs`: removed erroneous post-`skip_eol` `byte_align` discard in `decode_modified_huffman` when `expect_eol` is true (`compression == 3`), preventing scanline bit corruption when `T4Options & 4` is set.
   - Added unit and integration regression tests (`fax3_fillbits_roundtrip_aligns_eols_to_byte_boundary`, `fax3_fillbits_scanline_roundtrip`).
3. **`TIFFCheckpointDirectory` mid-strip scanline preservation (`r6d_mt_edge.c`):**
   - `crates/tiff-core/src/decode.rs`: added `flush_pending: bool` to `write_dir_inner` and passed `false` from `checkpoint_directory()` (`imagedone = FALSE` in upstream `tif_dirwrite.c:298`), preventing `TIFFCheckpointDirectory` from flushing and discarding an in-progress partial scanline strip buffer mid-strip.
   - Added regression test `checkpoint_mid_strip_preserves_buffered_rows` in `crates/tiff-core/tests/write_tests.rs`.
4. **Unset `RowsPerStrip` (`278`) default omission (`r6d_mt_edge.c`):**
   - `crates/tiff-core/src/encode.rs`: omit tag `278` from the serialized IFD when `info.rows_per_strip == u32::MAX` (unset), matching C `tif_dirwrite.c:673` so `TIFFGetFieldDefaulted(TIFFTAG_ROWSPERSTRIP)` returns `0xffffffffu` (`u32::MAX`).

## 2. Extended Compatibility Verification (`compat/r6d_compat_verify.rb`)

- Audited with `/home/sariel/prog/standards/ruby/bin/ruby-audit` (`10 methods compliant`) and `/home/sariel/prog/standards/ruby/bin/ruby-static-analysis` (`0` offenses).
- **Headers:** `include/{tiff.h, tiffio.h, tiffvers.h, tiffconf.h}` byte-for-byte identical to `/usr/include/x86_64-linux-gnu/` (`4.7.2`).
- **Upstream `test_write_read_tags.c`:** ClassicTIFF + BigTIFF pass under both System C (`exit 0`) and Rust `LD_PRELOAD` (`exit 0`).
- **C++ `libtiffxx.so.6` (`TIFFStreamOpen`):** Read+write roundtrip compiled against `./include`, System binary, and `LD_PRELOAD` all produce matching `HASH=db9fb5c5`.
- **Ghostscript (`gs`, `libgs.so.10`) 4-way cross-oracle:** `tiffg4`, `tiffg3`, `tiffg32d`, `tiffcrle`, `tifflzw`, `tiffpack`, `tiffgray`, `tiff24nc`, `tiff32nc`, `tiff48nc`, `tiff64nc` (`PAGES=2`, identical hashes across all 4 write/read combinations) plus all 10 `tiffsep` separation TIFFs (`ok=true`).
- **Concurrency & Deep Edge Oracle (`compat/r6d_mt_edge.c`, `compat/r6d_edge_oracle.c`):**
  - 8 pthreads concurrent LZW/Deflate/PackBits/BigTIFF/ClassicTIFF + `TIFFSetTagExtender` + `TIFFCheckpointDirectory` + 4-bpp Palette + per-handle `TIFFErrorHandlerExtR` + separate-plane defaulted tags: identical `T0..T7` and `DEFAULTS_PLANAR_HASH=e92ef975`.
  - `TIFFClientOpen`, `TIFFCreateCustomDirectory`/`TIFFWriteCustomDirectory`/`TIFFReadCustomDirectory` (`_TIFFGetExifFields`), `TIFFUnlinkDirectory` middle-directory unlink, `2-bpp` gray RGBA, `32-bit` float separate-plane LZW FloatingPoint Predictor tiles, `TIFFDefaultStripSize`/`TIFFDefaultTileSize`/`TIFFScanlineSize64`, and `TIFFGetVersion`: identical System C vs Rust outputs (`CUSTOM_CLIENT_OK=1 VER_MATCH=1`, `EDGE_FORMATS_HASH=6f4736d4`).

## 3. Full Post-Final-Edit Suite Counts

- `cargo test --workspace --offline`: **101/101 passed** (`64` `tiff-core` unit, `16` `decode_tests`, `3` `oracle_parity`, `7` `synthetic`, `9` `write_tests`, `2` `tiff-ffi` unit).
- `cargo build --release --offline`: succeeded.
- `ruby compat/r6d_compat_verify.rb`: `ALL R6D EXTENDED COMPATIBILITY CHECKS PASSED`.
- `ruby compat/r6c_ecosystem_verify.rb`: all `geo_gdal_*`, `qt6_*`, and `magick_*` checks `ok=true`.
- `ruby compat/r6b_codecs_verify.rb`: all `query_*`, `write_*`, and `verify_*` cross-oracle checks `ok=true`.
- `ruby compat/r6a_api_verify.rb`: `symbols_linked=204/204`, `sym204` (`diffs=0`), `open_options: sys_ok=true rust_ok=true`.
- `ruby compat/r3_upstream_read.rb`: `raw_decode` PASS, `r3_api_suite` `26/26` PASS (`divergences: 0`).
- `ruby compat/r4a_write_verify.rb`: `ALL R4A CHECKS PASSED` (`symbol_map` `204/204`, `5` upstream C, `8` C oracle hashes, `7` Pillow, `5` ImageMagick, `4` Poppler).
- `ruby compat/r4b_verify.rb`: Upstream R4b `6/6` passed, cross-oracle PASS.
- `ruby compat/r4c_verify.rb`: Upstream R4c `6/6` passed, JPEG/lossless cross-oracle PASS, `6` corpus RGBA checks PASS, `7` Pillow roundtrips PASS.
- `ruby compat/r3p_corpora_check.rb`: `48/48` CVE PoCs SAFE (`system`, `c_asan`, `rust`), `61` `libtiffpic` Pillow cases (`30` identical, `28` both failed, `3` pixel mismatch).

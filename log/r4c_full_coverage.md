# Log: Milestone R4c — Full Codec Coverage, IFD Slot Reuse, Windowed RGBA & Edge Cases

- **Date:** 2026-12-06
- **Deliverables:**
  - Added [crates/tiff-core/src/codecs_ext.rs](file:///home/sariel/prog/26/ai/libtiff/crates/tiff-core/src/codecs_ext.rs): pure-Rust `#![forbid(unsafe_code)]` lossless WebP (`50001`), CCITT Modified Huffman RLE (`2`), Fax3 (`3`) encoding + Fax3 2-D MR (`T4Options & 1`), Thunderscan (`32809`), and SGI LogLuv24/LogLuv32 (`34677`/`34676`) decoding.
  - Added [crates/tiff-core/src/jpeg_encode.rs](file:///home/sariel/prog/26/ai/libtiff/crates/tiff-core/src/jpeg_encode.rs): pure-Rust Baseline DCT (SOF0) JPEG encoder (`7`) for 8-bit grayscale (`spp=1`), verbatim RGB (`spp=3`), and `JPEGCOLORMODE_RGB` (`Photometric=6`).
  - Updated [crates/tiff-core/Cargo.toml](file:///home/sariel/prog/26/ai/libtiff/crates/tiff-core/Cargo.toml) and [crates/tiff-core/src/lib.rs](file:///home/sariel/prog/26/ai/libtiff/crates/tiff-core/src/lib.rs).
  - Updated [crates/tiff-core/src/encode.rs](file:///home/sariel/prog/26/ai/libtiff/crates/tiff-core/src/encode.rs) & [crates/tiff-core/src/decode.rs](file:///home/sariel/prog/26/ai/libtiff/crates/tiff-core/src/decode.rs): contiguous `[IFD table][external values]` slot tracking (`slot_end`, `slot_bytes`, `allow_eof_expand`, `custom_slots`, `active_sub_dir`), deferred dummy `(0,0,0)` striles + in-place `patch_strile_arrays_in_ifd`, `rewrite_field` (`_TIFFRewriteField`), IFD cycle detection on main and SubIFD chains, write-path `MaxSingleMemAlloc` / `MaxCumulatedMemAlloc` enforcement, mixed tile/strip `quad-tile.tif` `HeaderOnly` handling, CCITT RLE scanline byte-alignment, `TIFFTAG_JPEGTABLESMODE` (`65539`), and `sync_write_snapshot` `offset`/`upsampled` preservation.
  - Updated [crates/tiff-core/src/rgba.rs](file:///home/sariel/prog/26/ai/libtiff/crates/tiff-core/src/rgba.rs): `RgbaWindow` / `read_rgba_raster_oriented` (`col_offset`, `row_offset`, padding preservation) and `LOGL` (`32844`) / `LOGLUV` (`32845`) XYZ->sRGB conversion.
  - Updated [crates/tiff-ffi/src/field.rs](file:///home/sariel/prog/26/ai/libtiff/crates/tiff-ffi/src/field.rs), [crates/tiff-ffi/src/lib.rs](file:///home/sariel/prog/26/ai/libtiff/crates/tiff-ffi/src/lib.rs), and [crates/tiff-ffi/src/stubs.rs](file:///home/sariel/prog/26/ai/libtiff/crates/tiff-ffi/src/stubs.rs).
  - Added [compat/r4c_verify.rb](file:///home/sariel/prog/26/ai/libtiff/compat/r4c_verify.rb) and [compat/r4c_summary.json](file:///home/sariel/prog/26/ai/libtiff/compat/r4c_summary.json).

## Verification Results (Post-Final-Edit)

- **`ruby-audit` & `ruby-static-analysis` on [compat/r4c_verify.rb](file:///home/sariel/prog/26/ai/libtiff/compat/r4c_verify.rb):** `9` methods compliant, `0` RuboCop offenses, exit `0`.
- **`cargo test --workspace --offline`:** `84` passed (`54` unit including `16` `codecs_ext` + `8` `jpeg_encode`, `15` `decode_tests`, `3` `oracle_parity`, `7` `synthetic`, `5` `write_tests`), `0` failed, `0` warnings.
- **`ruby compat/r4a_write_verify.rb`:** Passed (`check_map.rb`: `204` matched / `0` missing / `0` extra; `5/5` upstream C; `8/8` C oracle hashes; `7/7` Pillow; `5/5` ImageMagick; `4/4` Poppler).
- **`ruby compat/r4b_verify.rb`:** `6/6` upstream C tests passed; cross-oracle parity passed.
- **`ruby compat/r4c_verify.rb`:**
  - Upstream R4c C tests (`LD_PRELOAD`): `6/6` passed (`rewrite_tag`, `test_IFD_enlargement` `167/167`, `test_ifd_loop_detection`, `test_RGBAImage` `1024/1024`, `defer_strile_loading`, `testtypes`, all exit `0`).
  - Codec write->read cross-oracle (`Rust write -> System C & Rust read`): `PASS` (`jpg_gray max_diff=1`, `jpg_rgb max_diff=3`, `jpg_ycbcr max_diff=4`, `jpg_tile max_diff=4`, `comp=50001 WebP exact`, `comp=2 CCITT RLE exact`, `comp=3 Fax3 exact`).
  - Corpus RGBA parity (`System C <-> Rust`): `text.tif` valid rows `0..320` (`max_diff=0`), `quad-tile.tif` (`max_diff=0`), `fax2d.tif` (`max_diff=0`), `g3test.tif` (`max_diff=0`), `off_luv24.tif` (`max_diff=1`), `off_luv32.tif` (`max_diff=1`).
  - Pillow `save+load` roundtrips under `LD_PRELOAD`: `7/7` passed (`tiff_jpeg` RGB & L, `webp` RGB, `group4`, `group3`, `tiff_deflate` RGBA, `tiff_lzw` RGB).
- **`ruby compat/r3_upstream_read.rb`:** `26/26` API suite parity, `0` divergences (`raw_decode` remains C-only).
- **`ruby compat/r3p_corpora_check.rb`:** `48/48` CVE PoCs `SAFE`; `libtiffpic` Pillow (`61`): `identical=30`, `both_failed=28`, `pixel_mismatch=3` (`behavior_mismatch=0`).
- **`ruby compat/r3_pillow_and_perf.rb`:** `90` images: `identical=59`, `metadata_mismatch=0`, `behavior_mismatch=0`, `pixel_mismatch=7`, `both_failed=24`.

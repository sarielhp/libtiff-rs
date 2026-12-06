# Log: Milestone R4b — Read-Update (`"r+"`), Append (`"a"`/`"w+"`), SubIFDs, EXIF/GPS/Custom Directories & Deferred Striles

- **Date:** 2026-12-06
- **Deliverables:**
  - Updated [crates/tiff-core/src/encode.rs](file:///home/sariel/prog/26/ai/libtiff/crates/tiff-core/src/encode.rs) (`scan_ifd_chain`, `scan_chain_links`, `read_link_target`, `TiffWriteState::from_scanned`, `PendingSubIfds`, shared `serialize_ifd_block`, `write_custom_ifd`, `defer_striles`)
  - Updated [crates/tiff-core/src/decode.rs](file:///home/sariel/prog/26/ai/libtiff/crates/tiff-core/src/decode.rs) (`open_append_with_options`, `open_update_with_options`, `open_header_only_with_options`, `IoBackend::HeaderOnly`, `create_directory`, `create_custom_directory`, `write_custom_directory`, `checkpoint_directory`, `unlink_directory`, `defer_strile_array_writing`, `force_strile_array_writing`, `set_directory_rw`, `next_image_rw`, `last_directory_rw`, `set_write_offset`, contiguous-EOF raw strip append, direct `read_ifd_values_at` decoder)
  - Updated [crates/tiff-ffi/src/field.rs](file:///home/sariel/prog/26/ai/libtiff/crates/tiff-ffi/src/field.rs), [crates/tiff-ffi/src/getfield.rs](file:///home/sariel/prog/26/ai/libtiff/crates/tiff-ffi/src/getfield.rs), [crates/tiff-ffi/src/lib.rs](file:///home/sariel/prog/26/ai/libtiff/crates/tiff-ffi/src/lib.rs), [crates/tiff-ffi/src/stubs.rs](file:///home/sariel/prog/26/ai/libtiff/crates/tiff-ffi/src/stubs.rs)
  - Updated [crates/tiff-core/tests/write_tests.rs](file:///home/sariel/prog/26/ai/libtiff/crates/tiff-core/tests/write_tests.rs)
  - Added [compat/r4b_verify.rb](file:///home/sariel/prog/26/ai/libtiff/compat/r4b_verify.rb) and [compat/r4b_summary.json](file:///home/sariel/prog/26/ai/libtiff/compat/r4b_summary.json)

## Key Implemented Behavior & Fixes

1. **In-Place Read/Update, Append & Unlink (`"r+"`, `"r+h"`, `"rh"`, `"a"`, `"a+"`, `"w+"`, `"wD"`):**
   - `scan_ifd_chain` / `scan_chain_links` index existing ClassicTIFF and BigTIFF IFD chains cleanly even when tail links are truncated.
   - `write_ifd` updates an active existing IFD link in place while preserving `NextIFD`, appends new directories to the chain, and supports `TIFFUnlinkDirectory` (1-based) and `TIFFCheckpointDirectory`.
   - `IoBackend::HeaderOnly` and `open_header_only_with_options` handle `"rh"` solitary-custom-directory opens without failing on missing IFD 0.
2. **SubIFDs, Custom, EXIF & GPS Directories:**
   - Automatic `PendingSubIfds` chaining via tag `330` on new directories (regardless of non-zero caller buffer initialization) and `TIFFCheckpointDirectory` compatibility.
   - `TIFFCreateCustomDirectory`, `TIFFCreateEXIFDirectory`, `TIFFCreateGPSDirectory` (returning `0` on success, `-1` on error and invalidating `curdir` to `u32::MAX`), and `TIFFWriteCustomDirectory` (returning `1` on success).
   - Direct `read_ifd_values_at` IFD parser (with file-length bounds checks on entry tables and out-of-line values) reads custom/EXIF/GPS/SubIFD directories cleanly when no main image IFD is present.
   - Fixed `exif_fields_slice()` boundary in `field.rs`, `FIELD_IGNORE` handling, and `custom_dir_fields` overrides in `getfield.rs` (including suppressing the `DotRange` tag-336 pair special case when overridden by custom fields).
3. **Deferred Striles & Contiguous Raw Append:**
   - `TIFFDeferStrileArrayWriting` (`"wD"` flag / runtime toggle) and `TIFFForceStrileArrayWriting`.
   - Contiguous EOF append (`allow_eof_append`) in `write_raw_strip` / `write_raw_tile` (`TIFFAppendToStrip` behavior), plus `TIFFSetWriteOffset`.

## Verification Results (Post-Final-Edit)

- **`ruby-audit` & `ruby-static-analysis` on [compat/r4b_verify.rb](file:///home/sariel/prog/26/ai/libtiff/compat/r4b_verify.rb):** `6` methods compliant, `0` RuboCop offenses, exit `0`.
- **`cargo test --workspace --offline`:** `60` passed (`30` unit, `15` decode_tests, `3` oracle_parity, `7` synthetic, `5` write_tests), `0` failed, `0` warnings.
- **`ruby compat/r4a_write_verify.rb`:** All R4a regression checks passed (`check_map.rb`: `204` matched, `0` missing, `0` extra, `0` version mismatch; `5/5` upstream C write+read tests; `8/8` C cross-oracle hashes; `7/7` Pillow; `5/5` ImageMagick; `4/4` Poppler).
- **Upstream C R4b Tests (`ruby compat/r4b_verify.rb`, `LD_PRELOAD`):** `6/6` passed (`defer_strile_writing`, `test_append_to_strip`, `test_signed_tags`, `test_directory`, `custom_dir`, `custom_dir_EXIF_231`, all exit `0`).
- **R4b Cross-Oracle Parity (System C `libtiff` <-> Rust `LD_PRELOAD`):** `PASS` (`classic dirs=2 d0=updated-p0 h0=341b43c5 d1=appended-p2 h1=2884eb65`, `big dirs=3 d2=appended-big h2=d3e87fe5`, `custom hx=338b9be5 exp=0.250 spec=EXIF-R4B lat=N`).

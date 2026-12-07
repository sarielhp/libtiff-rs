# Milestone R6.3 — Ecosystem Verification, Codec Fuzzing, and Panic/`unsafe` Hardening

## Scope

Milestone R6.3 validates `target/release/libtiff.so` via `LD_PRELOAD` against external shared-library ecosystems (`libgeotiff.so.5`, `libgdal.so.39`, Qt6 `libqtiff.so`, and ImageMagick `convert`), sweeps `upstream/libtiff/contrib/oss-fuzz/tiff_read_rgba_fuzzer.cc` over all codecs and corpora, and hardens `tiff-core` and `tiff-ffi` against panics, OOM amplification, mutex poisoning, and unchecked FFI slice bounds.

## 1. Ecosystem `LD_PRELOAD` Verification (`compat/r6c_ecosystem_verify.rb`)

- Harnesses added:
  - `compat/r6c_geotiff_gdal.c`: exercises `libgeotiff.so.5` GeoKeys (`GTModelTypeGeoKey`, `GTRasterTypeGeoKey`, `ProjectedCSTypeGeoKey`, model tiepoints/pixel scales, ASCII/double GeoKeys) and `libgdal.so.39` (`LZW` tiled GeoTIFF with overviews via `GDALBuildOverviews`, `DEFLATE` Float32 with Predictor 3, `ZSTD` BigTIFF with Predictor 2, and `LERC` Float32).
  - `compat/r6c_qtiff.cpp`: exercises Qt6 `libqtiff.so` (`QImageWriter` / `QImageReader` with `QBuffer` callbacks across LZW/uncompressed ARGB32 and Grayscale8).
  - ImageMagick `convert`: CLI roundtrips across `LZW`, `Zip`, and `WebP`.
- Fixes landed:
  - `crates/tiff-core/src/error.rs`, `crates/tiff-core/src/decode.rs`, `crates/tiff-ffi/src/lib.rs`: added `OpenOptions::defer_initial_unknown_tag_warnings` and `finish_initial_extender()` so initial unknown-tag warnings wait until after `global_tag_extender()` runs `TIFFMergeFieldInfo` (eliminating false warnings for GeoTIFF tags `33550`, `33922`, `34735`, `34736`, `34737`).
  - `crates/tiff-core/src/decode.rs`, `crates/tiff-ffi/src/lib.rs`: added `reset_sub_directory_zero()` so `TIFFSetSubDirectory(tif, 0)` clears `tif_diroff` without emitting a bogus error (`GDALBuildOverviews` parity).
  - `crates/tiff-core/src/encode.rs`: synchronized `state.append_pos` with live `SeekFrom::End(0)` (`sync_live_eof`) and re-read `next_ifd_offset` from disk before overwriting when `rec.next_ifd_offset == 0`, fixing overlapping multi-handle `"r+"`/`"w+"` overview writes in `GDALBuildOverviews`.
- Verified across all 4 cross-oracle directions (`sys_sys`, `rust_rust`, `sys_rust`, `rust_sys`) for GeoTIFF/GDAL and Qt6, plus ImageMagick `convert` (`LZW`, `Zip`, `WebP`): all checks `ok=true`.

## 2. OSS-Fuzz Harness & Memory/Bounds Hardening

- Built `/tmp/sariel/libtiff/r6c_fuzz/ossfuzz_codec` from `upstream/libtiff/contrib/oss-fuzz/tiff_read_rgba_fuzzer.cc` (`-fsanitize=fuzzer`, linked against `target/release/libtiff.so` via `/tmp/sariel/libtiff/libtiff.so.6`). Note: `-fsanitize=address` binaries trigger shadow-mapping failures in the local sandbox (`rc=139`), so native `-fsanitize=fuzzer` with `-rss_limit_mb` enforcement was used.
- Fixes landed from fuzzing & codec hardening:
  - `crates/tiff-core/src/decode.rs`: `chop_single_uncompressed_strip` validates virtual strip counts >1M against `bytecount0` and a 64 MiB allocation cap before allocating (`chop_single_strip_rejects_huge_virtual_height_without_oom` in `crates/tiff-core/tests/decode_tests.rs`).
  - `crates/tiff-core/src/codecs_jbig.rs`: `decode_jbig` rejects oversized BIE dimensions (`XD * YD`) relative to expected strip geometry before allocation and rejects `MARKER_NEWLEN` growing `yd` past `max_rows` (`rejects_oversized_bie_and_growing_newlen`).
  - `crates/tiff-core/src/codecs_more.rs`: `decode_lerc` validates per-band `(width, height)`, sample vector lengths, and valid-mask lengths before indexing.
  - `crates/tiff-ffi/src/lib.rs` & `crates/tiff-core/src/rgba.rs`: `rgba_image_impl` now decodes directly into caller-supplied `raster` via `read_rgba_raster_oriented` (eliminating duplicate `width * height * 4` buffer allocation), and `read_rgba_contig_streaming` + `write_chunk_sub8` stream `1`/`2`/`4`-bpp integer chunks directly from packed bytes without expanding to `Vec<u64>`.
- Post-final-edit fuzz result (`-max_total_time=10 -rss_limit_mb=2048`): `430,582` runs in `11s` (`39,143 exec/s`), `0` crashes, `0` OOMs; crafted `oom-03e378fd4f63b35492f88ae4b47174b17fbb1387` (`w=3801219, h=25, JBIG`) completed under `-rss_limit_mb=512` in `759 ms`.

## 3. FFI `unsafe`, Panic & Mutex Hardening

- Audited `tiff-ffi` entry points and `tiff-core` panic sites (`tiff-core` keeps `#![forbid(unsafe_code)]`; `Cargo.toml` keeps `panic = "unwind"` because `tiff-ffi` catches panics at C ABI boundaries via `guard` / `catch_unwind`).
- `crates/tiff-ffi/src/color.rs`: wrapped `swab_array` in `guard(...)` and added `checked_mul(size_of::<T>()) <= isize::MAX` (plus `checked_mul(3) <= isize::MAX` in `TIFFSwabArrayOfTriples`).
- `crates/tiff-ffi/src/stubs.rs`: added `usize::try_from` and `<= isize::MAX` slice-length bounds checks to `TIFFWriteScanline` and `TIFFWriteTile`.
- `crates/tiff-ffi/src/field.rs`, `crates/tiff-ffi/src/handlers.rs`, `crates/tiff-ffi/src/lib.rs`: switched `.lock().unwrap()` calls to `.lock().unwrap_or_else(|e| e.into_inner())` for mutex poison recovery across C callbacks.

## 4. Post-Final-Edit Verification Matrix

- `cargo test --workspace --offline`: `98/98` passed (`tiff-core` unit: `63`, `decode_tests`: `16`, `oracle_parity`: `3`, `synthetic`: `7`, `write_tests`: `7`, `tiff-ffi` unit: `2`).
- `cargo build --release --offline`: succeeded.
- `/home/sariel/prog/standards/ruby/bin/ruby-audit compat/r6c_ecosystem_verify.rb`: passed (`5 methods compliant`).
- `/home/sariel/prog/standards/ruby/bin/ruby-static-analysis compat/r6c_ecosystem_verify.rb`: passed (`0` offenses).
- `ruby compat/r6c_ecosystem_verify.rb`: all `geo_gdal_*`, `qt6_*`, and `magick_*` checks `ok=true`.
- `ruby compat/r6b_codecs_verify.rb`: all `query_*`, `write_*`, and `verify_*` cross-oracle checks `ok=true`.
- `ruby compat/r6a_api_verify.rb`: `symbols_linked=204/204`, `sym204` (`diffs=0`), `open_options: sys_ok=true rust_ok=true`.
- `ruby compat/r3_upstream_read.rb`: `raw_decode` PASS, `r3_api_suite` `26/26` system & rust, `divergences: 0`.
- `ruby compat/r4a_write_verify.rb`: `ALL R4A CHECKS PASSED` (`symbol_map` `204/204`, `5` upstream C, `8` C oracle hashes, `7` Pillow, `5` ImageMagick, `4` Poppler).
- `ruby compat/r4b_verify.rb`: Upstream R4b `6/6` passed, cross-oracle PASS.
- `ruby compat/r4c_verify.rb`: Upstream R4c `6/6` passed, JPEG/lossless cross-oracle PASS, `6` corpus RGBA checks PASS, `7` Pillow roundtrips PASS.
- `ruby compat/r3p_corpora_check.rb`: `48/48` CVE PoCs SAFE (`system`, `c_asan`, `rust`), `61` `libtiffpic` Pillow cases (`30` identical, `28` both failed, `3` pixel mismatch).

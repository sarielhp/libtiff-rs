# Log: Milestone R3+ — `libtiffpic`, CVE PoCs, Direct LZW & FD Ownership Fix

- **Date:** 2026-12-06
- **Workers & Review:**
  - `litellm/lumen/qwen4-35b-a3b` stalled (>2m) when asked for a dual-C (`poc_probe` + ASan `poc_c_asan`) + Pillow harness; canceled and recorded boundary in `cheap-worker`.
  - Gemini 4 Hydrogen (High) wrote and audited [r3p_corpora_check.rb](file:///home/sariel/prog/26/ai/libtiff/compat/r3p_corpora_check.rb) (`ruby-audit` 29 methods compliant, `ruby-static-analysis` 0 offenses, Flay clean), implemented R3+ fixes, and ran all verifications.
- **Deliverables:**
  - [compat/r3p_corpora_check.rb](file:///home/sariel/prog/26/ai/libtiff/compat/r3p_corpora_check.rb)
  - [compat/r3p_corpora_summary.json](file:///home/sariel/prog/26/ai/libtiff/compat/r3p_corpora_summary.json), [compat/r3p_corpora_report.md](file:///home/sariel/prog/26/ai/libtiff/compat/r3p_corpora_report.md)
  - Updated [crates/tiff-core/src/decode.rs](file:///home/sariel/prog/26/ai/libtiff/crates/tiff-core/src/decode.rs), [crates/tiff-ffi/src/reader.rs](file:///home/sariel/prog/26/ai/libtiff/crates/tiff-ffi/src/reader.rs), [crates/tiff-ffi/src/lib.rs](file:///home/sariel/prog/26/ai/libtiff/crates/tiff-ffi/src/lib.rs), and refreshed `compat/r3_*` outputs

## Key Changes & Findings

1. **`TIFFFdOpenExt` / `TIFFClientOpenExt` open-failure fd ownership bug (`reader.rs`, `lib.rs`):**
   - **Caught by `libtiffpic` + Pillow:** Failing `TIFFFdOpen` on `quad-tile.tif` caused `FileReader::from_fd` (`owned_close = true`) to drop and close caller fd `3`, causing `EBADF` (`Bad file descriptor`) on the very next sequential Pillow loads (`smallliz.tif`, `strike.tif`, `ycbcr-cat.tif`, `zackthecat.tif`).
   - **Fix:** Match upstream `tif_open.c:793` (`bad: TIFFCleanup(tif)`): start `FileReader::from_fd` and `ClientReader::new` with `owned_close = false`, and only call `doc.inner().set_owned_close(true)` in `open_common` after `TiffDocument::open_with_options` succeeds. Eliminated all `EBADF` errors across sequential Pillow loads (`strike.tif` became `identical`).
2. **Direct `weezl` MSB LZW decode (`decode.rs`):**
   - Replaced per-chunk `build_synthetic_tiff` + `Decoder::new` overhead on standard MSB LZW (`compression == 5`) with `weezl::decode::Configuration::with_tiff_size_switch(weezl::BitOrder::Msb, 8)` via shared `decode_lzw`. Latency dropped only marginally (`99.2` -> `95.2 ms` Pillow, `211.1` -> `208.0 ms` `c_bench`), isolating `weezl`'s single-stream LZW throughput vs C `libtiff`'s table loop.
3. **Upstream C `tif_luv.c` UBSan finding (`r3_diff_fuzzer` / `r3_diff_runner`):**
   - Running `libtiffpic`'s `off_luv24.tif` and `off_luv32.tif` through ASan+UBSan C `libtiff` v4.7.2 triggered misaligned `int16_t` pointer stores in `upstream/libtiff/libtiff/tif_luv.c` (`lines 1104, 1110, 1111` and `1253, 1256, 1257`). Rust safely rejects unsupported LogLuv photometric tags without UB or panics.

## Verification Results (Post-Final-Edit unless noted)

- **`cargo test --workspace --offline`:** `55` passed, `0` failed (`0` warnings).
- **`ruby-audit` & `ruby-static-analysis` on `compat/r3p_corpora_check.rb`:** exit `0` (`29` methods compliant, `0` RuboCop/Flay offenses).
- **Historical CVE PoCs (`48` files from `asarubbo/poc`, isolated 5s subprocesses):**
  - System C `libtiff.so.6`: `48/48 SAFE`
  - ASan+UBSan C `libtiff 4.7.2` (`libr3_c_oracle.so`): `48/48 SAFE`
  - Rust `libtiff.so.6` (`LD_PRELOAD`): `48/48 SAFE` (`0` ASan/UBSan/panic/timeout/OOM)
- **`libtiffpic` corpus (`61` images from `pics-3.8.0.tar.gz`):**
  - `r3_diff_runner` (`fuzz/bin/r3_diff_runner`): `27 MATCH`, `23 RGBA_DIFF` (`2/4/6/10/12/14/24/32`-bit & 16-bit CMYK where Rust RGBA succeeds and C refuses), `5 C_OK_RUST_ERROR` (`off_l16/luv24/luv32`, `quad-tile.tif`, `text.tif`), `4 PIXEL_MISMATCH` (`quad-jpeg`, `smallliz`, `text`, `zackthecat`), `2 SIZE_MISMATCH` (`fax2d`, `g3test` where C reports `927,712,935,720` on `RowsPerStrip=0xFFFFFFFF` vs Rust clamping to height).
  - Pillow 13.0.0 parity (`compat/r3p_corpora_check.rb`): `28 identical`, `28 both_failed`, `4 pixel_mismatch` (`quad-jpeg.tif` `max_abs_diff=4`, `ycbcr-cat.tif`, `smallliz.tif`, `zackthecat.tif`), `1 behavior_mismatch` (`quad-tile.tif`).
- **90-image repo corpus (`r3_upstream_read.rb`, `r3_pillow_and_perf.rb`, `r3_diff_runner`):**
  - `r3_api_suite`: C `26/26`, Rust `24/26` (remaining 2: `test_ifd_loop_to_self.tif` open-time cycle rejection).
  - Pillow 90 images: `59 identical`, `24 both_failed`, `7 pixel_mismatch` (`0` metadata or behavior mismatches).
  - `r3_diff_runner` 90 images: `62 MATCH`, `18 RGBA_DIFF`, `6 PIXEL_MISMATCH`, `3 C_OK_RUST_ERROR`, `1 SIZE_MISMATCH`.
  - Perf (`2048x2048` RGB uint8): Pillow `4.41` vs `4.76 ms` (none), `28.59` vs `95.16 ms` (LZW), `4.66` vs `5.29 ms` (Deflate), `55.80` vs `70.97 ms` (JPEG); `c_bench` RSS `33.4–38.3 MB` C vs `36.3–36.6 MB` Rust.
- **Sustained Fuzzing (`fuzz/bin/r3_diff_fuzzer`):**
  - Pre-`owned_close`-edit 120s run (`309 + 61 libtiffpic + 48 CVE` seeds): `10,694` runs in `121 s`, `cov: 14868`, `ft: 40761`, `0` Rust crashes/ASan/UBSan/OOM (surfaced C `tif_luv.c` UBSan).
  - Post-`owned_close`-edit corpus replay & fuzz (`fuzz/bin/r3_diff_fuzzer`): `1,312` runs in `35 s` (`corp: 787/19Mb`, `cov: 14868`, `ft: 40761`, `fuzz_exit=0`, `0` crash/OOM artifacts).

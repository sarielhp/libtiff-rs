# Milestone R7 — Performance Profiling & Hot-Path Optimization (RQ4)

## Root Bottlenecks Identified via Granular Profiling

1. **LZW via `weezl` (`bench_lzw.tif`):** `weezl::decode::Decoder` dominated random/incompressible LZW decode (`~92 ms` on `205` strips = `~3.6x` slower than system `libtiff`).
2. **Deflate / Zstd routing through `synthetic_decode` + `miniz_oxide`:** Deflate (`8`/`32946`) and Zstd (`50000`) chunks built synthetic in-memory TIFF files and decoded via `miniz_oxide` + intermediate `Vec<u8>` allocations (`w_deflate.tif` `32` strips read: `13.40 ms` vs `0.92 ms` C).
3. **Uncompressed (`1`) allocation churn:** `read_raw_chunk_vec` sought `SeekFrom::End(0)` per chunk, `decode_raw_chunk_bytes` allocated a second `12 MB` `Vec` for `compression=1`, and `read_scanline`/`read_rgba_contig_streaming` allocated/faulted `12 MB` `mmap` buffers on single-strip `bench_none.tif`.
4. **RGBA RGB/RGBA conversion inner indexing:** `write_chunk_u8` indexed per pixel (`data[s]`, `out[...]`) instead of slice `chunks_exact(3)`/`chunks_exact(4)` iteration.

## Optimizations Implemented

- **`crates/tiff-core/Cargo.toml`:** Switched `flate2` backend from `miniz_oxide` to `zlib-rs` (`default-features = false, features = ["zlib-rs"]`; `zlib-rs v0.6.9` already in `Cargo.lock`, `crates/tiff-core` keeps `#![forbid(unsafe_code)]`).
- **`crates/tiff-core/src/decode.rs`:**
  - Cached read-only file length (`cached_file_len`) and reused compressed strip buffer (`scratch_raw`) and zlib decompressor (`ReusableZlib(flate2::Decompress)`).
  - Replaced `weezl` in `decode_lzw` (for standard MSB-first TIFF LZW) with an L1-cached 8-byte packed `LzwEntry` (`[LzwEntry; 4096]`, `32 KB`) decoder (`decode_lzw_msb_into`) with `code < 256` fast path, `u64` 56-bit refill, and `clen == 2` fast emission.
  - Added unified `try_read_chunk_into` so `read_encoded_strip` / `read_encoded_tile` (and `decode_encoded_chunk_into`) decode uncompressed (`1`), LZW (`5`), Deflate (`8`/`32946`), and Zstd (`50000`) directly into caller/reused buffers without `synthetic_decode`.
  - Added 64-KB windowed strip caching (`read_uncompressed_strip_rows`) for large uncompressed `read_scanline` calls and single-allocation `raw` reuse in `decode_raw_chunk_bytes` (`compression == 1`).
- **`crates/tiff-core/src/rgba.rs`:**
  - Added 64-KB row-batch streaming (`read_uncompressed_strip_rows`) and reusable `chunk_buf` in `read_rgba_contig_streaming`.
  - Replaced per-pixel indexed loops for `spp == 3` / `spp == 4` in `write_chunk_u8` with `dst.iter_mut().zip(src.chunks_exact(...))`.

## Before vs After Benchmark Results (`2048x2048` RGB `uint8`)

### `compat/r3_pillow_and_perf.rb` (`Pillow` 13.0.0 & `c_bench`, median of 5 iterations)

| Workload | R5 Baseline (`Pillow` / `c_bench`) | R7 Optimized (`Pillow` / `c_bench`) | System C (`Pillow` / `c_bench`) | R7 Peak RSS vs C |
| --- | ---: | ---: | ---: | ---: |
| `bench_none.tif` | 4.39 / 29.84 ms | **4.33 / 9.10 ms** | 4.54 / 3.90 ms | **21,052 KB** vs 33,768 KB |
| `bench_lzw.tif` | 94.04 / 202.99 ms | **41.31 / 78.26 ms** | 29.87 / 56.38 ms | **21,256 KB** vs 37,968 KB |
| `bench_deflate.tif` (`205` strips) | 4.85 / 24.01 ms | **4.79 / 4.58 ms** | 4.81 / 3.92 ms | **21,296 KB** vs 33,768 KB |
| `bench_jpeg_tiled.tif` | 68.41 / 150.50 ms | **70.17 / 132.64 ms** | 55.21 / 107.40 ms | **21,672 KB** vs 28,820 KB |

### Micro-Benchmarks (`micro_bench.c` & `profile_lzw.c`, post-R7)

- **Real Deflate read** (`/tmp/sariel/libtiff/r7_perf/w_deflate.tif`, `32` strips): `13.40 ms` $\rightarrow$ **`1.28 ms`** (**10.5x speedup**; System C: `0.92 ms`).
- **Real Deflate write** (`2048x2048` RGB, `64` rows/strip): `28.96 ms` $\rightarrow$ **`5.71 ms`** (**7.57x faster than System C** `43.24 ms`).
- **Structured LZW read** (`/tmp/sariel/libtiff/r7_perf/w_lzw.tif`, `32` strips): **`12.96 ms`** vs System C `10.41 ms` (`1.24x`).
- **Random-noise LZW read** (`bench_lzw.tif`, `205` strips): `91.92 ms` $\rightarrow$ **`38.13 ms`** (System C: `25.55 ms`).

## Full Post-Final-Edit Verification

- `cargo test --workspace --offline`: **101/101 passed** (`64` `tiff-core` unit, `16` `decode_tests`, `3` `oracle_parity`, `7` `synthetic`, `9` `write_tests`, `2` `tiff-ffi` unit).
- `cargo build --release --offline`: succeeded.
- `ruby compat/r3_pillow_and_perf.rb`: Pillow `90`-image parity (`59 identical`, `24 both_failed`, `7 pixel_mismatch` [OJPEG / JPEG rounding], `0 metadata_mismatch`, `0 behavior_mismatch`).
- `ruby compat/r6a_api_verify.rb`, `r6b_codecs_verify.rb`, `r6c_ecosystem_verify.rb`, `r6d_compat_verify.rb`, `r6e_mr_verify.rb`: all passed.
- `ruby compat/r3_upstream_read.rb`, `r4a_write_verify.rb`, `r4b_verify.rb`, `r4c_verify.rb`, `r3p_corpora_check.rb`: all passed (`48/48` CVE PoCs SAFE).

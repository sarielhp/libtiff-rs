# Milestone R9 — Scoped Multi-Thread RGBA Decode & Vectorized Predictors

## Summary

Added opt-in scoped multi-threaded decompression/post-processing for `TIFFReadRGBAImage[Oriented]` (`std::thread::scope`, strictly single-threaded by default to prevent surprises for drop-in C callers) alongside scalar-eliminated/SIMD-friendly `Predictor=2`/`3` and fast grayscale/YCbCr RGBA loops under `#![forbid(unsafe_code)]`.

## Thread Control (Zero Surprises by Default)

- **`crates/tiff-core/src/error.rs` (`OpenOptions`):**
  - Added `max_threads: Option<usize>` (default `None`), `.with_max_threads(value)`, `.set_max_threads(value)`, `parse_thread_setting`, and `effective_threads`.
  - **`None` (default):** resolves `LIBTIFF_RS_THREADS`; when unset, returns **`1`** (strictly single-threaded).
  - **`LIBTIFF_RS_THREADS`:** `0` / `auto` / `true` / `yes` / `on` auto-detects CPUs (`available_parallelism().clamp(1, 16)`); `1` / `off` / `false` / `no` forces single-threaded; `N >= 2` caps worker count at `N` (up to `64`).
- **Why `std::thread::scope` instead of a global pool:**
  - All worker threads join before `read_rgba_contig_streaming` returns, so downstream `fork()` callers never inherit lingering background threads.
  - All `Read + Seek` I/O (including C `TIFFClientOpen` custom callbacks) and `check_alloc` checks remain sequential on the calling thread in bounded batches (`(threads * 4).clamp(8, 64)` chunks / `32 MiB` raw cap); only pure CPU decompression/post-processing (`ChunkDecodeSpec` + `decode_chunk_with_spec`) runs on worker threads.
  - Multi-threading only activates when `threads > 1 && nchunks >= 4 && info.compression != 1 && rwmin * rhmin >= 64 * 1024`.

## Vectorization & Allocation Reductions

- **`crates/tiff-core/src/decode.rs` (`postprocess_encoded`):**
  - Extracted `undo_predictor_2_u8` (`spp == 1 | 3 | 4` slice-chunked tuple accumulators) and `undo_predictor_2_u16` (native-endian `u16` accumulators).
  - Extracted `undo_predictor_3` to reuse one `row_len` scratch buffer per chunk (instead of `row.to_vec()` per scanline) with a `bytes_per == 4` unrolled lane scatter.
- **`crates/tiff-core/src/rgba.rs` (`write_chunk_u8`):**
  - Added contiguous row fast paths for 8-bit `MinIsBlack` / `MinIsWhite` grayscale (`spp == 1`) and direct 3-channel `YCbCr` conversion via `YcbcrTables`.

## Measured Performance (`2048x2048` `TIFFReadRGBAImageOriented`)

| Workload | System C (`libtiff.so.6`) | Rust Default (`1` thread) | Rust `LIBTIFF_RS_THREADS=auto` | Speedup vs C / 1T |
| --- | ---: | ---: | ---: | ---: |
| `bench_lzw.tif` (`205` LZW strips) | 28.35 ms | 39.90 ms | **11.93 ms** | **2.38x / 3.34x** |
| `bench_jpeg_tiled.tif` (tiled JPEG) | 54.97 ms | 70.56 ms | **14.50 ms** | **3.79x / 4.87x** |
| `bench_deflate.tif` (`205` Deflate strips) | 3.21 ms | 3.29 ms | 3.74 ms | ~1.0x |

- `compat/r3_pillow_and_perf.rb` `c_bench` (strip/tile read + `TIFFReadRGBAImageOriented` combined median): `bench_lzw.tif` `89.30 ms` (1T) $\rightarrow$ **`49.96 ms`** (`auto`, System C `52.77 ms`); `bench_jpeg_tiled.tif` `185.70 ms` (1T) $\rightarrow$ **`80.68 ms`** (`auto`, System C `108.95 ms`).

## Verification Results

- `cargo test --workspace --offline`: **102/102 passed** (including new `parallel_rgba_matches_sequential_across_codecs` testing bit-exact parity between `1` and `4` threads across LZW Predictor 2 striped, Deflate gray8 striped, and ZSTD Predictor 2 tiled RGBA full/cropped views).
- `ruby compat/r3_pillow_and_perf.rb`: `90` images (`59 identical`, `24 both_failed`, `7 pixel_mismatch` [OJPEG / JPEG rounding], `0 metadata_mismatch`, `0 behavior_mismatch`).
- `ruby compat/r6a_api_verify.rb`, `compat/r6d_compat_verify.rb`, and `compat/r8_package_verify.rb`: all passed.

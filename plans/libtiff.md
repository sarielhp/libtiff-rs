# Plan: AI-Assisted Memory-Safe Rust Replacement for `libtiff` — Research Project

Previous product-oriented plan: `archive/libtiff.md` (not tracked).

## Goal

Measure how far an AI-assisted port can go toward a **memory-safe, C-ABI drop-in
replacement for `libtiff.so.6`**, verified against upstream C `libtiff` as an
oracle. The primary output is a set of measured results; a usable read-only
library for untrusted-input pipelines is the intended long-run payoff.

Scope is deliberately staged: **read path first**. The write path is optional and
gated on read-path results.

## Context and Motivation (as assessed 2026-12)

* Upstream `libtiff` (v4.7.2) is actively maintained and continuously fuzzed
  (OSS-Fuzz; `contrib/oss-fuzz/`). Many historical CVEs were in CLI tools
  (`tiffcrop`, `tiff2pdf`, ...), which were retired/unsupported in 4.6.0. The
  residual memory-safety risk is in the library's decode path on untrusted input.
* Hence the security value concentrates in **read-only decoding** (thumbnailers,
  indexers, upload pipelines, Pillow on servers).
* The hard part is not pixel decoding (pure-Rust crates exist) but **`libtiff`
  API/behavior fidelity**: tag semantics and defaults, borrowed pointers returned
  by `TIFFGetField`, scanline/raw access, strip chopping, directory handling,
  custom tag registration, error-handler behavior.

## Research Questions

1. **Fidelity:** How close can an AI-assisted Rust port get to `libtiff`
   behavior? Measured by upstream test pass rate, image-corpus pixel/tag parity,
   and downstream suites run via `LD_PRELOAD`.
2. **Differential findings:** What does C-vs-Rust differential fuzzing find, in
   *both* implementations?
3. **Cost and failure modes:** Which parts of the `libtiff` ABI resisted porting?
   How much human correction did AI output need? What did the oracle catch that
   review missed?
4. **Performance:** Throughput and memory vs C on realistic workloads.

## Sources (in `upstream/`, not tracked)

| Source | Version | Role |
|---|---|---|
| `upstream/libtiff` | v4.7.2 (GitLab) | Oracle, headers, test suite, `test/images`, OSS-Fuzz targets |
| `upstream/image-tiff` | 0.11.3 (`image-rs/tiff`) | Base decode/encode engine |
| `upstream/rusty_tiff` | 0.1.14 (crates.io) | Secondary reference only (2 weeks old, little track record) |

Additional corpora to obtain later: `libtiffpic`, OSS-Fuzz corpus, historical
CVE reproducers.

## Architecture

```text
crates/
  tiff-core/     # #![forbid(unsafe_code)]; thin layer over image-tiff + libtiff semantics
  tiff-ffi/      # extern "C" layer -> cdylib libtiff.so.6 (+ staticlib)
  trampoline.c   # tiny C shim: variadic -> va_list (TIFFGetField, TIFFSetField,
                 # TIFFError/Warning[Ext]) forwarding to TIFFV* entry points
include/         # tiff.h, tiffio.h, tiffvers.h, tiffconf.h compatible with 4.7.x
fuzz/            # differential fuzzers
compat/          # upstream tests, corpus runners, LD_PRELOAD harnesses
log/             # AI-generation log (see Methodology)
```

Key design points:

* **Handle:** opaque `TIFF*` = `Box<State>`; freed by `TIFFClose`/`TIFFCleanup`.
* **No unwinding across FFI:** every entry point wrapped in `catch_unwind`; on
  failure call registered error handlers and return the C sentinel.
* **Custom I/O:** `TIFFClientOpen` callbacks wrapped in a `Read + Seek` adapter;
  sizes/offsets from callbacks bounds-checked. `TIFFFdOpen` fd ownership must
  match upstream (`TIFFClose` closes, `TIFFCleanup` does not).
* **Tag dispatch:** table-driven `TIFFTAG_*` -> C out-parameter types. Borrowed
  returns (strings, count+array pairs like `COLORMAP`, `EXTRASAMPLES`) live in a
  per-IFD arena valid until directory change/close, matching `libtiff`.
* **Memory hooks:** `_TIFFmalloc`/`_TIFFfree`/`_TIFFrealloc` use the C allocator;
  any buffer callers may free with `_TIFFfree` must come from it.
* **Symbol versioning:** linker version script reproducing upstream version nodes
  (e.g. `LIBTIFF_4.0`) so binaries linked against system `libtiff` load ours.
* **Bounded allocation:** strip/tile/image sanity limits to prevent OOM DoS.
* Keep `image-tiff` changes minimal and upstreamable; avoid a long-lived fork.

## Milestones (each is a standalone result)

| | Deliverable | Standalone value / exit criteria |
|---|---|---|
| **R0** | ABI and consumer inventory: exported symbols + versions of system `libtiff.so.6`; symbols imported by Pillow, libvips, ImageMagick, GDAL, Poppler; mapped to `image-tiff` coverage | Published gap analysis; prioritized symbol tiers |
| **R1** | Differential fuzzer: C `libtiff` (ASan/UBSan) vs `image-tiff` via a small adapter (no full ABI yet), in-memory input | Early bugs reported upstream to both projects; harness reused later |
| **R2** | Read-only `libtiff.so.6`: Tier 1 (open/close, directories, `TIFFGetField[Defaulted]`, sizes, `TIFFReadScanline`/`EncodedStrip`/`RawStrip`/`EncodedTile`/`RawTile`/`RGBAImage[Oriented]`) + Tier 3 (error/warning handlers, memory hooks) | Links and loads in place of system lib; `abidiff` clean for implemented symbols |
| **R3** | Measured fidelity: upstream read tests, `test/images` + `libtiffpic` pixel/tag parity, Pillow TIFF read tests via `LD_PRELOAD`; differential fuzzer retargeted to C-vs-Rust `libtiff.so.6` | **Headline result:** pass rates, parity, fuzz exec counts, zero panics/UB on CVE corpus |
| **R4** | (Optional) Write path, BigTIFF/SubIFD/predictor/float gaps, GDAL suite | Decided by R3 outcome |

Codec/feature coverage needed for R3: PackBits, LZW, Deflate (8 and 32946),
CCITT G3/G4 (both FillOrders), JPEG-in-TIFF, Zstd; horizontal and floating-point
predictors; contig and separate planar config; 1/2/4-bit depths and
non-byte-aligned widths; `TIFFReadRGBAImage` orientation, alpha handling,
YCbCr/CMYK/CIELab conversion. OJPEG explicitly guarded or disabled.

## Methodology

* **Oracle rule:** no AI-written module is accepted without automated comparison
  against C `libtiff`.
* **AI-generation log (from day one):** per module record the task/prompt,
  number of attempts, human edits, and what the oracle or tests caught. These
  numbers cannot be reconstructed afterwards and answer RQ3.
* **Metrics tracked continuously:** upstream test pass counts, corpus parity
  rate, fuzz executions and findings (by implementation), unsafe-code surface
  (lines in `tiff-ffi` + trampoline), performance vs C.
* Differential fuzzing assertions: no crash/panic/UB/leak in Rust; identical
  pixels and tags when C succeeds without UB; clean error sentinel otherwise.

## Risks

* Write path (in-place rewrite, checkpoint, append) is large; deferred to R4.
* Chunk-level decoding in `image-tiff` may not map cleanly onto scanline/raw
  access and strip chopping; may require extending the engine.
* Consumers relying on JPEG codec pseudo-tags (`JPEGCOLORMODE`, `JPEGTABLES`) and
  `TIFFSetTagExtender` (GDAL) raise the bar beyond basic decode.
* GDAL often bundles its own `libtiff`, limiting `LD_PRELOAD` testing there.

## Licensing

MIT/Apache-2.0, compatible with `libtiff`'s BSD-style license and `image-tiff`.

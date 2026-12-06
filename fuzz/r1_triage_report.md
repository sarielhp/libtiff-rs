# R1 Differential Fuzzer Triage

- Total files: 90
- Runner: `fuzz/bin/r1_diff_runner`
- Fuzzer: `fuzz/bin/r1_diff_fuzzer`

## Counts by outcome

| Outcome | Count |
| --- | ---: |
| MATCH | 63 |
| BOTH_ERROR | 0 |
| UNSUPPORTED_BY_RUST | 15 |
| C_OK_RUST_ERROR | 4 |
| RUST_OK_C_ERROR | 1 |
| TAG_MISMATCH | 6 |
| PIXEL_MISMATCH | 1 |
| PANIC | 0 |
| CRASH | 0 |
| ERROR | 0 |

## Examples by outcome

### TAG_MISMATCH

- `upstream/image-tiff/tests/images/fax4.tiff`: tag predictor c=0 rust=1
- `upstream/image-tiff/tests/images/imagemagick_group4.tiff`: tag predictor c=0 rust=1
- `upstream/image-tiff/tests/images/quad-tile.jpg.tiff`: tag predictor c=0 rust=1
- `upstream/image-tiff/tests/images/tiled-jpeg-rgb-u8.tif`: tag predictor c=0 rust=1
- `upstream/libtiff/test/images/quad-tile.jpg.tiff`: tag predictor c=0 rust=1

### PIXEL_MISMATCH

- `upstream/image-tiff/tests/images/extra_bits_rgb_8b.tiff`: pixel_len c=256 rust=192 first_diff=3

### C_OK_RUST_ERROR

- `upstream/image-tiff/tests/images/quad-lzw-compat.tiff`: rust_status=2 c_pixels=589824
- `upstream/libtiff/test/images/quad-lzw-compat.tiff`: rust_status=2 c_pixels=589824
- `upstream/libtiff/test/images/test_ifd_loop_to_self.tif`: rust_status=2 c_pixels=400
- `upstream/libtiff/test/images/webp_lossless_rgba_alpha_fully_opaque.tif`: rust_status=2 c_pixels=1600

### RUST_OK_C_ERROR

- `upstream/image-tiff/tests/images/tiled-jpeg-ycbcr.tif`: c_error=TIFFReadScanline failed rust_pixels=559878

### BOTH_ERROR

- No examples observed.

### CRASH

- No examples observed.

### ERROR

- No examples observed.

### PANIC

- No examples observed.

### UNSUPPORTED_BY_RUST

- `upstream/image-tiff/tests/images/12bit.cropped.rgb.tiff`: rust_status=1 c_ok=1
- `upstream/image-tiff/tests/images/12bit.cropped.tiff`: rust_status=1 c_ok=1
- `upstream/image-tiff/tests/images/logluv-3c-16b.tiff`: rust_status=1 c_ok=1
- `upstream/image-tiff/tests/images/palette-1c-1b.tiff`: rust_status=1 c_ok=1
- `upstream/image-tiff/tests/images/palette-1c-4b.tiff`: rust_status=1 c_ok=1

## Seed corpus

- Corpus directory: `/tmp/sariel/libtiff/corpus`
- Seed images copied (<256KB): 85

## libFuzzer run

- Command: `fuzz/bin/r1_diff_fuzzer -max_total_time=30 -max_len=65536 -rss_limit_mb=2048 -artifact_prefix=/tmp/sariel/libtiff/artifacts/ /tmp/sariel/libtiff/corpus`
- Runs: 15725
- Exec/s (last reported): 507
- Crashes (artifact files): 0
- Exit status: 0
- Artifacts directory: `/tmp/sariel/libtiff/artifacts`

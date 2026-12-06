# R3 Pillow Read Parity & Performance Report

Generated: 2026-12-06T19:37:23Z (Ruby 3.3.8)

## Environment

- Python: Python 3.14.10, Pillow 13.0.0
- System libtiff: /usr/lib/x86_64-linux-gnu/libtiff.so.6
- Preloaded libtiff: `/tmp/sariel/libtiff/libtiff.so.6` (sha256 7a36ba44c8ca55eb...)
- Max RSS source: `/tmp/sariel/libtiff/r3_perf/time`
- Benchmark files: 2048x2048 RGB uint8, 4 variants
- c_bench: 5 iterations per file, `gcc -O2 -I/home/sariel/prog/26/ai/libtiff/include -ltiff`

## Pillow Read Parity Suite

Images compared: 90

| status | count |
| --- | --- |
| identical | 59 |
| metadata_mismatch | 0 |
| pixel_mismatch | 7 |
| behavior_mismatch | 0 |
| both_failed | 24 |

| image | status | details |
| --- | --- | --- |
| upstream/image-tiff/tests/images/12bit.cropped.rgb.tiff | both_failed | {"system_error":"UnidentifiedImageError: cannot identify image file './upstream/image-tiff/tests/images/12bit.cropped.rgb.tiff'","preload_error":"UnidentifiedImageError: cannot identify image file '/h |
| upstream/image-tiff/tests/images/bigtiff/BigTIFFMotorola.tif | both_failed | {"system_error":"UnidentifiedImageError: cannot identify image file './upstream/image-tiff/tests/images/bigtiff/BigTIFFMotorola.tif'","preload_error":"UnidentifiedImageError: cannot identify image fil |
| upstream/image-tiff/tests/images/cmyk-3c-32b-float.tiff | both_failed | {"system_error":"UnidentifiedImageError: cannot identify image file './upstream/image-tiff/tests/images/cmyk-3c-32b-float.tiff'","preload_error":"UnidentifiedImageError: cannot identify image file '/h |
| upstream/image-tiff/tests/images/cmyk-4c-8b.tiff | both_failed | {"system_error":"UnidentifiedImageError: cannot identify image file './upstream/image-tiff/tests/images/cmyk-4c-8b.tiff'","preload_error":"UnidentifiedImageError: cannot identify image file '/home/sar |
| upstream/image-tiff/tests/images/gradient-1c-64b-float.tiff | both_failed | {"system_error":"UnidentifiedImageError: cannot identify image file './upstream/image-tiff/tests/images/gradient-1c-64b-float.tiff'","preload_error":"UnidentifiedImageError: cannot identify image file |
| upstream/image-tiff/tests/images/gradient-1c-64b.tiff | both_failed | {"system_error":"UnidentifiedImageError: cannot identify image file './upstream/image-tiff/tests/images/gradient-1c-64b.tiff'","preload_error":"UnidentifiedImageError: cannot identify image file '/hom |
| upstream/image-tiff/tests/images/gradient-3c-32b-float.tiff | both_failed | {"system_error":"UnidentifiedImageError: cannot identify image file './upstream/image-tiff/tests/images/gradient-3c-32b-float.tiff'","preload_error":"UnidentifiedImageError: cannot identify image file |
| upstream/image-tiff/tests/images/gradient-3c-32b.tiff | both_failed | {"system_error":"UnidentifiedImageError: cannot identify image file './upstream/image-tiff/tests/images/gradient-3c-32b.tiff'","preload_error":"UnidentifiedImageError: cannot identify image file '/hom |
| upstream/image-tiff/tests/images/gradient-3c-64b.tiff | both_failed | {"system_error":"UnidentifiedImageError: cannot identify image file './upstream/image-tiff/tests/images/gradient-3c-64b.tiff'","preload_error":"UnidentifiedImageError: cannot identify image file '/hom |
| upstream/image-tiff/tests/images/int16_rgb.tif | both_failed | {"system_error":"UnidentifiedImageError: cannot identify image file './upstream/image-tiff/tests/images/int16_rgb.tif'","preload_error":"UnidentifiedImageError: cannot identify image file '/home/sarie |
| upstream/image-tiff/tests/images/int8_rgb.tif | both_failed | {"system_error":"UnidentifiedImageError: cannot identify image file './upstream/image-tiff/tests/images/int8_rgb.tif'","preload_error":"UnidentifiedImageError: cannot identify image file '/home/sariel |
| upstream/image-tiff/tests/images/logluv-3c-16b.tiff | both_failed | {"system_error":"UnidentifiedImageError: cannot identify image file './upstream/image-tiff/tests/images/logluv-3c-16b.tiff'","preload_error":"UnidentifiedImageError: cannot identify image file '/home/ |
| upstream/image-tiff/tests/images/predictor-3-rgb-f32.tif | both_failed | {"system_error":"UnidentifiedImageError: cannot identify image file './upstream/image-tiff/tests/images/predictor-3-rgb-f32.tif'","preload_error":"UnidentifiedImageError: cannot identify image file '/ |
| upstream/image-tiff/tests/images/quad-tile.jpg.tiff | pixel_mismatch | {"frame_index":0,"max_abs_diff":4} |
| upstream/image-tiff/tests/images/random-fp16-pred2.tiff | both_failed | {"system_error":"UnidentifiedImageError: cannot identify image file './upstream/image-tiff/tests/images/random-fp16-pred2.tiff'","preload_error":"UnidentifiedImageError: cannot identify image file '/h |
| upstream/image-tiff/tests/images/random-fp16-pred3.tiff | both_failed | {"system_error":"UnidentifiedImageError: cannot identify image file './upstream/image-tiff/tests/images/random-fp16-pred3.tiff'","preload_error":"UnidentifiedImageError: cannot identify image file '/h |
| upstream/image-tiff/tests/images/random-fp16.tiff | both_failed | {"system_error":"UnidentifiedImageError: cannot identify image file './upstream/image-tiff/tests/images/random-fp16.tiff'","preload_error":"UnidentifiedImageError: cannot identify image file '/home/sa |
| upstream/image-tiff/tests/images/single-black-fp16.tiff | both_failed | {"system_error":"UnidentifiedImageError: cannot identify image file './upstream/image-tiff/tests/images/single-black-fp16.tiff'","preload_error":"UnidentifiedImageError: cannot identify image file '/h |
| upstream/image-tiff/tests/images/tiled-cmyk-i8.tif | both_failed | {"system_error":"UnidentifiedImageError: cannot identify image file './upstream/image-tiff/tests/images/tiled-cmyk-i8.tif'","preload_error":"UnidentifiedImageError: cannot identify image file '/home/s |
| upstream/image-tiff/tests/images/tiled-jpeg-rgb-u8.tif | pixel_mismatch | {"frame_index":0,"max_abs_diff":1} |
| upstream/image-tiff/tests/images/tiled-jpeg-ycbcr.tif | pixel_mismatch | {"frame_index":0,"max_abs_diff":4} |
| upstream/image-tiff/tests/images/white-fp16-pred2.tiff | both_failed | {"system_error":"UnidentifiedImageError: cannot identify image file './upstream/image-tiff/tests/images/white-fp16-pred2.tiff'","preload_error":"UnidentifiedImageError: cannot identify image file '/ho |
| upstream/image-tiff/tests/images/white-fp16-pred3.tiff | both_failed | {"system_error":"UnidentifiedImageError: cannot identify image file './upstream/image-tiff/tests/images/white-fp16-pred3.tiff'","preload_error":"UnidentifiedImageError: cannot identify image file '/ho |
| upstream/image-tiff/tests/images/white-fp16.tiff | both_failed | {"system_error":"UnidentifiedImageError: cannot identify image file './upstream/image-tiff/tests/images/white-fp16.tiff'","preload_error":"UnidentifiedImageError: cannot identify image file '/home/sar |
| upstream/libtiff/test/images/logluv-3c-16b.tiff | both_failed | {"system_error":"UnidentifiedImageError: cannot identify image file './upstream/libtiff/test/images/logluv-3c-16b.tiff'","preload_error":"UnidentifiedImageError: cannot identify image file '/home/sari |
| upstream/libtiff/test/images/ojpeg_chewey_subsamp21_multi_strip.tiff | pixel_mismatch | {"frame_index":0,"max_abs_diff":255} |
| upstream/libtiff/test/images/ojpeg_single_strip_no_rowsperstrip.tiff | pixel_mismatch | {"frame_index":0,"max_abs_diff":255} |
| upstream/libtiff/test/images/ojpeg_zackthecat_subsamp22_single_strip.tiff | pixel_mismatch | {"frame_index":0,"max_abs_diff":255} |
| upstream/libtiff/test/images/quad-tile.jpg.tiff | pixel_mismatch | {"frame_index":0,"max_abs_diff":4} |
| upstream/libtiff/test/images/test_float64_predictor2_be_lzw.tif | both_failed | {"system_error":"UnidentifiedImageError: cannot identify image file './upstream/libtiff/test/images/test_float64_predictor2_be_lzw.tif'","preload_error":"UnidentifiedImageError: cannot identify image  |
| upstream/libtiff/test/images/test_float64_predictor2_le_lzw.tif | both_failed | {"system_error":"UnidentifiedImageError: cannot identify image file './upstream/libtiff/test/images/test_float64_predictor2_le_lzw.tif'","preload_error":"UnidentifiedImageError: cannot identify image  |

## Performance & Memory Benchmark (RQ4)

Median of 5 iterations per cell; 2048x2048 RGB uint8 TIFFs.

| file | Pillow sys ms | Pillow pre ms | c_bench sys ms | c_bench pre ms | RSS sys KB | RSS pre KB |
| --- | --- | --- | --- | --- | --- | --- |
| bench_none.tif | 5.64 | 4.61 | 3.94 | 29.97 | 33612 | 36700 |
| bench_lzw.tif | 28.21 | 94.02 | 51.56 | 206.56 | 38252 | 36784 |
| bench_deflate.tif | 8.07 | 5.25 | 3.94 | 24.36 | 33616 | 36488 |
| bench_jpeg_tiled.tif | 55.47 | 68.28 | 105.49 | 151.29 | 28940 | 37276 |

## Notes

- Parity probe fields: open success, `im.mode`, `im.size`, `getattr(im, "n_frames", 1)`,
  `len(im.tag_v2)`, per-frame MD5 of `im.tobytes()`; `max_abs_diff` is computed across raw
  bytes when both sides decode OK but the bytes differ.
- `both_failed` with `UnidentifiedImageError` means Pillow cannot identify the format at
  all (e.g. 32/64-bit float TIFFs); identical behaviour on both libraries.
- c_bench per iteration: TIFFOpen, read every strip via TIFFReadEncodedStrip or every tile
  via TIFFReadEncodedTile, then TIFFReadRGBAImageOriented(ORIENTATION_TOPLEFT, stop=0).
- Pillow timings are in-process (Image.open + load); c_bench reopens the file each iteration.

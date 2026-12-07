# Milestone R6.5 — Upstream `libtiff` PR/MR Bug Reproducer Audit

## Source Scope

Extracted upstream bug fixes and CVE/OSS-Fuzz merge-request regressions from `upstream/libtiff/ChangeLog` (`783` GitLab merge requests) and release notes `upstream/libtiff/doc/releases/{v4.6.0.rst, v4.7.0.rst, v4.7.1.rst, v4.7.2.rst}`, excluding build-system-only, retired-tool-only, and intentionally omitted OJPEG (`Compression=6`) entries.

## Reproducer Suites (`compat/r6e_mr_verify.rb`)

- Audited with `/home/sariel/prog/standards/ruby/bin/ruby-audit` (`3 methods compliant`) and `/home/sariel/prog/standards/ruby/bin/ruby-static-analysis` (`0` offenses).
- **`compat/r6e_upstream_mrs.c` (`16` checks):**
  - `#854`: negative return (`-1`) from custom `TIFFReadProc` fails cleanly (`MR854_OPEN=0`).
  - `#647`: `count == 0` private IFD tag (`0x80a6`) opens and decodes (`MR647_ZERO_CNT_OK=1`).
  - `#579`: non-NUL-terminated ASCII tag (`"ABCDE"`, count `5`) preserved without truncating final char (`MR579_UNTERM_ASCII_OK=1`).
  - `GDAL #13465`: per-sample `SHORT` tag (`SampleFormat`) with unexpected count (`2` on `spp=3`) tolerated cleanly (`GDAL13465_PERSAMPLE2_OK=1`).
  - `#831`: excessive `StripByteCounts = 0x70000000` on tiny uncompressed file rejected cleanly in Rust (`MR831_EXCESS_BC_REJECTED=1`; system C returns `4` without rejecting oversized strip byte count).
  - `#532` / `#755`: `TIFFMergeFieldInfo` with `read_count=0, write_count=0, FIELD_IGNORE` and `field_name = NULL` merges cleanly (`MR532_MERGE_IGNORE_RC=0 HAS_F=1`).
  - `#805`, `#628`, `#618`, `#777`: `Photometric=YCbCr` with `SamplesPerPixel=1` returns `TIFFStripSize64 == 0` (`SS=0`), `RowsPerStrip=0` avoids FPE (`MR628_NO_FPE=1`), invalid `TIFFSetDirectory(10)` leaves handle valid (`MR618_SD=0`). (System C failed open on `"rO"` for `YCbCr spp=1`, while Rust opened and returned `0` strip size safely.)
  - `GDAL #8038` & `#581`/`#582`: lossless WebP preserves exact RGB when `alpha == 0` (`GDAL8038_WEBP_EXACT=1`).
  - `#789` & `#824`: PixarLog horizontal differencing for `SamplesPerPixel = 1` and `2` + `TIFFReadRGBAImage` decode exact (`MR789_824_PIXAR_SPP1_OK=1`, `MR789_824_PIXAR_SPP2_OK=1`).
  - `#5` & `v4.7.1` big-endian Predictor 3: `"wb"` `Float32` `PREDICTOR_FLOATINGPOINT` roundtrips without mutating caller input buffer (`MR_BE_PRED3_NONMUT_OK=1`).
  - `#753`, `#792`, `#704`, `#54`, `#698`, `v4.7.0` cumulative alloc: `1x1` subsampled YCbCr safe, cropped 16-bit BW `TIFFReadRGBAImageOriented` matches (`HASH=00707070`), Fax3 without leading EOL decodes (`MR54_FAX3_NO_EOL_OK=1`), premature LZW EOI safe (`MR698_LZW_EARLY_EOI_SAFE=1`), `TIFFOpenOptionsSetMaxCumulatedMemAlloc` open succeeds (`CUMUL_ALLOC_OPEN=1`).
- **`compat/r6e_upstream_mrs_2.c` (`7` checks):**
  - `v4.7.0` big-endian BigTIFF (`"w8b"`): `TIFFIsBigTIFF` & `TIFFIsByteSwapped` both `(1, 1)` on write/read and roundtrip `16-bit` scanlines (`got3=4000`; also observed System C mutating caller's input buffer in-place if the same scanline array is reused across calls, whereas Rust preserves immutability).
  - `#622` (`CVE-2023-52356`), `#798`: OOB `TIFFReadRGBATile` rejected cleanly (`0, 0`), valid tile (`1`), and cropped `ORIENTATION_TOPLEFT` `TIFFRGBAImageGet` matches C bit-exact (`SUB=(1,004a524a)`).
  - `#749` & `#375`: empty `"w"` directory write + corrupt deflate strip failure parity (`MR749_WDRC=1 MR375_FAIL=1`).
  - `#581`/`#582` WebP mismatch & `v4.7.0` LERC NaN multi-band: mismatched WebP `8x8 RGB` inside `16x16 RGBA` TIFF rejected cleanly (`MR581_WEBP_MISMATCH_REJECT=1`); `Float32` 3-band contiguous LERC with `NaN` roundtrips bit-exact (`LERC_MULTIBAND_NAN=1,1`).
  - `#644` & `fix/compute-tile-strip-overflow`: extreme `TIFFXYZToRGB` clamps cleanly (`255,255,0`) and huge `0x100000 x 0x100000` tile geometry avoids `u32` overflow/panic (`HUGE_TILE=(0,0)`).
  - `#826` / `#892`: `8x8` JPEG stream inside `16x16` JPEG-in-TIFF strip safely rejected/handled (`MR826_J_SMALL_SOF_SAFE=1 RC_POS=0`).

## Result

Zero replicated upstream bugs remain in the Rust implementation (`crates/` unchanged; `ALL R6E UPSTREAM MR REPRODUCER CHECKS PASSED`).

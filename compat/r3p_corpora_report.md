# R3+ CVE PoC & `libtiffpic` Report

## CVE PoC Summary (48 files)

| Engine | Outcomes |
| --- | --- |
| system | `{"SAFE":48}` |
| c_asan | `{"SAFE":48}` |
| rust | `{"SAFE":48}` |

### Non-SAFE PoC Rows (0)

| PoC | System | C ASan+UBSan | Rust LD_PRELOAD |
| --- | --- | --- | --- |

## `libtiffpic` Pillow 13.0.0 Parity (61 images)

- `both_failed`: 28
- `identical`: 30
- `pixel_mismatch`: 3

### Mismatches

- `quad-jpeg.tif`: pixel_mismatch (max_abs_diff=4)
- `smallliz.tif`: pixel_mismatch (max_abs_diff=255)
- `zackthecat.tif`: pixel_mismatch (max_abs_diff=255)
